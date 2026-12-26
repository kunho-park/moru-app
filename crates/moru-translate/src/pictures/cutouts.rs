//! A second reading of what is to be translated: each piece cut out of its
//! picture and enlarged. A model that misreads a name would have it wrong
//! everywhere, so words count only once two looks agree on them.

use std::collections::HashSet;

use moru_picture::{Image, Piece, Reading, Role as Kind};
use serde_json::{Map, Value};

use super::{Reader, is_translated, part, sheet};
use crate::prompt;

impl Reader<'_> {
    /// `reading` with the words two looks agree on. Where they don't, the
    /// whole block stays as it is in the picture. `None` when nobody could
    /// look again.
    pub(super) async fn agreed(&self, image: &Image, mut reading: Reading) -> Option<Reading> {
        // What was read in each piece until now, the look at the whole
        // picture first.
        let mut open: Vec<(usize, Vec<String>)> = Vec::new();
        for (at, piece) in reading.pieces.iter().enumerate() {
            if is_translated(piece) {
                open.push((at, vec![piece.text.clone()]));
            }
        }
        for look in sheet::LOOKS {
            if open.is_empty() {
                break;
            }
            let pieces: Vec<&Piece> = open.iter().map(|(at, _)| &reading.pieces[*at]).collect();
            let mut seen = Vec::with_capacity(pieces.len());
            for (count, sheet) in sheet::cutouts(image, &pieces, look) {
                seen.extend(self.cutouts(count, sheet).await?);
            }
            for ((at, read), seen) in open.iter_mut().zip(seen) {
                match confirmed(read, &seen) {
                    Some(text) => {
                        let piece = &mut reading.pieces[*at];
                        piece.text = text;
                        // Some models count degrees the other way round.
                        piece.angle *= look.turn;
                        read.clear();
                    }
                    None => read.push(seen),
                }
            }
            open.retain(|(_, read)| !read.is_empty());
        }
        let blocks = moru_picture::blocks(image.width, image.height, &reading.pieces);
        let unsure: HashSet<usize> = open.iter().map(|(at, _)| blocks[*at]).collect();
        for (piece, block) in reading.pieces.iter_mut().zip(blocks) {
            if piece.role == Kind::Words && unsure.contains(&block) {
                piece.role = Kind::Unsure;
            }
        }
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
        // Some write the break as two characters.
        let text = |text: &str| text.replace("\\n", "\n").trim().to_owned();
        texts.map(text).collect()
    })
}

/// What a piece says when it was `read` that way before, the whole picture
/// first, and is `seen` now; `None` while that is not sure.
fn confirmed(read: &[String], seen: &str) -> Option<String> {
    let first = &read[0];
    if letters(seen).is_empty() {
        return None;
    }
    // A sign too few makes another command.
    if is_command(first) || is_command(seen) {
        let same = read.iter().all(|read| signs(read) == signs(seen));
        return (same && read.len() > 1).then(|| first.clone());
    }
    // Letters are read better enlarged, figures in the whole picture, and a
    // wrong year looks like a right one.
    let same = read.iter().find(|read| letters(read) == letters(seen));
    let same = same.filter(|_| figures(first) == figures(seen))?;
    // Signs are read better enlarged, too, but where words and lines end shows
    // in the picture.
    let whole = words(seen) == words(first) || letters(same) != letters(first);
    Some(if whole {
        seen.to_owned()
    } else {
        first.clone()
    })
}

fn is_command(text: &str) -> bool {
    let command = |word: &str| {
        let name = word.strip_prefix('/');
        name.is_some_and(|name| name.starts_with(char::is_alphabetic))
    };
    text.split_whitespace().any(command)
}

/// Everything there is to see in it.
fn signs(text: &str) -> String {
    let signs = text.chars().filter(|c| !c.is_whitespace());
    signs.flat_map(char::to_lowercase).collect()
}

/// How many are in each line.
fn words(text: &str) -> Vec<usize> {
    let words = |line: &str| line.split_whitespace().count();
    text.lines().map(words).collect()
}

fn figures(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// What two readings have to have in common: signs and breaks are easily
/// taken for others.
fn letters(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}
