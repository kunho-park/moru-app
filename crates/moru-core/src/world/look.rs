//! How a map's texts look where a player meets them: a sign with its four
//! lines, a page of a book, a message. The translations are written into the
//! same document a copy has them in, and what is there then is laid out as the
//! game does it, so a look is what the copy shows.
//!
//! All lengths are pixels of the game's interface, and a place on a line is
//! counted from the left end of its room.

pub(super) mod advancement;
pub(super) mod board;
pub(super) mod dialog;
mod draw;
mod fonts;
mod layout;
mod messages;
mod places;
pub(super) mod runs;
mod said;
pub(super) mod sketch;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use serde::Serialize;

pub use runs::{Value, ValueKind};

use draw::{Drawing, WHITE};
use layout::{Letters, Origin, Paint};
use places::Rarity;
use said::Languages;
use sketch::{Asked, Sketches};

use super::copy;
use super::region::{self, Unread};
use super::resources::Resources;
#[cfg(feature = "native")]
use super::save::disk::MapSource;
use super::save::{Resting, Save, Storage};
use super::scan::{self, FIRST, Keeps, Kind, Piece, Scanned, is_nbt};
use super::text::Answers;
use super::visit::{Found, Role, Site, SiteId};
use crate::progress::Inventory;
use crate::scene::RowRef;

/// Words of one look on a line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    /// As it is drawn there, `#rrggbb`.
    pub color: String,
    #[serde(skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub underlined: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub strikethrough: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub obfuscated: bool,
    /// The font its component asks for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Where it begins, and how far the line moves on with it. `None` from
    /// letters on whose font can't be measured.
    pub x: Option<f32>,
    pub width: Option<f32>,
    /// The row it is from, among [`PlaceLook::rows`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    /// The game puts something else there while the map is played; the text
    /// only stands for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Line {
    pub spans: Vec<Span>,
    pub width: Option<f32>,
    /// What the game leaves out for want of room, going on after the spans.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<Span>,
}

impl Default for Look {
    fn default() -> Self {
        Look::Text { lines: Vec::new() }
    }
}

/// What a text is on, and what it looks like there.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Look {
    /// One side of a sign.
    Sign {
        /// `oak`, `pale_oak`; `None` when only the played map has it.
        wood: Option<String>,
        /// It hangs from a chain.
        hanging: bool,
        /// It is on the side of a block.
        wall: bool,
        back: bool,
        /// `black` until someone dyes the text.
        dye: String,
        glowing: bool,
        /// Around the letters of a text that glows.
        #[serde(skip_serializing_if = "Option::is_none")]
        outline: Option<String>,
        /// What a line has room for, and from one line to the next.
        width: u32,
        line_height: u32,
        /// Always four, in the middle of their room.
        lines: Vec<Line>,
    },
    /// A page of a book, or its cover.
    Book {
        /// Written and signed, not a book and quill.
        signed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<Line>,
        #[serde(skip_serializing_if = "Option::is_none")]
        author: Option<Line>,
        /// 0 the original, 1 a copy, 2 a copy of a copy, 3 tattered.
        generation: u8,
        /// From 1; `None` for the title and the author, which are on none.
        page: Option<usize>,
        pages: usize,
        width: u32,
        line_height: u32,
        /// 14 at most.
        lines: Vec<Line>,
        /// The lines below them that no one can read.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        over: Vec<Line>,
    },
    /// What shows when the pointer is on an item.
    Item {
        /// Without `minecraft:`; `None` for whatever a command is given.
        id: Option<String>,
        /// `None` when only the game's own name is there.
        name: Option<Line>,
        lore: Vec<Line>,
        line_height: u32,
    },
    /// Text in the air.
    Display {
        /// What a line has room for.
        width: u32,
        line_height: u32,
        align: Align,
        /// `#rrggbbaa`; `None` for none.
        background: Option<String>,
        /// How much of the letters is there, up to 255.
        opacity: u8,
        shadow: bool,
        /// It shows through blocks.
        see_through: bool,
        lines: Vec<Line>,
    },
    /// The name above an entity, in the window of a container or on a map.
    Name {
        of: Named,
        /// Without `minecraft:`; the selector that finds it, or `None`.
        id: Option<String>,
        line: Line,
    },
    Chat {
        /// What a line has room for with the game's own settings.
        width: u32,
        line_height: u32,
        lines: Vec<Line>,
    },
    /// The large words in the middle of the screen, which are drawn four times
    /// as large as their pixels say, and twice those below them.
    Title {
        title: Option<Line>,
        subtitle: Option<Line>,
    },
    /// The line above the hotbar.
    ActionBar { line: Line },
    BossBar {
        line: Line,
        /// `white` until a command says another.
        color: String,
        /// `progress`, or `notched_6` and so on.
        overlay: String,
    },
    /// The scoreboard at the right.
    Sidebar {
        title: Option<Line>,
        entries: Vec<Entry>,
        /// What the title and the names have room for.
        width: Option<f32>,
        line_height: u32,
    },
    Dialog {
        title: Option<Line>,
        body: Vec<Body>,
        inputs: Vec<Input>,
        buttons: Vec<Button>,
        /// How many buttons are beside each other.
        columns: u32,
        /// The one below them all.
        #[serde(skip_serializing_if = "Option::is_none")]
        exit: Option<Button>,
    },
    /// The note at the top right when someone makes an advancement, and what
    /// its screen says.
    Advancement {
        /// `task`, `goal` or `challenge`.
        frame: String,
        icon: Option<String>,
        /// Broken where the note breaks it, with room for `width`.
        title: Vec<Line>,
        width: u32,
        /// The same in the box of that screen, which is as wide as its title
        /// makes it.
        description: Vec<Line>,
        description_width: u32,
    },
    /// What shows when the pointer is on words.
    Tooltip {
        /// What a line has room for, which is half of the screen.
        width: u32,
        line_height: u32,
        lines: Vec<Line>,
    },
    /// A text whose place says nothing of its looks.
    Text { lines: Vec<Line> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Named {
    Entity,
    Container,
    /// A place on a map item, below its mark.
    Map,
}

/// One line of the scoreboard.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub name: Line,
    /// At the right end; `None` when it is hidden.
    pub score: Option<Line>,
}

