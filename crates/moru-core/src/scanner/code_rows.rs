//! The texts in the code of mods as rows of the mods' language files. The
//! game mod looks for their translation there, so whatever becomes of a
//! language file's rows becomes of these too.

use std::collections::HashMap;

use super::{LangType, ScanResult, TranslationFile, mod_category, overrides};
use crate::archive;
use crate::handlers::{self, Handler};
use crate::jar::code_text::{self, CodeMod, CodeText, TextUse};
use crate::scene::{RowRef, Scene, SceneKind};

/// Rows in one scene, unless one class has more.
const MAX_ROWS: usize = 30;
/// Names shorter than this are what a shrinker leaves of one.
const MIN_NAME: usize = 4;

/// Adds the texts players see. What only shows in F3 or explains a setting in
/// its file is not worth translating.
pub(super) fn add(result: &mut ScanResult) {
    // The language file each jar has for each mod, and how it is written. The
    // folder of a mod before 1.13 may be small letters where its name isn't.
    let mut tables: HashMap<(String, String), usize> = HashMap::new();
    let (mut json, mut lang) = (0, 0);
    for (index, file) in result.translation_files.iter().enumerate() {
        if file.handler != Handler::Language || file.file_type != "mod" || file.entries.is_none() {
            continue;
        }
        if let Some((mount, namespace, locale, format)) =
            overrides::asset_language(&file.input_path)
            && locale.eq_ignore_ascii_case(&result.source_locale)
        {
            *(if format == "lang" {
                &mut lang
            } else {
                &mut json
            }) += 1;
            tables.insert((mount.to_owned(), namespace.to_ascii_lowercase()), index);
        }
    }
    let format = if lang > json { "lang" } else { "json" };
    let files = &mut result.translation_files;
    for found in &result.code {
        let texts: Vec<&CodeText> = found
            .texts
            .iter()
            .filter(|text| text.used == TextUse::Shown)
            .collect();
        if texts.is_empty() {
            continue;
        }
        let table = (found.jar.clone(), found.id.to_ascii_lowercase());
        let index = *tables.entry(table).or_insert_with(|| {
            let locale = &result.source_locale;
            files.push(new_file(found, &format!("{locale}.{format}")));
            files.len() - 1
        });
        let file = &mut files[index];
        let entries = file.entries.get_or_insert_default();
        for text in &texts {
            entries.insert(code_text::key(&found.id, &text.text), text.text.clone());
        }
        scenes(found, &texts, &file.input_path, &mut result.scenes);
    }
}

/// For a mod that has no language file of its own.
fn new_file(found: &CodeMod, name: &str) -> TranslationFile {
    let jar_name = handlers::file_name(&found.jar).to_owned();
    TranslationFile {
        input_path: archive::member_path(&found.jar, &format!("assets/{}/lang/{name}", found.id)),
        file_type: "mod",
        lang_type: LangType::Source,
        category: mod_category(&jar_name),
        jar_name: Some(jar_name),
        handler: Handler::Language,
        hash: 0,
        entries: None,
        parse_error: None,
        manual_review: Vec::new(),
    }
}

/// The key of such a row says nothing, but the class it is in does, and so
/// does the sentence it is a part of.
fn scenes(found: &CodeMod, texts: &[&CodeText], file: &str, scenes: &mut Vec<Scene>) {
    let mut left = texts;
    while !left.is_empty() {
        let mut end = 0;
        for class in left.chunk_by(|a, b| a.class == b.class) {
            if end > 0 && end + class.len() > MAX_ROWS {
                break;
            }
            end += class.len();
        }
        let (rows, rest) = left.split_at(end);
        left = rest;
        let key = |text: &CodeText| code_text::key(&found.id, &text.text);
        scenes.push(Scene {
            id: format!("{file}#{}", key(rows[0])),
            kind: SceneKind::Interface,
            rows: rows
                .iter()
                .map(|text| RowRef {
                    file: file.to_owned(),
                    key: key(text),
                })
                .collect(),
            about: format!("Text in the code of the mod {}", found.id),
            notes: rows.iter().map(|text| note(text)).collect(),
            shown: Vec::new(),
        });
    }
}

fn note(text: &CodeText) -> String {
    let class = text.class.rsplit('/').next().unwrap_or_default();
    let class = class.split('$').next().unwrap_or_default();
    let mut note = Vec::new();
    if class.len() >= MIN_NAME {
        note.push(format!("in {class}"));
    }
    if let Some(whole) = &text.whole {
        // With `%s` for the rest, a translation of the piece gets one too.
        let whole = whole.replace("%s", "…").replace("%%", "%");
        note.push(format!("a piece of \"{}\"", whole.trim()));
    }
    note.join(", ")
}
