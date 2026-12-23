//! A text its file has in several lines, some with words in colour.

use crate::placeholder::{Piece, pieces, plain};

/// The words `text` has in a colour or a style of their own.
pub(super) fn styled(text: &str) -> Vec<&str> {
    let closes = |code: &str| code.starts_with("</") || code.ends_with(['f', 'F', 'r', 'R']);
    let pieces = pieces(text);
    let words = pieces.windows(3).filter_map(|around| match around {
        [Piece::Code(from), Piece::Text(words), Piece::Code(to)] if !closes(from) && closes(to) => {
            Some(words.trim())
        }
        _ => None,
    });
    words.filter(|words| !words.is_empty()).collect()
}

/// Words in colour that the translation says again in another line, though
/// the source does not. They had to stay in the line that has their colour,
/// and the sentence was put together without them.
pub(super) fn said_twice(lines: &[(&str, &str)]) -> Option<String> {
    let lower =
        |words: Vec<&str>| -> Vec<String> { words.into_iter().map(str::to_lowercase).collect() };
    let (mut source, mut translated) = (String::new(), String::new());
    let mut coloured = Vec::new();
    for (had, has) in lines {
        source += &plain(had).to_lowercase();
        source.push('\n');
        translated += &plain(has).to_lowercase();
        translated.push('\n');
        coloured.push((lower(styled(had)), lower(styled(has))));
    }
    let count = |text: &str, words: &str| text.matches(words).count();
    for (had, has) in &coloured {
        if had.len() != has.len() {
            continue;
        }
        for (had, has) in had.iter().zip(has) {
            // Letters that are coloured one by one say nothing.
            if had.chars().filter(|c| c.is_alphabetic()).count() < 3 {
                continue;
            }
            let others = coloured.iter().flat_map(|(_, has)| has);
            let there = if has.chars().count() > 1 {
                // As a part of another name it is another thing.
                let within = others
                    .filter(|words| *words != has)
                    .map(|words| count(words, has));
                count(&translated, has) - within.sum::<usize>()
            } else {
                // One syllable is a part of many words.
                others.filter(|words| *words == has).count()
            };
            if there > count(&source, had).max(1) {
                return Some(has.clone());
            }
        }
    }
    None
}