/// A paragraph of a dialog, or an item with one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Body {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub width: u32,
    pub lines: Vec<Line>,
}

/// Something a player types or chooses in a dialog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Input {
    /// `text`, `boolean`, `single_option` or `number_range`.
    pub of: String,
    pub width: u32,
    pub label: Option<Line>,
    /// What there is to choose from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Button {
    /// A label that is wider moves to and fro.
    pub width: u32,
    pub label: Line,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tooltip: Vec<Line>,
}

/// One place of a row, as it is and with the translations.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PlaceLook {
    /// `overworld`, for what is in the world.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 3]>,
    /// The function or data file, and the line in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The rows with words in it, first the one that was asked for.
    pub rows: Vec<RowRef>,
    pub before: Look,
    /// `None` when none of its rows has a translation.
    pub after: Option<Look>,
    /// Rows the copy keeps the source of. One that is only too long is in
    /// `after` all the same, to show what is wrong with it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refused {
    /// Among [`PlaceLook::rows`].
    pub row: usize,
    pub why: String,
}

/// How a row looks where it stands.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RowLook {
    /// The first few places.
    pub places: Vec<PlaceLook>,
    /// How many there are.
    pub count: usize,
}

fn is_false(it: &bool) -> bool {
    !it
}

/// As many documents stay in memory for the next question.
const OPEN: usize = 8;

/// A map that is open to be looked at.
pub struct Looks {
    save: Resting,
    /// Of the game the map is played in.
    version: i32,
    scanned: Scanned,
    languages: Languages,
    fonts: fonts::Fonts,
    /// Once someone looks at a line of a language file.
    asks: Option<Asks>,
    /// The last first.
    open: VecDeque<Arc<Document>>,
}

/// Where the map asks for the lines of its language files, by their keys, and
/// the documents that is in.
struct Asks {
    places: HashMap<String, Vec<(SiteId, Asked)>>,
    documents: Vec<scan::Document>,
}

/// A document of the map, or a chunk of one, with its places.
struct Document {
    id: SiteId,
    about: scan::Document,
    /// The file of the save it is in.
    path: String,
    /// Text, or NBT without its compression.
    bytes: Vec<u8>,
    found: Found,
}

impl Document {
    /// Whether `id` is in it.
    fn is(&self, id: SiteId) -> bool {
        self.id == SiteId { number: 0, ..id }
    }

    /// The text met by `number`.
    fn site(&self, number: usize) -> Option<&Site> {
        let sites = &self.found.sites;
        let at = sites.binary_search_by_key(&number, |site| site.id.number);
        at.ok().map(|at| &sites[at])
    }

    fn sketches(&self) -> &Sketches {
        let sketches = self.found.sketches.as_ref();
        sketches.expect("it is read to be looked at")
    }

