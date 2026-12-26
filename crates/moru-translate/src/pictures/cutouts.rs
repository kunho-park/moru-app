//! A second reading of what is to be translated: each piece cut out of its
//! picture and enlarged. A model that misreads a name would have it wrong
//! everywhere and find nothing amiss later, so words count only once two
//! looks agree on them.

use moru_picture::{Image, Piece, Reading, Role as Kind};
use serde_json::{Map, Value};

use super::{Reader, part, sheet};
use crate::prompt;

/// Looks at a piece after the first reading: a second one decides when the
/// first disagrees.
const LOOKS: usize = 2;

impl Reader<'_> {
    /// `reading` with the words two looks agree on; the others are left as
    /// they are in the picture. `None` when nobody could look again.
    pub(super) async fn agreed(&self, image: &Image, mut reading: Reading) -> Option<Reading> {
        let words = |piece: &Piece| {
            piece.role == Kind::Words && piece.text.chars().any(char::is_alphabetic)
        };
        // What was read in each piece until now, and what holds.
        let mut open: Vec<(usize, Vec<String>)> = Vec::new();
        for (at, piece) in reading.pieces.iter().enumerate() {
            if words(piece) {
                open.push((at, vec![piece.text.clone()]));
            }
        }
        for look in 0..LOOKS {
            if open.is_empty() {
                break;
            }
            let pieces: Vec<&Piece> = open.iter().map(|(at, _)| &reading.pieces[*at]).collect();
            let mut seen = Vec::with_capacity(pieces.len());
            for (count, sheet) in sheet::cutouts(image, &pieces, look) {
                seen.extend(self.cutouts(count, sheet).await?);
            }
            for ((at, read), seen) in open.iter_mut().zip(seen) {
                if let Some(same) = read.iter().find(|read| letters(read) == letters(&seen)) {
                    // Enlarged, its signs are read better, but the lines are
                    // the picture's.
                    let whole = seen.lines().count() == same.lines().count();
                    reading.pieces[*at].text = if whole { seen } else { same.clone() };
                    read.clear();
                } else {
                    read.push(seen);
                }
            }
            open.retain(|(_, read)| !read.is_empty());
        }
        let mut at = 0;
        reading.pieces.retain(|_| {
            at += 1;
            open.iter().all(|(open, _)| *open != at - 1)
        });
        Some(reading)
    }

    /// The texts of the `count` pieces on a sheet; asked for once more when
    /// the answer is none.
    async fn cutouts(&self, count: usize, sheet: Vec<u8>) -> Option<Vec<String>> {
        let (messages, sheet) = (prompt::cutouts(count), part(sheet));
        for _ in 0..super::TRIES {
            let told = |answer: &str| texts(&prompt::parse_object(answer).ok()?, count);
            if let Some(texts) = self.asked(&messages, &sheet, told).await? {
                return Some(texts);
            }
        }
        None
    }
}

fn texts(answer: &Map<String, Value>, count: usize) -> Option<Vec<String>> {
    let text = |number: usize| answer.get(&number.to_string())?.as_str();
    // One that is missing could not be read; without any it is no answer.
    let texts: Vec<Option<&str>> = (1..=count).map(text).collect();
    texts.iter().any(Option::is_some).then(|| {
        let texts = texts.into_iter().map(Option::unwrap_or_default);
        texts.map(|text| text.trim().to_owned()).collect()
    })
}

/// What two readings have to have in common: signs and breaks are easily
/// taken for others.
fn letters(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}
