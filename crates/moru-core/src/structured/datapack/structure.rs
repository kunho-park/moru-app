//! Structure templates: gzipped NBT whose block entities and entities hold
//! the text a generated building shows. Signs, books in lecterns and
//! containers, item names and lore, and entity names; jigsaw targets,
//! commands, loot table IDs and every other tag stay. Only the chosen strings
//! are rewritten, using the world copy's NBT views and component rules, and
//! the gzip header is kept.
//! https://minecraft.wiki/w/Structure_file

use std::{
    fmt::{self, Write as _},
    io::{self, Read, Write as _},
    ops::Range,
};

use flate2::{Compression, Crc, bufread::GzDecoder, write::DeflateEncoder};
use serde_json::value::RawValue;

use super::{Rule, TITLE, WRITABLE_PAGE, eligible};
use crate::parsers::Entries;
use crate::world::{
    fields,
    nbt::{self, LIST, STRING, Tag},
};

/// The game reads any size; this keeps one archive member from filling memory.
const MAX_NBT: usize = 64 * 1024 * 1024;
/// 25w02a (Java 1.21.5) stores text components as NBT, not JSON strings.
const DIRECT_COMPONENTS: i32 = 4298;
/// The longest JSON string a book page (and so any component) may be.
const MAX_JSON: usize = 32_767;

type Patches = Vec<(Range<usize>, Vec<u8>)>;

pub(super) fn extract(bytes: &[u8]) -> Result<Entries, String> {
    let (_, nbt) = inflate(bytes)?;
    let mut entries = Entries::new();
    visit(&nbt, |key, text| {
        entries.insert(key.to_owned(), text.to_owned());
        None
    })?;
    Ok(entries)
}

pub(super) fn apply(bytes: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    let (header, nbt) = inflate(bytes)?;
    let patches = visit(&nbt, |key, text| {
        translated
            .get(key)
            .map(String::as_str)
            .filter(|target| *target != text)
    })?;
    if patches.is_empty() {
        return Ok(bytes.to_vec());
    }
    let nbt = splice(&nbt, patches);
    Tag::root(&nbt).map_err(|error| format!("translated structure template: {error}"))?;
    deflate(header, &nbt)
}

fn visit<'t>(
    nbt: &[u8],
    select: impl FnMut(&str, &str) -> Option<&'t str>,
) -> Result<Patches, String> {
    let root = Tag::root(nbt).map_err(|error| format!("structure template: {error}"))?;
    let version = root.get(b"DataVersion").and_then(Tag::int).unwrap_or(0);
    let mut template = Template {
        nbt,
        codec: if version >= DIRECT_COMPONENTS {
            Codec::Direct
        } else {
            Codec::Legacy
        },
        key: String::new(),
        select,
        patches: Vec::new(),
    };
    for (index, block) in root
        .get(b"blocks")
        .into_iter()
        .flat_map(Tag::list)
        .enumerate()
    {
        if let Some(data) = block.get(b"nbt") {
            template.block_entity(index, data);
        }
    }
    for (index, entity) in root
        .get(b"entities")
        .into_iter()
        .flat_map(Tag::list)
        .enumerate()
    {
        if let Some(data) = entity.get(b"nbt") {
            template.at(format_args!("entities.{index}"), |template| {
                template.entity(data);
            });
        }
    }
    Ok(template.patches)
}

/// How a component is stored: a JSON string before 1.21.5, NBT since.
#[derive(Clone, Copy)]
enum Codec {
    Legacy,
    Direct,
}

struct Template<'n, F> {
    nbt: &'n [u8],
    codec: Codec,
    key: String,
    select: F,
    patches: Patches,
}