    /// Whether someone calls line `number` of a function with words to put
    /// in it.
    fn is_macro(&self, number: Option<u32>) -> bool {
        let Some(number) = number.filter(|_| self.about.kind == Kind::Function) else {
            return false;
        };
        let source = String::from_utf8_lossy(&self.bytes);
        let line = source.lines().nth(number as usize - 1);
        line.is_some_and(|line| line.trim_start().starts_with('$'))
    }
}

impl Looks {
    /// Read the map at `path`, a world folder or a zip. `source` is its
    /// language and `target` the one it is translated into: the game has
    /// words of its own in both.
    #[cfg(feature = "native")]
    pub fn open<'m>(
        map: impl Into<MapSource<'m>>,
        source: &str,
        target: &str,
    ) -> Result<Self, String> {
        Self::of_save(Save::of(map.into())?, source, target)
    }

    /// [`Self::open`] for a zip, wherever that is.
    pub fn open_zip(map: Arc<dyn Storage>, source: &str, target: &str) -> Result<Self, String> {
        Self::of_save(Save::from_zip(map)?, source, target)
    }

    fn of_save(save: Save, source: &str, target: &str) -> Result<Self, String> {
        let resources = Resources::of(&save).map_err(|error| error.0)?;
        let scanned = scan::scan(&save, resources, scan::Asked::Places, &Inventory)
            .map_err(|error| error.to_string())?;
        let fonts = fonts::Fonts::of(&save);
        Ok(Looks {
            version: save.version,
            save: Resting::new(save),
            languages: Languages::of(scanned.resources.all_languages(), source, target),
            scanned,
            fonts,
            asks: None,
            open: VecDeque::new(),
        })
    }

    /// How the row `key` of `file` looks in its first places, as the map has
    /// it and with what `translated` gives for it and the rows beside it.
    /// `None` when the map has no such row.
    pub fn of<'t>(
        &mut self,
        file: &str,
        key: &str,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
    ) -> Result<Option<RowLook>, String> {
        let (row, places, count) = if let Some(row) = self.scanned.plan.row_of(file, key) {
            let places = self.scanned.places[row].iter().map(|id| (*id, None));
            let count = self.scanned.plan.places[row].len();
            (Origin::Row(row), places.collect::<Vec<_>>(), count)
        } else if let Some(line) = self.languages.at(file, key) {
            let places = self.asked_for(key)?;
            let first = places.iter().take(FIRST);
            let first = first.map(|(id, asked)| (*id, Some(*asked)));
            (Origin::Line(line), first.collect(), places.len())
        } else {
            return Ok(None);
        };
        let plan = &self.scanned.plan;
        let (answers, refused) = plan.answers(translated, &HashSet::new(), true);
        self.read(places.iter().map(|(id, _)| *id))?;
        let mut looks = Vec::with_capacity(places.len());
        // One that is typed out a letter at a time is whole nowhere.
        let mut whole = None;
        for (id, asked) in places {
            let open = self.open.iter().find(|open| open.is(id));
            let document = open.expect("it was read just now").clone();
            let number = asked.is_none().then_some(id.number);
            let asked = asked.or_else(|| document.sketches().find(id.number));
            let Some(asked) = asked else {
                whole.get_or_insert_with(|| {
                    let site = document.site(id.number);
                    let line = site.and_then(|site| super::graph::line(&site.trail));
                    self.whereabouts(&document, site.and_then(|site| site.at), line)
                });
                continue;
            };
            let place = self.place(&document, (asked, number), row, translated, &answers)?;
            looks.push(place);
        }
        if looks.is_empty() {
            let place = whole.unwrap_or_default();
            looks.push((self.alone(row, place, translated), false));
        }
        let places = looks.into_iter().map(|(mut place, unspelled)| {
            for (at, row) in place.rows.iter().enumerate() {
                let same = |refused: &&crate::translated::RefusedRow| {
                    refused.source_path == row.file && refused.key == row.key
                };
                let why = refused.iter().find(same).map(|row| row.reasons.join("; "));
                let unspelled = unspelled.then(|| super::Refusal::Unwritable.to_string());
                let why = why.or(unspelled.filter(|_| at == 0));
                place
                    .refused
                    .extend(why.map(|why| Refused { row: at, why }));
            }
            place
        });
        Ok(Some(RowLook {
            places: places.collect(),
            count,
        }))
    }

    /// The rows of the map, by list and key, with their texts: those of its
    /// lists, then the lines of its language files.
    pub fn rows(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let plan = &self.scanned.plan;
        let rows = (0..plan.places.len()).map(|row| plan.source(row));
        rows.chain(self.languages.lines())
    }

    /// The file, the key and the text of a row.
    fn source(&self, row: Origin) -> (&str, &str, &str) {
        match row {
            Origin::Row(row) => self.scanned.plan.source(row),
            Origin::Line(line) => self.languages.line(line),
        }
    }

    /// Where the map asks for the line `key` of a language file.
    fn asked_for(&mut self, key: &str) -> Result<&[(SiteId, Asked)], String> {
        let asks = match &mut self.asks {
            Some(asks) => asks,
            none => {
                let save = self.save.open()?;
                let world = (&save, &self.scanned.resources);
                let (asks, documents) = scan::translations(world)?;
                let mut places: HashMap<String, Vec<_>> = HashMap::new();
                for ask in asks {
                    let of = places.entry(ask.key).or_default();
                    of.push((ask.id, ask.asked));
                }
                none.insert(Asks { places, documents })
            }
        };
        Ok(asks.places.get(key).map_or(&[], Vec::as_slice))
    }

    /// The place of a text, by the number it was met by when it has one, and
    /// whether a translation has no valid spelling there.
    fn place<'t>(
        &self,
        document: &Document,
        (asked, number): (Asked, Option<usize>),
        row: Origin,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        answers: &Answers,
    ) -> Result<(PlaceLook, bool), String> {
        let sketches = document.sketches();
        let sketch = &sketches.all[asked.place];
        let mut drawing = Drawing {
            plan: &self.scanned.plan,
            languages: &self.languages,
            fonts: &self.fonts,
            document,
            version: self.version,
            region: matches!(document.about.kind, Kind::Region { .. }),
            in_macro: document.is_macro(sketch.line),
            asked,
            number,
            locale: match row {
                Origin::Row(_) => &self.languages.source,
                Origin::Line(line) => self.languages.locale(line),
            },
            lines: Vec::new(),
            rows: vec![row],
        };
        let before = drawing.look(sketches, &document.bytes, None);
        let mut given = false;
        for row in &drawing.rows {
            let (file, key, _) = self.source(*row);
            let text = translated(file, key);
            given |= text.is_some();
            if let (Origin::Line(line), Some(text)) = (row, text) {
                drawing.lines.push((*line, text.to_owned()));
            }
        }
        let mut unspelled = false;
        let after = if given {
            let mut refuse = |found: Found| unspelled |= !found.refused.is_empty();
            let piece = self.piece(document.id, &document.about, &document.path);
            let new = copy::visit(&piece, &document.bytes, answers, &mut refuse)?;
            Some(match new {
                Some(new) => {
                    let (found, _) = piece.visit(&new, None)?;
                    let sketches = found.sketches.expect("it is read to be looked at");
                    drawing.look(&sketches, &new, Some(answers))
                }
                None => drawing.look(sketches, &document.bytes, Some(answers)),
            })
        } else {
            None
        };
        let rows = drawing.rows.iter().map(|row| self.reference(*row));
        let look = PlaceLook {
            rows: rows.collect(),
            before,
            after,
            ..self.whereabouts(document, sketch.at, sketch.line)
        };
        Ok((look, unspelled))
    }

    fn reference(&self, row: Origin) -> RowRef {
        let (file, key, _) = self.source(row);
        RowRef {
            file: file.to_owned(),
            key: key.to_owned(),
        }
    }

    fn whereabouts(
        &self,
        document: &Document,
        at: Option<[i32; 3]>,
        line: Option<u32>,
    ) -> PlaceLook {
        let about = &document.about;
        let region = matches!(about.kind, Kind::Region { .. });
        PlaceLook {
            dimension: region.then(|| about.area.clone()),
            at,
            file: (!region).then(|| match &about.member {
                Some((_, member)) => crate::archive::member_path(&document.path, member),
                None => document.path.clone(),
            }),
            line,
            ..PlaceLook::default()
        }
    }

    /// The words of a row by themselves, or the item it names: no text of the
    /// map asks for such a line, only the game.
    fn alone<'t>(
        &self,
        row: Origin,
        place: PlaceLook,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
    ) -> PlaceLook {
        let (file, key, source) = self.source(row);
        let kinds = ["item.minecraft.", "block.minecraft."];
        let mut items = kinds.iter().filter_map(|kind| key.strip_prefix(kind));
        let item = items.next().filter(|id| !id.contains('.'));
        let look = |text: &str| {
            let color = item.map_or(WHITE, |id| Rarity::of(id, None).color());
            let mut letters = Letters::new(&self.fonts);
            letters.words(text, &Paint::plain(color), Some(row), false);
            let lines = letters.split(f32::INFINITY).into_iter();
            let mut lines = lines.map(|(line, _)| letters.line(line, Some(0.0), &mut |_| 0));
            match item {
                Some(id) => Look::Item {
                    id: Some(id.to_owned()),
                    name: lines.next(),
                    lore: Vec::new(),
                    line_height: draw::TOOLTIP_LINE,
                },
                None => Look::Text {
                    lines: lines.collect(),
                },
            }
        };
        PlaceLook {
            rows: vec![self.reference(row)],
            before: look(source),
            after: translated(file, key).map(look),
            ..place
        }
    }

    fn piece<'s>(&'s self, id: SiteId, about: &'s scan::Document, path: &'s str) -> Piece<'s> {
        let member = about.member.as_ref();
        Piece {
            kind: about.kind,
            path: member.map_or(path, |(_, member)| member),
            version: self.version,
            id: SiteId { number: 0, ..id },
            resources: &self.scanned.resources,
            looks: Keeps::Sketches,
        }
    }

    /// Open the documents these are in, unless they are, and close those
    /// nobody asked for in a while.
    fn read(&mut self, places: impl Iterator<Item = SiteId>) -> Result<(), String> {
        let mut asked: Vec<SiteId> = places.map(|id| SiteId { number: 0, ..id }).collect();
        asked.sort_unstable();
        asked.dedup();
        let open = self.open.make_contiguous();
        open.sort_by_key(|open| !asked.contains(&open.id));
        asked.retain(|id| !self.open.iter().any(|open| open.id == *id));
        if asked.is_empty() {
            return Ok(());
        }
        let save = self.save.open()?;
        for id in asked {
            let document = self.document(&save, id)?;
            self.open.push_front(Arc::new(document));
        }
        self.open.truncate(OPEN);
        Ok(())
    }

    fn document(&self, save: &Save, id: SiteId) -> Result<Document, String> {
        let path = &save.files[id.file].path;
        let gone = || format!("world-changed: {path}");
        let touched = self.scanned.touched.iter();
        let touched = touched.map(|touched| &touched.document);
        let asking = self.asks.iter().flat_map(|asks| &asks.documents);
        let about = touched.chain(asking).find(|about| {
            let own = SiteId {
                chunk: id.chunk,
                ..about.id()
            };
            own == id
        });
        let about = about.ok_or_else(gone)?;
        let bytes = self.bytes(save, id, about)?.ok_or_else(gone)?;
        let (found, _) = self.piece(id, about, path).visit(&bytes, None)?;
        Ok(Document {
            id,
            about: about.clone(),
            path: path.clone(),
            bytes,
            found,
        })
    }

    fn bytes(
        &self,
        save: &Save,
        id: SiteId,
        about: &scan::Document,
    ) -> Result<Option<Vec<u8>>, String> {
        let path = &save.files[id.file].path;
        let unreadable = |error: std::io::Error| format!("world-changed: {path}: {error}");
        if let Some((index, _)) = &about.member
            && scan::resources(save) == Some(id.file)
        {
            let mut texts = self.scanned.resources.texts.iter();
            let text = texts.find(|text| text.index == *index);
            return Ok(text.map(|text| text.bytes.clone()));
        }
        let mut reader = save.reader();
        let mut bytes = reader.read(id.file).map_err(unreadable)?;
        if let Kind::Region { at } = about.kind {
            let slots = region::slots(&bytes).into_iter();
            let slots: Vec<_> = slots.filter(|slot| slot.index == id.chunk).collect();
            let chunks = scan::chunks(&mut reader, path, at, &bytes, &slots, |_, nbt| {
                nbt.map(<[u8]>::to_vec)
            });
            return match chunks {
                Ok(mut chunks) => Ok(chunks.pop()),
                Err(Unread::Damaged | Unread::Compression(_)) => Ok(None),
            };
        }
        if let Some((index, _)) = &about.member {
            let mut pack = scan::open_pack(bytes).map_err(unreadable)?;
            bytes = scan::read_member(&mut pack, *index).map_err(unreadable)?;
        }
        if is_nbt(about.kind) {
            bytes = scan::unpack(&bytes)?.1.into_owned();
        }
        Ok(Some(bytes))
    }
}

/// Whether a text's words may be anything's name, as a copy asks it.
fn is_loose(site: &Site) -> bool {
    matches!(site.role, Role::Loose | Role::Kept)
}
