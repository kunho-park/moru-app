//! Text a mod has written in its code, where its own language files don't
//! reach: `Component.literal("Only Minecarts can be coupled")`.
//!
//! A jar holds thousands of strings and nearly all of them are for programs.
//! So the code is followed ([`flow`]): a text counts when a way leads from it
//! to a call that puts it on the screen. The game mod shows a translation
//! only where such a text is drawn, so one found too many is a line nobody
//! sees, and what is found is taken broadly.
//!
//! Some mods keep what their screens say in files that only they read
//! ([`gui_files`]). To the game mod that is text like any other in the code.

mod flow;
mod gui_files;
mod opcodes;
mod shape;
mod uses;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Seek};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::class_file::{self, ClassFile, Link};
use crate::archive::Archive;

const MIXIN: &str = "Lorg/spongepowered/asm/mixin/Mixin;";
/// What Forge and NeoForge call a mod by; the last is up to 1.7.
const MOD: [&str; 3] = [
    "Lnet/minecraftforge/fml/common/Mod;",
    "Lnet/neoforged/fml/common/Mod;",
    "Lcpw/mods/fml/common/Mod;",
];

/// Real class files are far smaller; a larger member is not worth reading.
const CLASS_LIMIT: u64 = 16 * 1024 * 1024;
/// The classes of one jar; the largest mods have a third of it.
const CLASSES_LIMIT: usize = 256 * 1024 * 1024;
const LANG_LIMIT: u64 = 32 * 1024 * 1024;
const METADATA_LIMIT: u64 = 1024 * 1024;
/// The largest screen has 47 KB.
const SCREEN_LIMIT: u64 = 1024 * 1024;
/// Jars within a jar: how large, how many, and how deep.
const NESTED_LIMIT: u64 = 128 * 1024 * 1024;
const NESTED_COUNT: usize = 256;
const NESTED_DEPTH: usize = 3;
/// The texts and their bytes kept for one mod. The largest found has 1,100.
const MAX_TEXTS: usize = 20_000;
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// So many single words in one method are a table: syllables that names are
/// made of, chemical elements, keys of a keyboard.
const TABLE: usize = 40;
/// A mod with so many texts that its own language file has too writes that
/// file with its code, and shows what is in the file. Only a text that is
/// shown right where it is written stays English then.
const MADE_BY_CODE: usize = 50;

/// Who reads a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextUse {
    /// Everybody who plays.
    Shown,
    /// Whoever looks for a bug: F3, commands for testing.
    Debug,
    /// Whoever edits a setting's file, where it stands as a comment.
    Setting,
}

/// One English text in the code of a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeText {
    /// With `%s` for each value of a joined one: `Speed: %s` for
    /// `"Speed: " + speed`. A text the code formats stays as it is written.
    pub text: String,
    #[serde(rename = "use")]
    pub used: TextUse,
    /// Where it is written first: `com/simibubi/create/Create`, `onLoad`.
    pub class: String,
    pub method: String,
    /// What it is a part of where the code puts several together, with `%s`
    /// for the values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<String>,
}

/// A mod with text in its code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeMod {
    /// The first ID the jar declares, which the loader goes by too.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The jar it is in: from [`find`] below the jar that was looked through,
    /// empty for that jar itself; from a scan below the modpack.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jar: String,
    /// By where they are written.
    pub texts: Vec<CodeText>,
}

/// The key a text in code has in the language files of its mod.
pub fn key(mod_id: &str, text: &str) -> String {
    format!(
        "moru.{mod_id}.{:016x}",
        xxhash_rust::xxh3::xxh3_64(text.as_bytes())
    )
}

/// Whether `key` is one that [`key`] makes.
pub fn is_key(key: &str) -> bool {
    let hash = key
        .strip_prefix("moru.")
        .and_then(|rest| rest.rsplit_once('.'));
    hash.is_some_and(|(_, hash)| {
        hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Libraries that many jars bring along. What they do is known by their
/// names, and they show nothing by themselves.
static LIBRARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:kotlinx?|scala|javax|jakarta|imgui|oshi|joptsimple|org/(?:apache|slf4j|objectweb|antlr|joml|checkerframework|jetbrains|intellij|spongepowered|reactivestreams|jline|graalvm|w3c|xml|json|yaml|sqlite|tukaani|lwjgl)|com/(?:google|mojang|electronwill|fasterxml|typesafe|sun|ibm|oracle|llamalad7)|io/netty|it/unimi)/",
    )
    .expect("library pattern compiles")
});

