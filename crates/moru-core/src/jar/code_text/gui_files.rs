//! The screens of RFTools, XNet and the other mods made with McJtyLib. Each is
//! a file in a small language of its own, the same since 1.12:
//!
//! ```text
//! button('apply','Apply') {
//!     hint(238,6,20,13)
//!     tooltips('Press to apply the','recipe to the crafter')
//! }
//! ```
//!
//! The mod reads it like code it has: what a button says is given to the
//! widget a class would give it to. So these are rows like the texts in code.

use std::iter::Peekable;
use std::str::Chars;

/// The widgets that show what their second parameter says.
const LABELS: [&str; 9] = [
    "label",
    "button",
    "togglebutton",
    "choicelabel",
    "colorchoicelabel",
    "enumchoicelabel",
    "scrollablelabel",
    "colorselector",
    "tagselector",
];

/// The namespace whose screen the file at `path` in a jar is.
pub fn namespace(path: &str) -> Option<&str> {
    let (namespace, below) = path.strip_prefix("assets/")?.split_once('/')?;
    (below.starts_with("gui/") && below.ends_with(".gui")).then_some(namespace)
}

/// The texts of a screen in the file's order. A tooltip is one, with the line
/// breaks it has.
pub fn texts(file: &str) -> Vec<String> {
    let mut tokens = Tokens(file.chars().peekable());
    let mut found = Vec::new();
    // The commands the next one is in, and the one just read.
    let mut around: Vec<String> = Vec::new();
    let mut last = String::new();
    while let Some(token) = tokens.next() {
        match token {
            Token::Said(command) => last = command,
            Token::Sign('(') => {
                let mut said = Vec::new();
                while let Some(token) = tokens.next().filter(|token| *token != Token::Sign(')')) {
                    if let Token::Said(parameter) = token {
                        said.push(parameter);
                    }
                }
                let is_in = |outer: &[&str]| {
                    let around = around.iter().rev().map(String::as_str);
                    around.take(outer.len()).eq(outer.iter().copied())
                };
                let text = match last.as_str() {
                    "tooltips" => Some(said.join("\n")),
                    "choice" if is_in(&["choices", "choicelabel"]) => said.into_iter().next(),
                    "suffix" if is_in(&["scrollablelabel"]) => said.into_iter().next(),
                    label if LABELS.contains(&label) => said.into_iter().nth(1),
                    _ => None,
                };
                found.extend(text);
            }
            Token::Sign('{') => around.push(std::mem::take(&mut last)),
            Token::Sign('}') => {
                around.pop();
            }
            Token::Sign(_) => {}
        }
    }
    found
}

#[derive(Debug, PartialEq)]
enum Token {
    /// A word, a number, or what stands between quotes.
    Said(String),
    Sign(char),
}

/// As Java's `StreamTokenizer` reads it.
struct Tokens<'a>(Peekable<Chars<'a>>);

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let chars = &mut self.0;
        loop {
            let first = chars.next()?;
            return Some(match first {
                _ if first <= ' ' => continue,
                '/' => {
                    while chars.next_if(|c| !matches!(c, '\n' | '\r')).is_some() {}
                    continue;
                }
                '\'' | '"' => Token::Said(quoted(chars, first)),
                _ if is_word(first) => {
                    let mut word = String::from(first);
                    while let Some(next) = chars.next_if(|&c| is_word(c)) {
                        word.push(next);
                    }
                    Token::Said(word)
                }
                _ => Token::Sign(first),
            });
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-') || c >= '\u{a0}'
}

/// The rest up to `quote`, which the end of the line closes too.
fn quoted(chars: &mut Peekable<Chars>, quote: char) -> String {
    let mut text = String::new();
    while let Some(next) = chars.next_if(|c| !matches!(c, '\n' | '\r')) {
        if next == quote {
            break;
        }
        text.push(match next {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some(octal @ '0'..='7') => {
                    let mut code = octal as u32 - '0' as u32;
                    for _ in 0..if octal <= '3' { 2 } else { 1 } {
                        let Some(digit) = chars.next_if(|c| matches!(c, '0'..='7')) else {
                            break;
                        };
                        code = code * 8 + digit as u32 - '0' as u32;
                    }
                    char::from(code as u8)
                }
                Some(itself) => itself,
                None => break,
            },
            c => c,
        });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_says_what_its_widgets_say() {
        let file = r"window {
            size(256,236) // the texture's
            action('apply','crafter.apply')
            panel('','positional') {
                bg1('rftoolsutility:textures/gui/crafter.png')
                button('apply','Apply') {
                    hint(-238,6,20,13)
                    tooltips('Press to apply the','recipe to the crafter')
                }
                togglebutton('channel1','1') { tooltips('Edit channel 1') }
                label('','Don\'t wait') { horizalign('ALIGN_LEFT') color(-14531414) }
                choicelabel('mode') {
                    choices {
                        choice('Ext') { tooltips('It\'s in the','external buffer','§e(again)') }
                        choice(Off)
                    }
                }
                imagechoicelabel('redstone') {
                    choices {
                        choice('Ignored') { tooltips('Redstone mode:','Ignored') image('a:b.png') }
                    }
                }
                scrollablelabel('power') { suffix(' RF') }
                panel('Name','horizontal')
                textfield('name','no label')
            }
        }";
        assert_eq!(
            texts(file),
            [
                "Apply",
                "Press to apply the\nrecipe to the crafter",
                "1",
                "Edit channel 1",
                "Don't wait",
                "Ext",
                "It's in the\nexternal buffer\n§e(again)",
                "Off",
                "Redstone mode:\nIgnored",
                " RF",
            ]
        );
    }

    #[test]
    fn a_broken_file_ends() {
        let file = "label('a','One') { tooltips('Two\nlabel('b',\"Three\\";
        for end in (0..=file.len()).filter(|&end| file.is_char_boundary(end)) {
            texts(&file[..end]);
        }
        assert_eq!(texts(file), ["One", "Two\nlabel\nb\nThree"]);
        assert!(texts("}}}) ((( {{{ \\ / ' \u{0} label(").is_empty());
    }

    #[test]
    fn only_screens_are_read() {
        assert_eq!(namespace("assets/xnet/gui/router.gui"), Some("xnet"));
        for other in [
            "assets/xnet/textures/gui/router.png",
            "assets/xnet/lang/en_us.json",
            "data/xnet/gui/router.gui",
            "assets/router.gui",
        ] {
            assert_eq!(namespace(other), None, "{other}");
        }
    }
}
