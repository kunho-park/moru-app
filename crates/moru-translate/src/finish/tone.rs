//! One way of talking per voice. A guide book that is polite on sixteen
//! pages and not on three was written by several hands, and its reader hears
//! them.

use std::collections::HashMap;

use moru_core::quality;
use moru_core::scene::{SAID_BY, Scene, SceneKind};

use super::Placed;
use super::sheet::Sheet;
use crate::context::family;

/// Fewer texts than this don't tell how their voice talks.
const MIN_TEXTS: usize = 5;

/// The rows that one voice says, for each voice.
pub(super) struct Voices(Vec<Vec<usize>>);

impl Voices {
    pub fn of(sheet: &Sheet<'_>, scenes: &[Scene], placed: &[Placed]) -> Self {
        let mut voices: HashMap<String, Vec<usize>> = HashMap::new();
        for Placed { scene, rows } in placed {
            for &(row, at) in rows {
                if sheet.rows[row].name.is_none()
                    && let Some(voice) = voice(&scenes[*scene], at)
                {
                    voices.entry(voice).or_default().push(row);
                }
            }
        }
        let mut voices: Vec<Vec<usize>> = voices.into_values().collect();
        voices.retain(|rows| rows.len() >= MIN_TEXTS);
        Voices(voices)
    }

    /// The rows that are polite where their voice is not, or the other way
    /// round, with what to say of them. `text` gives what a row says. A
    /// voice that is one as often as the other has no way of its own.
    pub fn strays<'t>(
        &self,
        locale: &str,
        text: impl Fn(usize) -> Option<&'t str>,
    ) -> HashMap<usize, String> {
        let mut strays = HashMap::new();
        for rows in &self.0 {
            let told = rows
                .iter()
                .filter_map(|&row| Some((row, quality::is_polite(locale, text(row)?)?)));
            let told: Vec<(usize, bool)> = told.collect();
            let polite = told.iter().filter(|(_, polite)| *polite).count();
            let (is_polite, most) = match polite * 2 > told.len() {
                true => (true, polite),
                false => (false, told.len() - polite),
            };
            if told.len() < MIN_TEXTS || most * 4 < told.len() * 3 {
                continue;
            }
            let (here, there) = match is_polite {
                true => ("Speaks plainly", "politely"),
                false => ("Speaks politely", "plainly"),
            };
            let said = format!(
                "{here}, but {most} of the {} texts like it speak {there}: give it the voice that \
                 \"This pack\" has for such a text, or else theirs, and keep its bite",
                told.len()
            );
            let other = told.into_iter().filter(|(_, polite)| *polite != is_polite);
            strays.extend(other.map(|(row, _)| (row, said.clone())));
        }
        strays
    }
}

/// Whose words a row of `scene` is: its speaker's, or those of the texts like
/// it in its file or its book. Signs are anybody's.
fn voice(scene: &Scene, at: usize) -> Option<String> {
    let row = &scene.rows[at];
    let note = scene.notes.get(at).map_or("", String::as_str);
    let who = note
        .split([',', ';'])
        .find(|note| note.starts_with(SAID_BY));
    match (who, scene.kind) {
        (Some(who), _) if !who.ends_with(" somebody") => Some(who.to_owned()),
        (None, SceneKind::World | SceneKind::Names) => None,
        _ => {
            let entry = ["/entries/", "/categories/"];
            let entry = entry.iter().find_map(|folder| row.file.find(folder));
            let book = &row.file[..entry.unwrap_or(row.file.len())];
            Some(format!("{book}\n{}", family(&row.key)))
        }
    }
}
