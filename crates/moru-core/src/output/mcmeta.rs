//! `output/mcmeta_text.py`: fit the `pack.mcmeta` description into the
//! two visual lines the resource-pack screen shows. The screen drops the
//! overflow from the end, where the moru.gg link sits, so the description
//! is trimmed from the front instead.

/// The client's wrap width.
pub const LINE_WIDTH: usize = 157;
/// The wrap width once the pack list shows a scrollbar (1.21.11+).
pub const SAFE_LINE_WIDTH: usize = 151;
pub const MAX_LINES: usize = 2;
const SECTION: char = '§';

/// Advance width of one character in the default font, the 1px gap
/// included.
pub fn char_advance(c: char) -> usize {
    match c {
        '\u{2014}' => return 9,
        '\u{2013}' => return 7,
        '\u{2026}' => return 8,
        '\u{B7}' => return 2,
        '!' | '\'' | ',' | '.' | ':' | ';' | 'i' | '|' => return 2,
        '`' | 'l' => return 3,
        '"' | '(' | ')' | '*' | 'I' | '[' | ']' | 't' | '{' | '}' | ' ' => return 4,
        '<' | '>' | 'f' | 'k' => return 5,
        '@' | '~' => return 7,
        _ => {}
    }
    let code = u32::from(c);
    if (0xAC00..0xD7B0).contains(&code) {
        return 8;
    }
    const WIDE: [(u32, u32); 8] = [
        (0x1100, 0x11FF),
        (0x3001, 0x30FF),
        (0x3130, 0x318F),
        (0x3200, 0x9FFF),
        (0xA960, 0xA97F),
        (0xD7B0, 0xD7FF),
        (0xF900, 0xFAFF),
        (0xFF01, 0xFF5E),
    ];
    if WIDE.iter().any(|&(low, high)| (low..=high).contains(&code)) {
        return 9;
    }
    if code == 0x200C {
        return 0;
    }
    6
}

/// Rendered width, `§x` formatting pairs skipped.
pub fn text_width(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut total = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == SECTION && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        total += char_advance(chars[index]);
        index += 1;
    }
    total
}

/// The client's visual lines: explicit `\n` breaks and width wraps in one
/// list, wraps preferring the last space (consumed) and else mid-word.
pub fn visual_lines(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::new();
    let mut current: Vec<char> = Vec::new();
    let mut current_width = 0;
    let mut break_at: Option<usize> = None;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if c == '\n' {
            lines.push(current.drain(..).collect());
            current_width = 0;
            break_at = None;
            index += 1;
            continue;
        }
        if c == SECTION && index + 1 < chars.len() {
            current.extend(&chars[index..index + 2]);
            index += 2;
            continue;
        }
        let advance = char_advance(c);
        if current_width + advance > width && !current.is_empty() {
            match break_at {
                Some(at) => {
                    lines.push(current[..at].iter().collect());
                    current = current[at + 1..].to_vec();
                }
                None => lines.push(current.drain(..).collect()),
            }
            current_width = text_width(&current.iter().collect::<String>());
            break_at = None;
            continue;
        }
        if c == ' ' {
            break_at = Some(current.len());
        }
        current.push(c);
        current_width += advance;
        index += 1;
    }
    lines.push(current.into_iter().collect());
    lines
}

pub fn fits(text: &str, width: usize, max_lines: usize) -> bool {
    visual_lines(text, width).len() <= max_lines
}

/// Drop leading space-separated tokens until the text fits; keep the last
/// token (the URL) when nothing else does. A fitting text is unchanged.
pub fn fit_description(text: &str) -> String {
    if fits(text, SAFE_LINE_WIDTH, MAX_LINES) {
        return text.to_owned();
    }
    let tokens: Vec<&str> = text.split(' ').collect();
    for start in 1..tokens.len() {
        let candidate = tokens[start..].join(" ");
        if fits(&candidate, SAFE_LINE_WIDTH, MAX_LINES) {
            return candidate;
        }
    }
    tokens.last().copied().unwrap_or("").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // tests/test_mcmeta_text.py
    #[test]
    fn widths() {
        assert_eq!(text_width("모루"), 16);
        assert_eq!(text_width("—"), 9);
        assert_eq!(text_width("한"), 8);
        assert_eq!(text_width("漢"), 9);
        assert_eq!(text_width("§aab"), 12);
    }

    #[test]
    fn explicit_newline_does_not_reserve_a_line() {
        let text = format!("{}\nmoru.gg", "가".repeat(30));
        let lines = visual_lines(&text, SAFE_LINE_WIDTH);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2], "moru.gg");
        assert!(!fits(&text, SAFE_LINE_WIDTH, MAX_LINES));
    }

    #[test]
    fn wrapping_breaks_on_the_last_space_and_consumes_it() {
        let lines = visual_lines("aaaaaaaaaaaa bbbbbbbbbbbb", 100);
        assert_eq!(lines[0], "aaaaaaaaaaaa");
        assert!(lines[1].starts_with('b'));
        let lines = visual_lines(&"a".repeat(40), 60);
        assert!(lines.len() > 1 && lines.iter().all(|line| text_width(line) <= 60));
    }

    #[test]
    fn fitting_keeps_the_url() {
        let fitting = "v4.1.2 / §a모루§7로 번역됨 — §amoru.gg";
        assert_eq!(fit_description(fitting), fitting);
        let long = format!("{} §amoru.gg", "verylongversionprefix ".repeat(12));
        let fitted = fit_description(&long);
        assert!(fitted.ends_with("moru.gg"));
        assert!(fits(&fitted, SAFE_LINE_WIDTH, MAX_LINES));
    }
}
