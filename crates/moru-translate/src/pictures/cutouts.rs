//! A second reading of what is to be translated: each piece cut out of its
//! picture and enlarged. A model that misreads a name would have it wrong
//! everywhere, so words count only once two looks agree on them.

use std::collections::HashSet;

use moru_picture::{Image, Piece, Reading, Role as Kind};
use serde_json::{Map, Value};

use super::{Reader, part, sheet};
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
            if piece.role == Kind::Words && piece.text.chars().any(char::is_alphabetic) {
                open.push((at, vec![piece.text.clone()]));
            }
        }
        for line in sheet::LINES {
            if open.is_empty() {
                break;
            }
            let pieces: Vec<&Piece> = open.iter().map(|(at, _)| &reading.pieces[*at]).collect();
            let mut seen = Vec::with_capacity(pieces.len());
            for (count, sheet) in sheet::cutouts(image, &pieces, line) {
                seen.extend(self.cutouts(count, sheet).await?);
            }
            for ((at, read), seen) in open.iter_mut().zip(seen) {
                // Letters are read better enlarged, figures in the whole
                // picture, and a wrong year looks like a right one.
                let holds = figures(&seen) == figures(&read[0]);
                let same = read.iter().find(|read| letters(read) == letters(&seen));
                if let Some(same) = same.filter(|_| holds) {
                    // Signs, too, but where words and lines end shows in the
                    // picture.
                    let whole = words(&seen) == words(&read[0]);
                    let first = letters(same) == letters(&read[0]);
                    let text = if whole || !first { &seen } else { &read[0] };
                    reading.pieces[*at].text = text.clone();
                    read.clear();
                } else {
                    read.push(seen);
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