impl<'t, F: FnMut(&str, &str) -> Option<&'t str>> Template<'_, F> {
    /// Keys name the block's index in `blocks` and what it is, never
    /// `item`/`block`/`entity` segments, which name game objects elsewhere.
    fn block_entity(&mut self, index: usize, data: Tag<'_>) {
        for (side, name) in [("front", b"front_text".as_slice()), ("back", b"back_text")] {
            if let Some(messages) = data.get(name).and_then(|text| text.get(b"messages")) {
                for (line, message) in messages.list().take(4).enumerate() {
                    self.at(format_args!("sign.{index}.{side}.{line}"), |template| {
                        template.component(fields::list_value(message), template.codec);
                    });
                }
            }
        }
        // Signs before Java 1.20 kept four JSON lines.
        for (line, name) in [b"Text1", b"Text2", b"Text3", b"Text4"]
            .into_iter()
            .enumerate()
        {
            if let Some(text) = data.get(name) {
                self.at(format_args!("sign.{index}.Text{}", line + 1), |template| {
                    template.component(text, Codec::Legacy);
                });
            }
        }
        if let Some(book) = data.get(b"Book") {
            self.at(format_args!("lectern.{index}"), |template| {
                template.item(book)
            });
        }
        if let Some(items) = data.get(b"Items").filter(|items| items.ty == LIST) {
            // A container's name titles its screen.
            if let Some(name) = data.get(b"CustomName") {
                self.at(format_args!("container.{index}.custom_name"), |template| {
                    template.component(name, template.codec);
                });
            }
            for (slot, item) in items.list().enumerate() {
                self.at(format_args!("container.{index}.{slot}"), |template| {
                    template.item(item);
                });
            }
        }
    }

    fn item(&mut self, item: Tag<'_>) {
        let Some(id) = item.get(b"id").and_then(Tag::string) else {
            return;
        };
        let book = match id.strip_prefix("minecraft:").unwrap_or(&id) {
            "written_book" => Some(true),
            "writable_book" => Some(false),
            _ => None,
        };
        if let Some(tag) = item.get(b"tag") {
            if let Some(display) = tag.get(b"display") {
                if let Some(name) = display.get(b"Name") {
                    self.at(format_args!("name"), |template| {
                        template.component(name, Codec::Legacy);
                    });
                }
                if let Some(lore) = display.get(b"Lore") {
                    self.lines(lore, Codec::Legacy);
                }
            }
            if let Some(written) = book {
                if let Some(pages) = tag.get(b"pages") {
                    for (page, text) in pages.list().enumerate() {
                        self.at(format_args!("pages.{page}"), |template| {
                            // A book and quill's pages are plain text.
                            if written {
                                template.component(text, Codec::Legacy);
                            } else {
                                template.plain(text, WRITABLE_PAGE);
                            }
                        });
                    }
                }
                if written && let Some(title) = tag.get(b"title") {
                    self.at(format_args!("title"), |template| {
                        template.plain(title, TITLE);
                    });
                }
            }
        }
        if let Some(components) = item.get(b"components") {
            for (key, value) in components.compound() {
                match key.strip_prefix(b"minecraft:".as_slice()).unwrap_or(key) {
                    b"custom_name" => self.at(format_args!("name"), |template| {
                        template.component(value, template.codec);
                    }),
                    b"item_name" => self.at(format_args!("item_name"), |template| {
                        template.component(value, template.codec);
                    }),
                    b"lore" => self.lines(value, self.codec),
                    b"written_book_content" if book == Some(true) => self.book(value, true),
                    b"writable_book_content" if book == Some(false) => self.book(value, false),
                    _ => {}
                }
            }
        }
    }

    fn lines(&mut self, lore: Tag<'_>, codec: Codec) {
        for (line, text) in lore.list().enumerate() {
            self.at(format_args!("lore.{line}"), |template| {
                template.component(fields::list_value(text), codec);
            });
        }
    }

    /// Book content since 1.20.5. Pages and the title are Filterable: the
    /// value, or `{raw, filtered}` where the filtered variant is a moderator's.
    fn book(&mut self, content: Tag<'_>, written: bool) {
        if let Some(pages) = content.get(b"pages") {
            for (page, value) in pages.list().enumerate() {
                let Some(value) = raw(fields::list_value(value)) else {
                    continue;
                };
                self.at(format_args!("pages.{page}"), |template| {
                    if written {
                        template.component(value, template.codec);
                    } else {
                        template.plain(value, WRITABLE_PAGE);
                    }
                });
            }
        }
        if written && let Some(title) = content.get(b"title").and_then(raw) {
            self.at(format_args!("title"), |template| {
                template.plain(title, TITLE);
            });
        }
    }

    fn entity(&mut self, entity: Tag<'_>) {
        let id = entity.get(b"id").and_then(Tag::string);
        let id = id
            .as_deref()
            .map(|id| id.strip_prefix("minecraft:").unwrap_or(id));
        let held = match id {
            Some("text_display") => {
                if let Some(text) = entity.get(b"text") {
                    self.at(format_args!("text"), |template| {
                        template.component(text, template.codec);
                    });
                }
                None
            }
            Some("item_frame" | "glow_item_frame" | "ItemFrame") => {
                entity.get(b"Item").or_else(|| entity.get(b"item"))
            }
            Some("item_display") => entity.get(b"item"),
            _ => None,
        };
        if let Some(item) = held {
            self.at(format_args!("held"), |template| template.item(item));
        }
        if self.shows_name(id, entity)
            && let Some(name) = entity
                .get(b"CustomName")
                .or_else(|| entity.get(b"custom_name"))
        {
            self.at(format_args!("custom_name"), |template| {
                template.component(name, template.codec);
            });
        }
        if let Some(passengers) = entity.get(b"Passengers") {
            for (index, passenger) in passengers.list().enumerate() {
                self.at(format_args!("passengers.{index}"), |template| {
                    template.entity(passenger);
                });
            }
        }
    }

    /// Commands find markers and armor stands by name; only a name the game
    /// draws is text. Mobs show theirs when looked at.
    fn shows_name(&self, id: Option<&str>, entity: Tag<'_>) -> bool {
        match id {
            Some("marker" | "area_effect_cloud" | "AreaEffectCloud" | "interaction") => false,
            Some("armor_stand" | "ArmorStand") => entity
                .get(b"CustomNameVisible")
                .is_some_and(|shown| shown.ty == 1 && self.nbt[shown.start] != 0),
            _ => true,
        }
    }

    fn component(&mut self, tag: Tag<'_>, codec: Codec) {
        let mut dynamic = false;
        match codec {
            Codec::Legacy => {
                if tag.ty != STRING {
                    return;
                }
                let Some(text) = tag.string() else {
                    return;
                };
                let trimmed = text.trim_start();
                if trimmed.starts_with(['"', '{', '['])
                    && let Ok(raw) = serde_json::from_str::<&RawValue>(&text)
                {
                    let mut tokens = Vec::new();
                    if fields::json(raw, 0, &mut dynamic, &mut |token, literal| {
                        tokens.push((token, literal.to_owned()));
                        Ok(())
                    })
                    .is_err()
                    {
                        return;
                    }
                    let mut edits = Vec::new();
                    for (ordinal, (token, literal)) in tokens.into_iter().enumerate() {
                        if let Some(target) = self.choose(ordinal + 1, &literal, Rule::Text) {
                            let start = token.as_ptr() as usize - text.as_ptr() as usize;
                            let json = serde_json::to_string(&target).expect("a JSON string");
                            edits.push((start..start + token.len(), json));
                        }
                    }
                    if edits.is_empty() {
                        return;
                    }
                    edits.sort_unstable_by_key(|(span, _)| span.start);
                    let mut rewritten = String::with_capacity(text.len());
                    let mut at = 0;
                    for (span, json) in edits {
                        rewritten.push_str(&text[at..span.start]);
                        rewritten.push_str(&json);
                        at = span.end;
                    }
                    rewritten.push_str(&text[at..]);
                    if rewritten.encode_utf16().count() <= MAX_JSON {
                        self.patch(tag.range(), &rewritten);
                    }
                } else if !trimmed.starts_with('{')
                    && let Some(target) = self.choose(1, &text, Rule::Plain)
                {
                    self.patch(tag.range(), &target);
                }
            }
            Codec::Direct => {
                let mut leaves = Vec::new();
                // Only `select` could fail, and it doesn't.
                let _ = fields::direct(tag, &mut dynamic, &mut |leaf, literal| {
                    leaves.push((leaf.range(), literal.to_owned()));
                    Ok(())
                });
                for (ordinal, (span, literal)) in leaves.into_iter().enumerate() {
                    if let Some(target) = self.choose(ordinal + 1, &literal, Rule::Text) {
                        self.patch(span, &target);
                    }
                }
            }
        }
    }

    /// A string that is never a component.
    fn plain(&mut self, tag: Tag<'_>, rule: Rule) {
        if let Some(text) = tag.string()
            && let Some(target) = self.choose(1, &text, rule)
        {
            self.patch(tag.range(), &target);
        }
    }

    /// Count every literal, offered or not, so later keys stay put.
    fn choose(&mut self, ordinal: usize, text: &str, rule: Rule) -> Option<String> {
        if !eligible(text) {
            return None;
        }
        let len = self.key.len();
        write!(self.key, ".{ordinal:04}").expect("writing to a String");
        let chosen = (self.select)(&self.key, text)
            .filter(|target| rule.allows(target))
            .map(str::to_owned);
        self.key.truncate(len);
        chosen
    }

    /// A string past the NBT limit stays as it was.
    fn patch(&mut self, span: Range<usize>, text: &str) {
        if let Ok(bytes) = nbt::encoded_string(text) {
            self.patches.push((span, bytes));
        }
    }

    fn at(&mut self, segment: fmt::Arguments<'_>, visit: impl FnOnce(&mut Self)) {
        let len = self.key.len();
        if len > 0 {
            self.key.push('.');
        }
        self.key.write_fmt(segment).expect("writing to a String");
        visit(self);
        self.key.truncate(len);
    }
}

