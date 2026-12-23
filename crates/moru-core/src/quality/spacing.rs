//! Spaces, punctuation and brackets that a language writes in one way.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::glossary::LangPair;
use crate::placeholder::{Piece, pieces, plain};
use crate::script::Script;

/// ` (Ember Core)`, in either width.
static BRACKETED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r" ?[(（]([A-Za-z][A-Za-z '’-]+)[)）]").expect("bracket pattern compiles")
});

/// `text` in the paragraphs of its source: as many lines, with nothing in
/// those that have nothing there.
fn paragraphed(source: &str, text: &str) -> Option<String> {
    let is_blank = |line: &&str| line.trim().is_empty();
    let (own, mut said) = (source.split('\n'), text.split('\n'));
    let written = own.clone().filter(|line| !is_blank(line)).count();
    let alike = written == said.clone().filter(|line| !is_blank(line)).count();
    if !alike || own.clone().count() == said.clone().count() {
        return None;
    }
    let lines = own.map(|line| match is_blank(&line) {
        true => line,
        false => said.find(|line| !is_blank(line)).unwrap_or_default(),
    });
    Some(lines.collect::<Vec<_>>().join("\n"))
}

pub(super) fn tidy(pair: &LangPair, source: &str, translated: String) -> String {
    let mut text = translated;
    if source.contains('\n')
        && let Some(set) = paragraphed(source, &text)
    {
        text = set;
    }
    if Script::of(&pair.target).is_some() && text.contains(['(', '（']) {
        for range in originals(source, &text).into_iter().rev() {
            text.replace_range(range, "");
        }
    }
    if text.contains("  ") && !source.contains("  ") {
        text = single_spaced(&text);
    }
    match pair.target.as_str() {
        "zh_cn" | "zh_tw" | "zh_hk" => widened(&text, &['，', '。', '！', '？', '：', '；']),
        "ja_jp" => widened(&text, &['、', '。', '！', '？', '：', '；']),
        _ => text,
    }
}

/// Brackets of `text` that repeat, in the words of `source`, what is in front
/// of them.
fn originals(source: &str, text: &str) -> Vec<Range<usize>> {
    let seen = plain(source).to_lowercase();
    let mut found = Vec::new();
    let mut at = 0;
    let mut named = false;
    for piece in pieces(text) {
        let (Piece::Text(literal)
        | Piece::Code(literal)
        | Piece::Value(literal)
        | Piece::Break(literal)) = piece;
        if matches!(piece, Piece::Text(_)) {
            for bracket in BRACKETED_RE.captures_iter(literal) {
                let (Some(all), Some(name)) = (bracket.get(0), bracket.get(1)) else {
                    continue;
                };
                let name = name.as_str().to_lowercase();
                let own = ['(', '（', '[']
                    .iter()
                    .any(|open| seen.contains(&format!("{open}{name}")));
                let after = named || literal[..all.start()].contains(char::is_alphabetic);
                if after && !own && seen.contains(&name) {
                    found.push(at + all.start()..at + all.end());
                }
            }
            named |= literal.contains(char::is_alphabetic);
        }
        at += literal.len();
    }
    found
}

/// Runs of spaces inside the text as one space.
fn single_spaced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let body = text.trim_matches(' ');
    let lead = text.len() - text.trim_start_matches(' ').len();
    out.push_str(&text[..lead]);
    for c in body.chars() {
        if c != ' ' || !out.ends_with(' ') {
            out.push(c);
        }
    }
    out.push_str(&text[lead + body.len()..]);
    out
}

/// Half-width punctuation behind a Chinese or Japanese letter in the width
/// of the letters. `marks` are what `,` `.` `!` `?` `:` `;` become.
fn widened(text: &str, marks: &[char; 6]) -> String {
    const HALF: [char; 6] = [',', '.', '!', '?', ':', ';'];
    if !text.contains(HALF) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    // Whether the letter before, codes aside, is one of the language.
    let mut own = false;
    let pieces = pieces(text);
    let last = pieces.len() - 1;
    for (index, piece) in pieces.into_iter().enumerate() {
        match piece {
            Piece::Code(code) => out.push_str(code),
            Piece::Value(literal) | Piece::Break(literal) => {
                out.push_str(literal);
                own = false;
            }
            Piece::Text(words) => {
                let mut rest = words.chars().peekable();
                while let Some(c) = rest.next() {
                    let next = rest.peek().copied();
                    let mark = HALF.iter().position(|half| *half == c);
                    // `...` and `:)` are no full stop and no colon, and the
                    // one of `.jar` or `!help` belongs to what follows.
                    let alone = next.is_none_or(|next| next.is_whitespace() || !next.is_ascii());
                    match mark {
                        Some(mark) if own && alone => {
                            out.push(marks[mark]);
                            // The mark is as wide as itself and a space, but
                            // something may be joined to the end of a text.
                            if next == Some(' ') {
                                rest.next();
                                if index == last && rest.peek().is_none() {
                                    out.push(' ');
                                }
                            }
                        }
                        _ => out.push(c),
                    }
                    own = matches!(Script::of_char(c), Some(Script::Han | Script::Kana))
                        || matches!(c, 'ー' | '」' | '』' | '”' | '）');
                }
            }
        }
    }
    out
}