/// Classes that write a mod's data files while it is built, and what is drawn
/// over the game for whoever looks for a bug in the mod.
static NOT_FOR_PLAYERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?:^|/)(?i:datagen|data/(?:gen|generators?|recipes?|advancements?|providers?))/
        | DataGen\w*$
        | (?:Lang|Language|Recipe|Advancement|Model|BlockState|Tag|Loot\w*|Book)s?(?:Generator|Provider|Gen)$
        | Debug\w*(?:Overlay|H(?i:ud))$",
    )
    .expect("developer pattern compiles")
});

/// What a class is called that somebody tries things with. Some are part of
/// the game all the same: [`only_tried`].
static TRIES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?:^|/)(?i:gametests?|tests?|testplots|debug)/
        | (?:^|/)GameTest\w*$
        | (?:Test|Tests|Testing|TestPlots?|TestInstance|GameTest\w*|Debug\w*Command|Demo)$",
    )
    .expect("test pattern compiles")
});

/// The texts in the code of the jar's mod and of the mods in jars inside it,
/// each mod by itself. `None` once `interrupted` says so. What can't be read
/// is left out: this is never a reason for a scan to fail.
pub fn find<R: Read + Seek>(
    zip: &mut Archive<R>,
    source_locale: &str,
    interrupted: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<CodeMod>> {
    let mut found = Vec::new();
    find_in(
        zip,
        source_locale,
        interrupted,
        String::new(),
        NESTED_DEPTH,
        &mut found,
    )?;
    Some(found)
}

fn find_in<R: Read + Seek>(
    zip: &mut Archive<R>,
    source_locale: &str,
    interrupted: &(dyn Fn() -> bool + Sync),
    inside: String,
    deeper: usize,
    found: &mut Vec<CodeMod>,
) -> Option<()> {
    let names = member_names(zip);
    let classes = read_classes(zip, &names, interrupted)?;
    let first = found.len();
    if !classes.is_empty() {
        let texts = texts_of(zip, &names, &classes, source_locale, interrupted)?;
        if let Some((id, version, texts)) = texts {
            found.push(CodeMod {
                id,
                version,
                jar: inside.clone(),
                texts,
            });
        }
    }
    drop(classes);
    add_screens(zip, &names, &inside, first, found);
    let Some(deeper) = deeper.checked_sub(1) else {
        return Some(());
    };
    each_nested(zip, &names, &inside, interrupted, |nested, inside| {
        find_in(nested, source_locale, interrupted, inside, deeper, found)
    })
}

fn member_names<R: Read + Seek>(zip: &Archive<R>) -> Vec<(usize, String)> {
    (0..zip.member_count())
        .filter_map(|index| Some((index, zip.member_name(index)?.into_owned())))
        .collect()
}

/// The jar's own classes, without those of libraries it brings along.
fn read_classes<R: Read + Seek>(
    zip: &mut Archive<R>,
    names: &[(usize, String)],
    interrupted: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<Vec<u8>>> {
    let mut classes = Vec::new();
    let mut room = CLASSES_LIMIT;
    let is_class = |name: &str| {
        name.ends_with(".class") && !name.starts_with("META-INF/") && !LIBRARY.is_match(name)
    };
    for (index, _) in names.iter().filter(|(_, name)| is_class(name)) {
        if interrupted() {
            return None;
        }
        let mut bytes = Vec::new();
        if zip
            .read_index_into(*index, &mut bytes, CLASS_LIMIT.min(room as u64))
            .is_ok()
        {
            room -= bytes.len();
            classes.push(bytes);
        }
    }
    Some(classes)
}

/// Opens each jar in the jar for `each`, with where it is below the first.
fn each_nested<R: Read + Seek>(
    zip: &mut Archive<R>,
    names: &[(usize, String)],
    inside: &str,
    interrupted: &(dyn Fn() -> bool + Sync),
    mut each: impl FnMut(&mut Archive<Cursor<Vec<u8>>>, String) -> Option<()>,
) -> Option<()> {
    let is_nested = |name: &str| {
        name.ends_with(".jar")
            && (name.starts_with("META-INF/jarjar/") || name.starts_with("META-INF/jars/"))
    };
    for (index, name) in names
        .iter()
        .filter(|(_, name)| is_nested(name))
        .take(NESTED_COUNT)
    {
        if interrupted() {
            return None;
        }
        let mut bytes = Vec::new();
        if zip
            .read_index_into(*index, &mut bytes, NESTED_LIMIT)
            .is_err()
        {
            continue;
        }
        if let Ok(mut nested) = Archive::from_bytes(bytes) {
            let inside = if inside.is_empty() {
                name.clone()
            } else {
                crate::archive::member_path(inside, name)
            };
            each(&mut nested, inside)?;
        }
    }
    Some(())
}

/// A text as it stands in the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written<'a> {
    /// The jar it is in, as [`CodeMod::jar`] has it.
    pub jar: &'a str,
    pub class: &'a str,
    pub method: &'a str,
    pub text: &'a str,
}

/// Shows `each` text the code uses, whoever it is for: what [`find`] has
/// before it follows them. The game mod's speed is measured with it.
pub fn written<R: Read + Seek>(zip: &mut Archive<R>, each: &mut dyn FnMut(Written)) {
    written_in(zip, "", NESTED_DEPTH, each);
}

fn written_in<R: Read + Seek>(
    zip: &mut Archive<R>,
    inside: &str,
    deeper: usize,
    each: &mut dyn FnMut(Written),
) -> Option<()> {
    let names = member_names(zip);
    for bytes in read_classes(zip, &names, &|| false)? {
        let Some(class) = ClassFile::read(&bytes, |_| false) else {
            continue;
        };
        for method in &class.methods {
            let bytes = method.code.as_ref().map_or(&[][..], |code| code.bytes);
            each_text(&class, bytes, |text| {
                each(Written {
                    jar: inside,
                    class: class.name,
                    method: method.name,
                    text,
                });
            });
        }
    }
    let deeper = deeper.checked_sub(1)?;
    each_nested(zip, &names, inside, &|| false, |nested, inside| {
        written_in(nested, &inside, deeper, each);
        Some(())
    })
}

/// The texts the instructions of a method name, in their order.
fn each_text(class: &ClassFile, code: &[u8], mut each: impl FnMut(&str)) {
    let mut show = |constant: u16| {
        if let Some(text) = class.pool.text(constant).filter(|text| !text.is_empty()) {
            each(&text);
        }
    };
    let mut at = 0;
    while let Some(length) = opcodes::length(code, at) {
        let index = || opcodes::u16_at(code, at + 1).unwrap_or_default() as u16;
        match code[at] {
            opcodes::LDC => show(u16::from(code[at + 1])),
            opcodes::LDC_W => show(index()),
            opcodes::INVOKEDYNAMIC => {
                let link = class.pool.dynamic(index());
                let link = link.and_then(|(link, ..)| class.links.get(usize::from(link)));
                link.into_iter().flat_map(Link::args).for_each(&mut show);
            }
            _ => {}
        }
        at += length;
    }
}

/// Adds what the files of its screens say to what is found in the jar's code,
/// which begins at `first`. They belong to the mod of their namespace.
fn add_screens<R: Read + Seek>(
    zip: &mut Archive<R>,
    names: &[(usize, String)],
    inside: &str,
    first: usize,
    found: &mut Vec<CodeMod>,
) {
    // Where each text of each mod is, once there is a screen to ask for.
    let mut known: Option<HashMap<(String, String), (usize, usize)>> = None;
    for (index, name) in names {
        let Some(namespace) = gui_files::namespace(name) else {
            continue;
        };
        let mut bytes = Vec::new();
        if zip
            .read_index_into(*index, &mut bytes, SCREEN_LIMIT)
            .is_err()
        {
            continue;
        }
        let known = known.get_or_insert_with(|| {
            let mut known = HashMap::new();
            for (of, code) in found.iter().enumerate().skip(first) {
                for (at, text) in code.texts.iter().enumerate() {
                    known.insert((code.id.clone(), text.text.clone()), (of, at));
                }
            }
            known
        });
        for text in gui_files::texts(&crate::text::decode(&bytes)) {
            if !shape::is_translatable(&text) {
                continue;
            }
            let row = (namespace.to_owned(), text);
            if let Some(&(of, at)) = known.get(&row) {
                found[of].texts[at].used = TextUse::Shown;
                continue;
            }
            let of = found.iter().skip(first).position(|of| of.id == namespace);
            let of = of.map_or(found.len(), |of| first + of);
            if of == found.len() {
                let declared = declared_mod(zip).filter(|(id, _)| id == namespace);
                found.push(CodeMod {
                    id: namespace.to_owned(),
                    version: declared.and_then(|(_, version)| version),
                    jar: inside.to_owned(),
                    texts: Vec::new(),
                });
            }
            let texts = &mut found[of].texts;
            if texts.len() == MAX_TEXTS {
                return;
            }
            texts.push(CodeText {
                text: row.1.clone(),
                used: TextUse::Shown,
                class: name.rsplit('/').next().unwrap_or(name).to_owned(),
                method: String::new(),
                whole: None,
            });
            known.insert(row, (of, texts.len() - 1));
        }
    }
}

type OfOneMod = (String, Option<String>, Vec<CodeText>);

fn texts_of<R: Read + Seek>(
    zip: &mut Archive<R>,
    names: &[(usize, String)],
    classes: &[Vec<u8>],
    source_locale: &str,
    interrupted: &(dyn Fn() -> bool + Sync),
) -> Option<Option<OfOneMod>> {
    let classes: Vec<ClassFile> = classes
        .iter()
        .filter_map(|bytes| ClassFile::read(bytes, |desc| desc == MIXIN || MOD.contains(&desc)))
        .collect();
    let declared = declared_mod(zip).or_else(|| Some((annotated_mod(&classes)?, None)));
    // A plain library: no loader knows it as a mod, so nobody asks for its rows.
    let Some((id, version)) = declared else {
        return Some(None);
    };
    let lang = Lang::read(zip, names, source_locale);
    let mut texts: Vec<(TextUse, flow::Text)> = flow::texts(&classes, interrupted)?
        .into_iter()
        .filter_map(|text| Some((used(&text, &lang)?, text)))
        .collect();
    let mut words: HashMap<(&str, &str), usize> = HashMap::new();
    let mut known = 0;
    for (_, text) in &texts {
        *words.entry((text.class, text.method)).or_default() +=
            usize::from(shape::is_single(&text.text));
        known += usize::from(lang.texts.contains(text.text.as_ref()));
    }
    texts.retain(|(_, text)| {
        !(shape::is_single(&text.text) && words[&(text.class, text.method)] >= TABLE
            || known >= MADE_BY_CODE && !text.is_direct && lang.texts.contains(text.text.as_ref()))
    });
    for_developers(&classes, &mut texts);
    let mut rows: Vec<CodeText> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut room = MAX_TEXT_BYTES;
    for (used, text) in texts {
        for row in row_texts(&text) {
            if let Some(&at) = known.get(&row) {
                let row = &mut rows[at];
                row.used = row.used.min(used);
                continue;
            }
            if rows.len() == MAX_TEXTS || row.len() > room {
                return Some(Some((id, version, rows)));
            }
            room -= row.len();
            known.insert(row.clone(), rows.len());
            rows.push(CodeText {
                text: row,
                used,
                class: text.class.to_owned(),
                method: text.method.to_owned(),
                whole: text.whole.as_deref().map(framed),
            });
        }
    }
    Some((!rows.is_empty()).then_some((id, version, rows)))
}

/// Who reads a text, `None` for one that no way leads from to the screen or
/// that has nothing to translate.
fn used(text: &flow::Text, lang: &Lang) -> Option<TextUse> {
    let is = |uses| text.uses & uses != 0;
    // Told apart from others somewhere on its way.
    let is_told = is(uses::KEY | uses::READ | uses::COMPARED | uses::FORMAT);
    let used = if is(uses::SETTING) && (is_told || !is(uses::SHOWN)) {
        TextUse::Setting
    } else if is(uses::SHOWN) {
        TextUse::Shown
    } else if is(uses::KEY) && text.text.contains(' ') && !lang.keys.contains(text.text.as_ref()) {
        // Shown as it is, for want of a line with this key.
        TextUse::Shown
    } else if is(uses::DEBUG) {
        TextUse::Debug
    } else {
        return None;
    };
    if is(uses::KEY) && lang.keys.contains(text.text.as_ref())
        || !shape::is_translatable(&text.text)
    {
        return None;
    }
    // The program has such a word as a name, even where it shows it too.
    if is_told && shape::is_single(&text.text) && !shape::is_word(&text.text) {
        return None;
    }
    Some(used)
}

/// Marks what nobody who plays can come across, going by the class it is in.
fn for_developers(classes: &[ClassFile], texts: &mut [(TextUse, flow::Text)]) {
    let mut tried: Option<HashSet<&str>> = None;
    for (used, text) in texts {
        let class = outermost(text.class);
        if *used == TextUse::Shown
            && (NOT_FOR_PLAYERS.is_match(class)
                || TRIES.is_match(class)
                    && tried
                        .get_or_insert_with(|| only_tried(classes))
                        .contains(class))
        {
            *used = TextUse::Debug;
        }
    }
}

/// The classes that no other part of the mod leads to than those somebody
/// tries things with.
fn only_tried<'a>(classes: &[ClassFile<'a>]) -> HashSet<&'a str> {
    let mut leads: HashMap<&str, Vec<&str>> = HashMap::new();
    for class in classes {
        let to = leads.entry(outermost(class.name)).or_default();
        to.extend(class.pool.classes().map(outermost));
    }
    let is_part = |class: &&str| !TRIES.is_match(class) && !NOT_FOR_PLAYERS.is_match(class);
    let mut next: Vec<&str> = leads.keys().copied().filter(is_part).collect();
    let mut reached: HashSet<&str> = next.iter().copied().collect();
    while let Some(class) = next.pop() {
        for &to in leads.get(class).into_iter().flatten() {
            if reached.insert(to) {
                next.push(to);
            }
        }
    }
    leads.retain(|class, _| !reached.contains(class));
    leads.into_keys().collect()
}