/// The unfiltered value of a Filterable, `None` when only a moderator's is kept.
fn raw(value: Tag<'_>) -> Option<Tag<'_>> {
    match value.get(b"raw") {
        Some(raw) => Some(raw),
        None => value.get(b"filtered").is_none().then_some(value),
    }
}

fn splice(nbt: &[u8], mut patches: Patches) -> Vec<u8> {
    patches.sort_unstable_by_key(|(span, _)| span.start);
    let mut bytes = Vec::with_capacity(nbt.len() + patches.len() * 32);
    let mut at = 0;
    for (span, replacement) in patches {
        // One string is never chosen twice; keep the first if it were.
        if span.start < at {
            continue;
        }
        bytes.extend_from_slice(&nbt[at..span.start]);
        bytes.extend_from_slice(&replacement);
        at = span.end;
    }
    bytes.extend_from_slice(&nbt[at..]);
    bytes
}

/// The member's header, kept byte for byte, and the inflated NBT. The game
/// reads structure templates only as gzip.
fn inflate(bytes: &[u8]) -> Result<(&[u8], Vec<u8>), String> {
    let header = header_len(bytes).ok_or("a structure template must be gzip-compressed NBT")?;
    let mut decoder = GzDecoder::new(bytes);
    let mut nbt = Vec::new();
    (&mut decoder)
        .take(MAX_NBT as u64 + 1)
        .read_to_end(&mut nbt)
        .map_err(|error| format!("invalid structure gzip: {error}"))?;
    if nbt.len() > MAX_NBT {
        return Err("a structure template inflates past 64 MiB".into());
    }
    if !decoder.get_ref().is_empty() {
        return Err("unexpected bytes after the structure's gzip stream".into());
    }
    Ok((&bytes[..header], nbt))
}

/// RFC 1952 §2.3: the fixed fields, then the optional ones `FLG` announces.
fn header_len(bytes: &[u8]) -> Option<usize> {
    let &[0x1f, 0x8b, 8, flags, ..] = bytes else {
        return None;
    };
    let mut end = 10;
    if flags & 4 != 0 {
        let extra = bytes.get(end..end + 2)?;
        end += 2 + usize::from(u16::from_le_bytes([extra[0], extra[1]]));
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            end += bytes.get(end..)?.iter().position(|&byte| byte == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        end += 2;
    }
    (end <= bytes.len()).then_some(end)
}

fn deflate(header: &[u8], nbt: &[u8]) -> Result<Vec<u8>, String> {
    let failed = |error: io::Error| format!("could not compress the structure template: {error}");
    let mut encoder = DeflateEncoder::new(header.to_vec(), Compression::default());
    encoder.write_all(nbt).map_err(failed)?;
    let mut bytes = encoder.finish().map_err(failed)?;
    let mut crc = Crc::new();
    crc.update(nbt);
    let size = u32::try_from(nbt.len()).map_err(|_| "a structure template is too large")?;
    bytes.extend_from_slice(&crc.sum().to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    Ok(bytes)
}