fn outermost(class: &str) -> &str {
    class.split('$').next().unwrap_or(class)
}

/// A joined text as a row has it: `%s` for a value and `%%` for a percent
/// sign. The mod makes the same out of what the class has.
fn framed(text: &str) -> String {
    text.replace('%', "%%").replace('\u{1}', "%s")
}

/// The rows a text makes: one, or the texts in it when it is written as the
/// JSON of a component, which the game reads and shows one by one.
fn row_texts(text: &flow::Text) -> Vec<String> {
    let raw = text.text.as_ref();
    if raw.trim_start().starts_with(['{', '['])
        && let Ok(json) = serde_json::from_str::<Value>(raw)
    {
        let mut texts = Vec::new();
        component_texts(&json, &mut texts);
        texts.retain(|text| shape::is_translatable(text));
        return texts;
    }
    vec![if raw.contains('\u{1}') {
        framed(raw)
    } else {
        raw.to_owned()
    }]
}

fn component_texts(json: &Value, texts: &mut Vec<String>) {
    match json {
        Value::String(text) => texts.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| component_texts(item, texts)),
        Value::Object(component) => {
            for (key, value) in component {
                match (key.as_str(), value) {
                    ("text" | "fallback", Value::String(text)) => texts.push(text.clone()),
                    ("extra" | "with" | "contents", value) => component_texts(value, texts),
                    ("hoverEvent" | "hover_event", Value::Object(_)) => {
                        component_texts(value, texts)
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// The mod's own language file.
#[derive(Default)]
struct Lang {
    keys: HashSet<String>,
    texts: HashSet<String>,
}

impl Lang {
    fn read<R: Read + Seek>(zip: &mut Archive<R>, names: &[(usize, String)], locale: &str) -> Self {
        let mut lang = Lang::default();
        let files = names.iter().filter(|(_, name)| {
            let Some((stem, "json" | "lang")) = name.rsplit_once('.') else {
                return false;
            };
            name.starts_with("assets/")
                && stem
                    .rsplit_once("/lang/")
                    .is_some_and(|(_, file)| file.eq_ignore_ascii_case(locale))
        });
        for (index, name) in files {
            let mut bytes = Vec::new();
            if zip.read_index_into(*index, &mut bytes, LANG_LIMIT).is_err() {
                continue;
            }
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
            if name.ends_with(".json") {
                for (key, text) in
                    serde_json::from_slice::<BTreeMap<String, Value>>(bytes).unwrap_or_default()
                {
                    lang.keys.insert(key);
                    if let Value::String(text) = text {
                        lang.texts.insert(text);
                    }
                }
            } else {
                for (key, text) in String::from_utf8_lossy(bytes)
                    .lines()
                    .filter_map(|line| line.split_once('='))
                {
                    lang.keys.insert(key.to_owned());
                    lang.texts.insert(text.to_owned());
                }
            }
        }
        lang
    }
}

/// The ID in the annotation Forge finds a mod by, for jars that declare none.
fn annotated_mod(classes: &[ClassFile]) -> Option<String> {
    let mut annotations = classes.iter().flat_map(|class| &class.annotations);
    annotations.find_map(|annotation| {
        let (_, id) = annotation.values.iter().find(|(name, _)| {
            MOD.contains(&annotation.desc) && matches!(*name, "modid" | "value")
        })?;
        match id {
            class_file::Value::Text(id) if !id.is_empty() => Some(id.clone().into_owned()),
            _ => None,
        }
    })
}

/// The first mod the loader metadata of a jar declares, with its version. A
/// Forge `${file.jarVersion}` is the one in the manifest.
pub fn declared_mod<R: Read + Seek>(zip: &mut Archive<R>) -> Option<(String, Option<String>)> {
    let mut read = |name: &str| zip.read_capped(name, METADATA_LIMIT).ok().flatten();
    let json = |bytes: Vec<u8>| -> Option<Value> {
        serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok()
    };
    let version = |version: Option<&str>| {
        let version = version?.trim();
        (!version.is_empty() && !version.contains("${")).then(|| version.to_owned())
    };
    for entry in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        let Some(bytes) = read(entry) else {
            continue;
        };
        let Ok(data) = crate::text::decode(&bytes).parse::<toml::Table>() else {
            continue;
        };
        let mods = data.get("mods").and_then(toml::Value::as_array);
        let Some(first) = mods
            .and_then(|mods| mods.first())
            .and_then(toml::Value::as_table)
        else {
            continue;
        };
        let field = |name| first.get(name).and_then(toml::Value::as_str);
        let Some(id) = field("modId") else {
            continue;
        };
        let declared = field("version");
        if declared.is_some_and(|version| version.trim() == "${file.jarVersion}") {
            let manifest = read("META-INF/MANIFEST.MF").map(|bytes| crate::text::decode(&bytes));
            let of_jar = manifest.iter().flat_map(|manifest| manifest.lines());
            let of_jar = of_jar
                .filter_map(|line| line.strip_prefix("Implementation-Version:"))
                .next();
            return Some((id.to_owned(), version(of_jar)));
        }
        return Some((id.to_owned(), version(declared)));
    }
    if let Some(fabric) = read("fabric.mod.json").and_then(json)
        && let Some(id) = fabric["id"].as_str()
    {
        return Some((id.to_owned(), version(fabric["version"].as_str())));
    }
    if let Some(quilt) = read("quilt.mod.json").and_then(json)
        && let Some(id) = quilt["quilt_loader"]["id"].as_str()
    {
        return Some((
            id.to_owned(),
            version(quilt["quilt_loader"]["version"].as_str()),
        ));
    }
    let info = read("mcmod.info").and_then(json)?;
    let mods = info.as_array().or_else(|| info["modList"].as_array())?;
    let id = mods.first()?["modid"].as_str()?;
    Some((id.to_owned(), version(mods[0]["version"].as_str())))
}

#[cfg(test)]
mod tests;
