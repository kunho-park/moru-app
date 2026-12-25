//! What a text is to the player, how much room it has, and what the game
//! would do to a translation that needs more.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use super::sentence::Part;
use super::typed;
use super::visit::SiteId;
use crate::font::halves;
use crate::glossary::miner::name_key_prefix;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Class {
    Sign(Board),
    /// A page of a written book.
    Page,
    /// A page of a book and quill: plain text.
    Quill,
    /// A written book's title, and an objective's or a team's name before
    /// Java 1.13.
    Title,
    /// What a team puts around its members' names before Java 1.13.
    Affix,
    /// What an item, an entity or a container is called.
    Name(Named),
    /// Whoever has a score, one word in a command.
    Holder,
    Lore,
    /// Any other component: messages, titles, displays.
    Text,
    /// The rest of a command's line, as chat prints it.
    Chat,
    /// A line of a text file.
    Line,
    /// Words a map puts into a text later, with quotes around them that they
    /// must not end.
    Kept,
    /// A line the map types out, a list with a letter in each element. The
    /// lines of the unit are its runs, and their pieces the elements.
    Typed,
}

/// What has a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Named {
    Item,
    Entity,
    Container,
}

impl Named {
    pub const ALL: [Named; 3] = [Named::Item, Named::Entity, Named::Container];

    /// By the first part of the name's key.
    pub fn of(kind: &str) -> Self {
        match kind {
            "item" => Named::Item,
            "container" => Named::Container,
            _ => Named::Entity,
        }
    }
}

/// What is said in one place: the pieces of its components, one list per
/// component. Two places with the same unit get the same translation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Unit {
    pub class: Class,
    pub lines: Vec<Vec<Part>>,
}

impl Unit {
    pub fn of(class: Class, text: &str) -> Self {
        Unit {
            class,
            lines: vec![vec![Part::plain(text)]],
        }
    }

    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().flatten().filter_map(Part::text)
    }

    /// Where its only text is, when the rest of its pieces are empty.
    fn only(&self) -> Option<(usize, usize)> {
        let mut found = None;
        for (line, parts) in self.lines.iter().enumerate() {
            for (index, part) in parts.iter().enumerate() {
                if part.text() != Some("") && found.replace((line, index)).is_some() {
                    return None;
                }
            }
        }
        found
    }

    /// The text of a unit that has just one.
    pub fn single(&self) -> Option<&str> {
        self.only()
            .and_then(|(line, index)| self.lines[line][index].text())
    }

    /// Everything it shows, as a selector's `name` compares it.
    pub fn plain(&self) -> String {
        self.texts().collect()
    }

    /// Everything it shows, line by line, for a person to recognize.
    pub fn shown(&self) -> String {
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|parts| parts.iter().filter_map(Part::text).collect())
            .collect();
        lines.join("\n").trim_matches('\n').to_owned()
    }

    /// The answer that keeps all of it.
    pub fn kept(&self) -> Answer {
        let kept = |parts: &Vec<Part>| NewLine {
            texts: vec![None; parts.len()],
            ..NewLine::default()
        };
        self.lines.iter().map(kept).collect()
    }
}

/// What a line of a unit becomes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct NewLine {
    /// The new text of each piece; `None` keeps it.
    pub texts: Vec<Option<String>>,
    /// The piece that goes to the place of each; empty when all stay.
    pub order: Vec<usize>,
    /// Words of their own after the piece in a place.
    pub added: Vec<(usize, String)>,
}

impl NewLine {
    pub fn is_kept(&self) -> bool {
        self.texts.iter().all(Option::is_none) && self.order.is_empty() && self.added.is_empty()
    }
}

/// What each line of a unit becomes.
pub(super) type Answer = Vec<NewLine>;

/// The translations to put into a copy.
#[derive(Default)]
pub(super) struct Answers {
    /// By what has the name, in the order of [`Named`].
    pub names: HashMap<String, [Option<String>; 3]>,
    /// Whoever has a score, as commands write it.
    pub holders: HashMap<String, String>,
    /// The same words can have another translation where they mean something
    /// else: one answer for each group of places.
    pub units: HashMap<Unit, Vec<Option<Answer>>>,
    /// The group of a place that is not in the first one.
    pub groups: HashMap<SiteId, usize>,
    /// Places that don't get what their unit gets: a step of a line that is
    /// typed out, or words that stay as something else than a screen has them.
    pub apart: HashMap<SiteId, Option<Answer>>,
    /// What commands put into a line letter by letter, and which line it is.
    pub letters: HashMap<SiteId, (Arc<Unit>, String)>,
}

impl Answers {
    pub fn name(&self, name: &str, of: Named) -> Option<&str> {
        self.names.get(name)?[of as usize].as_deref()
    }

    /// `loose`: a component that may be anything's name takes the name's
    /// translation.
    pub fn of(&self, unit: &Unit, place: SiteId, loose: bool) -> Option<Answer> {
        if let Some(own) = self.apart.get(&place) {
            return own.clone();
        }
        let named = match unit.class {
            Class::Name(of) => Some(of),
            _ => loose.then_some(Named::Item),
        };
        if let Some(of) = named
            && let Some((line, index)) = unit.only()
            && let Some(name) = unit.lines[line][index]
                .text()
                .and_then(|name| self.name(name, of))
        {
            let mut answer = unit.kept();
            answer[line].texts[index] = Some(name.to_owned());
            return Some(answer);
        }
        let answers = self.units.get(unit)?;
        let group = match answers.len() {
            1 => 0,
            _ => self.groups.get(&place).copied().unwrap_or(0),
        };
        answers.get(group)?.clone()
    }
}

/// Whether there is a word in `text` besides format codes and arguments. A
/// path or an ID, as map makers name what no one is meant to see, is none.
pub(super) fn worded(text: &str) -> bool {
    let id = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-./:".contains(c);
    if text.trim_end_matches(':').contains(['/', ':']) && text.chars().all(id) {
        return false;
    }
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            '$' if chars.peek() == Some(&'(') => {
                chars.find(|c| *c == ')');
            }
            '%' => {
                while chars.next_if(|c| c.is_ascii_digit() || *c == '$').is_some() {}
                chars.next_if(char::is_ascii_alphabetic);
            }
            _ if c.is_alphabetic() => return true,
            _ => {}
        }
    }
    false
}

/// Whether `text` is what map makers call things in their commands: `ball_2`,
/// `door.left`, `hpBar`.
pub(super) fn is_tag(text: &str) -> bool {
    let inside = |c: char| c.is_ascii_alphanumeric() || "_-.[]:/=".contains(c);
    text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.chars().all(inside)
        && (text.trim_matches('_').contains('_')
            || (text.starts_with(|c: char| c.is_ascii_lowercase())
                && text.contains(|c: char| c != '-' && !c.is_ascii_lowercase())))
}

const SLUG_CHARS: usize = 40;

/// `text` as part of a row's key. A word that would make the key look like a
/// game object's (`item.…`) gets an underscore.
pub(super) fn slug(text: &str) -> String {
    let mut slug = String::new();
    let mut length = 0;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
            length += 1;
        } else if !slug.is_empty() && !slug.ends_with('_') {
            slug.push('_');
            length += 1;
        }
        if length >= SLUG_CHARS {
            break;
        }
    }
    slug.truncate(slug.trim_end_matches('_').len());
    if slug.is_empty() {
        slug.push_str("text");
    }
    if name_key_prefix(&format!("{slug}.")).is_some() {
        slug.push('_');
    }
    slug
}

/// `<Guide> Welcome!`: who speaks, and what is left for the line. The angle
/// brackets are chat's, and the name in them is somebody's.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Speaker<'t> {
    pub before: &'t str,
    pub name: &'t str,
    pub between: &'t str,
    pub line: &'t str,
}

pub(super) fn speaker(text: &str) -> Option<Speaker<'_>> {
    /// The end of the spaces and format codes from `at`.
    fn past(text: &str, mut at: usize) -> usize {
        while let Some(c) = text[at..].chars().next() {
            if c == '§' {
                at += c.len_utf8();
                at += text[at..].chars().next().map_or(0, char::len_utf8);
            } else if c.is_whitespace() {
                at += c.len_utf8();
            } else {
                break;
            }
        }
        at
    }
    let open = past(text, 0);
    let inside = text[open..].strip_prefix('<')?;
    let start = past(text, open + 1);
    let close = open + 1 + inside.find('>')?;
    let mut end = text.get(start..close)?.trim_end().len() + start;
    // Codes that end the name's colour before the bracket.
    while let Some(at) = text[start..end]
        .rfind('§')
        .filter(|at| text[start + at..end].chars().count() == 2)
    {
        end = start + text[start..start + at].trim_end().len();
    }
    let name = &text[start..end];
    let named = worded(name)
        && name.chars().count() <= 40
        && !name.contains(['<', '\n', '§', '@', '=', '/'])
        && !name.contains("$(");
    let after = past(text, close + 1);
    named.then(|| Speaker {
        before: &text[..start],
        name,
        between: &text[end..after],
        line: &text[after..],
    })
}

// --- room ---------------------------------------------------------------------

pub(super) const SIGN_LINES: u8 = 4;
/// Halves of the pixels a line of a sign has; a longer one is cut at its first
/// word that doesn't fit.
const SIGN_WIDTH: u32 = 2 * 90;
const HANGING_SIGN_WIDTH: u32 = 2 * 60;
/// What a sign's line kept before Java 1.8.
const OLD_SIGN_UNITS: usize = 15;
const PAGE_WIDTH: u32 = 2 * 114;
const PAGE_LINES: usize = 14;
const TITLE_UNITS: usize = 32;
const AFFIX_UNITS: usize = 16;
/// Of a name with a score, before Java 1.18.
const HOLDER_UNITS: usize = 40;
/// A book and quill's page.
const QUILL_UNITS: usize = 1024;

/// Writes with the game's default font. A map may have one of its own, and
/// then the widths are only a guess.
#[derive(Clone, Copy)]
struct Pen {
    bold: bool,
    /// What `§r` goes back to.
    style: bool,
}

impl Pen {
    fn new(bold: bool) -> Self {
        Pen { bold, style: bold }
    }

    /// The visible characters of `text` with their widths in halves of a
    /// pixel.
    fn glyphs(mut self, text: &str) -> impl Iterator<Item = (usize, char, u32)> {
        let mut chars = text.char_indices();
        std::iter::from_fn(move || {
            loop {
                let (at, c) = chars.next()?;
                if c != '§' {
                    return Some((at, c, halves(c, self.bold)));
                }
                if let Some((_, code)) = chars.next() {
                    self.turn(code);
                }
            }
        })
    }

    fn width(self, text: &str) -> u32 {
        self.glyphs(text).map(|(.., width)| width).sum()
    }

    /// Follows the format codes of `text`.
    fn after(mut self, text: &str) -> Self {
        let mut codes = text.split('§');
        codes.next();
        for code in codes.filter_map(|part| part.chars().next()) {
            self.turn(code);
        }
        self
    }

    fn turn(&mut self, code: char) {
        match code.to_ascii_lowercase() {
            'l' => self.bold = true,
            'r' => self.bold = self.style,
            '0'..='9' | 'a'..='f' => self.bold = false,
            _ => {}
        }
    }
}

/// Han and kana run on without spaces, so a line may end after any of them.
pub(super) fn unspaced(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{a4cf}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}')
}

pub(super) fn hangul(c: char) -> bool {
    matches!(c, '\u{ac00}'..='\u{d7a3}')
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The format codes still on at the end of `line`.
fn active_codes(line: &str, codes: &mut String) {
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '§' {
            continue;
        }
        let Some(code) = chars.next() else {
            return;
        };
        match code.to_ascii_lowercase() {
            'r' => codes.clear(),
            '0'..='9' | 'a'..='f' => {
                codes.clear();
                codes.extend(['§', code]);
            }
            'k'..='o' => codes.extend(['§', code]),
            _ => {}
        }
    }
}

/// Lines the game makes of a book page. One that is too long goes on in the
/// next from its last space, or in the middle of a word when it has none.
fn page_lines(text: &str) -> usize {
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let mut width = 0;
        // What stands after the last space of the line.
        let mut word = None;
        for (_, c, letter) in Pen::new(false).glyphs(line) {
            let space = c == ' ';
            if width > 0 && width + letter > PAGE_WIDTH {
                lines += 1;
                width = if space { 0 } else { word.unwrap_or(0) + letter };
                word = None;
            } else {
                width += letter;
                word = if space {
                    Some(0)
                } else {
                    word.map(|word| word + letter)
                };
            }
        }
    }
    lines
}

// --- signs ---------------------------------------------------------------------

/// The sign a text is on, as far as it decides how much a line holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Board {
    /// The ones there is a place for: a command may give a sign fewer.
    pub lines: u8,
    pub hanging: bool,
    /// Its text is bold, which makes every letter wider.
    pub bold: bool,
    /// From before Java 1.8, when a line ended after 15 characters.
    pub old: bool,
}

impl Default for Board {
    fn default() -> Self {
        Board {
            lines: SIGN_LINES,
            hanging: false,
            bold: false,
            old: false,
        }
    }
}

impl Board {
    const PARTS: [&str; 3] = ["hanging_", "bold_", "old_"];
    const LINES: &str = "_lines_";

    /// The last part of its row's key: `front`, `hanging_bold_back`,
    /// `2_lines_front`.
    pub fn key(self, side: &str) -> String {
        let own = [self.hanging, self.bold, self.old];
        let parts = Self::PARTS.iter().zip(own).filter(|(_, own)| *own);
        let key = parts.map(|(part, _)| *part).collect::<String>() + side;
        if self.lines == SIGN_LINES {
            key
        } else {
            format!("{}{}{key}", self.lines, Self::LINES)
        }
    }

    pub fn of_key(mut part: &str) -> Self {
        let fewer = part
            .split_once(Self::LINES)
            .and_then(|(lines, rest)| Some((lines.parse().ok()?, rest)));
        let lines = fewer.map_or(SIGN_LINES, |(lines, rest)| {
            part = rest;
            lines
        });
        let [hanging, bold, old] = Self::PARTS.map(|own| {
            let rest = part.strip_prefix(own);
            part = rest.unwrap_or(part);
            rest.is_some()
        });
        Board {
            lines,
            hanging,
            bold,
            old,
        }
    }

    fn width(self) -> u32 {
        if self.hanging {
            HANGING_SIGN_WIDTH
        } else {
            SIGN_WIDTH
        }
    }

    fn units(self) -> usize {
        if self.old { OLD_SIGN_UNITS } else { usize::MAX }
    }

    /// Whether a line shows whole; one as long as its source does.
    fn holds(self, line: &str, source: &str) -> bool {
        let pen = Pen::new(self.bold);
        pen.width(line) <= self.width().max(pen.width(source))
            && units(line) <= self.units().max(units(source))
    }

    /// `text` in lines that show whole, broken at spaces and between Han and
    /// kana. `tight` breaks inside Korean words too. A word longer than a line
    /// is cut in any case, and the colour of a broken line goes on in the next.
    fn wrap(self, text: &str, tight: bool) -> Vec<String> {
        let breaks = |c: char| unspaced(c) || (tight && hangul(c));
        let mut lines = Vec::new();
        let mut line = String::new();
        let mut codes = String::new();
        // Whether the line has more than the codes it goes on with.
        let mut started = false;
        for word in text.split(' ').filter(|word| !word.is_empty()) {
            let mut rest = word;
            loop {
                let pen = Pen::new(self.bold).after(&line);
                let gap = if started { " " } else { "" };
                let mut used = Pen::new(self.bold).width(&line) + pen.width(gap);
                let letters = self.units().saturating_sub(units(&line) + gap.len());
                let cut = !started && (pen.width(rest) > self.width() || units(rest) > letters);
                // How much of it goes on this line: all, or up to a break.
                let mut taken = 0;
                let mut fits = true;
                for (at, c, width) in pen.glyphs(rest) {
                    let end = at + c.len_utf8();
                    used += width;
                    if used > self.width() || units(&rest[..end]) > letters {
                        fits = false;
                        break;
                    }
                    if cut || breaks(c) {
                        taken = end;
                    }
                }
                if fits {
                    taken = rest.len();
                }
                if taken > 0 || (fits && !started) {
                    line.push_str(gap);
                    line.push_str(&rest[..taken]);
                    started = true;
                    rest = &rest[taken..];
                    if rest.is_empty() {
                        break;
                    }
                } else if !started {
                    // Not even one character fits; it can't get better.
                    line.push_str(rest);
                    started = true;
                    break;
                }
                active_codes(&line, &mut codes);
                lines.push(std::mem::replace(&mut line, codes.clone()));
                started = false;
            }
        }
        if started {
            lines.push(line);
        }
        lines
    }

    pub fn too_long(self) -> Refusal {
        let lines = self.lines;
        if self.hanging {
            Refusal::HangingSignTooLong { lines }
        } else {
            Refusal::SignTooLong { lines }
        }
    }

    pub fn check_line(self, source: &str, text: &str) -> Option<Refusal> {
        (!self.holds(text, source)).then(|| self.too_long())
    }
}

/// The lines `text` takes on a sign whose text was `sources`. Line by line
/// when it can stay so, broken anew when it can't.
pub(super) fn fit_sign(board: Board, sources: &[&str], text: &str) -> Option<Vec<String>> {
    let slots = usize::from(board.lines);
    let mut lines: Vec<&str> = text.split('\n').map(str::trim).collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let blank = lines.iter().take_while(|line| line.is_empty()).count();
    lines.drain(..blank);
    let own = |lines: &[&str]| lines.iter().map(|line| (*line).to_owned()).collect();
    if lines.len() == sources.len()
        && lines
            .iter()
            .zip(sources)
            .all(|(line, source)| board.holds(line, source))
    {
        return Some(own(&lines));
    }
    if lines.len() <= slots && lines.iter().all(|line| board.holds(line, "")) {
        return Some(own(&lines));
    }
    // Rules drawn above and below the text keep their lines.
    let above = lines.iter().take_while(|line| !worded(line)).count();
    let below = lines[above..]
        .iter()
        .rev()
        .take_while(|line| !worded(line))
        .count();
    let body = &lines[above..lines.len() - below];
    if body.iter().any(|line| !line.is_empty() && !worded(line)) {
        return None;
    }
    let mut joined = String::new();
    for line in body.iter().filter(|line| !line.is_empty()) {
        let runs_on = joined.ends_with(unspaced) && line.starts_with(unspaced);
        if !joined.is_empty() && !runs_on {
            joined.push(' ');
        }
        joined.push_str(line);
    }
    let room = slots.checked_sub(above + below)?;
    let wrapped = [false, true]
        .into_iter()
        .map(|tight| board.wrap(&joined, tight))
        .find(|lines| lines.len() <= room && lines.iter().all(|line| board.holds(line, "")))?;
    let mut output: Vec<String> = own(&lines[..above]);
    output.extend(wrapped);
    output.extend(own(&lines[lines.len() - below..]));
    Some(output)
}

/// The lines of a text [`fit_sign`] finds no room for: as they are when there
/// is a place for each, or else broken, with all that is left in the last.
/// The game cuts what is too long.
pub(super) fn spill_sign(board: Board, text: &str) -> Vec<String> {
    let slots = usize::from(board.lines);
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim().to_owned())
        .collect();
    if lines.len() == 1 || lines.len() > slots {
        lines = board.wrap(&lines.join(" "), false);
    }
    if lines.len() > slots {
        let rest = lines.split_off(slots - 1);
        lines.push(rest.join(" "));
    }
    lines
}

// --- refusals --------------------------------------------------------------------

/// Why a translation can't go where its source was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    SignTooLong {
        lines: u8,
    },
    HangingSignTooLong {
        lines: u8,
    },
    PageTooLong,
    /// The game takes no more than `limit` characters.
    TooLong {
        length: usize,
        limit: usize,
    },
    LineBreak,
    /// A lore of so many lines came back with others.
    Lines(usize),
    /// The marks between pieces came back in an order the map can't have.
    Order,
    /// One of the marks is gone, or there twice, or new.
    Marks,
    /// Words beside a value where no piece could hold them.
    NoPlace,
    /// A piece that does something when it is clicked came back empty.
    Event,
    Selector,
    /// The name of a function or a file changed.
    Id,
    /// A picture the map's own font has for a letter is gone, or new.
    Picture(char),
    ReadsAsCode,
    SameName,
    /// The encoding it has to go into can't hold it.
    Unwritable,
}

impl Refusal {
    /// Whether only the length of the text is wrong: it has a place, and a
    /// player would miss some of it.
    pub fn is_length(self) -> bool {
        matches!(
            self,
            Refusal::SignTooLong { .. }
                | Refusal::HangingSignTooLong { .. }
                | Refusal::PageTooLong
                | Refusal::TooLong { .. }
        )
    }
}

/// One line, for the model that is asked again as much as for the person.
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::SignTooLong { lines } => write!(
                f,
                "text is too long for a sign ({lines} line(s) of about 15 Latin, 11 Korean or 10 full-width characters); shorten it",
            ),
            Refusal::HangingSignTooLong { lines } => write!(
                f,
                "text is too long for a hanging sign ({lines} line(s) of about 10 Latin, 7 Korean or 6 full-width characters); shorten it",
            ),
            Refusal::PageTooLong => {
                f.write_str("text is too long for a book page (14 lines); shorten it")
            }
            Refusal::TooLong { length, limit } => write!(
                f,
                "text is too long here ({length}, at most {limit}); shorten it"
            ),
            Refusal::LineBreak => {
                f.write_str("text breaks the line; it must stay on one line")
            }
            Refusal::Lines(count) => {
                write!(f, "text must keep its {count} lines, blank ones included")
            }
            Refusal::Order => f.write_str(
                "the styled pieces changed order; here every tag and value must stay in the order of the source",
            ),
            Refusal::Marks => f.write_str(
                "every tag and value of the source must be there exactly once, on the line it was on, and the first of them first",
            ),
            Refusal::NoPlace => f.write_str(
                "there are words beside a value where the source has none; move them to where the source has words",
            ),
            Refusal::Event => {
                f.write_str("a piece that can be clicked is empty; keep words in it")
            }
            Refusal::Selector => {
                f.write_str("target selectors (@p, @a) changed; keep them exactly as in the source")
            }
            Refusal::Id => f.write_str(
                "the name of a function or a file changed (like quest:talk/intro); keep it exactly as in the source",
            ),
            Refusal::Picture(letter) => write!(
                f,
                "a picture letter of the map's font (U+{:04X}) is missing or new; keep each of them exactly as in the source",
                u32::from(*letter)
            ),
            Refusal::ReadsAsCode => {
                f.write_str("text reads as code here; it must stay plain text")
            }
            Refusal::SameName => f.write_str(
                "another name in this map has the same translation, and a command tells them apart; use a different one",
            ),
            Refusal::Unwritable => {
                f.write_str("text can't be written in every place its source stands in")
            }
        }
    }
}

/// The first letter of `source` or `text` that a map's font has a picture for
/// and that the other doesn't have as often. Those from U+F800 on only move
/// what comes next, which no translation needs.
pub(super) fn picture(source: &str, text: &str) -> Option<char> {
    let drawn = |text: &str| {
        let letters = text
            .chars()
            .filter(|c| ('\u{e000}'..'\u{f800}').contains(c));
        let mut letters: Vec<char> = letters.collect();
        letters.sort_unstable();
        letters
    };
    let (own, new) = (drawn(source), drawn(text));
    let same = own.iter().zip(&new).take_while(|(own, new)| own == new);
    let at = same.count();
    let (own, new) = (own.get(at), new.get(at));
    own.into_iter().chain(new).min().copied()
}

/// The `@…` tokens chat would resolve, sorted.
fn selectors(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for (at, _) in text.match_indices('@') {
        if !bytes
            .get(at + 1)
            .is_some_and(|b| matches!(b, b'a' | b'e' | b'n' | b'p' | b'r' | b's'))
        {
            continue;
        }
        let end = match bytes.get(at + 2) {
            Some(b'[') => crate::structured::datapack::command::after_fragment(bytes, at + 2, 0)
                .unwrap_or(at + 2),
            _ => at + 2,
        };
        found.push(&text[at..end]);
    }
    found.sort_unstable();
    found
}

/// Whether the lines with words are the same ones.
pub(super) fn same_lines(source: &str, text: &str) -> bool {
    let blank = |line: &str| line.trim().is_empty();
    source
        .split('\n')
        .map(blank)
        .eq(text.split('\n').map(blank))
}

/// What a text can break where its source was.
pub(super) fn check(class: Class, source: &str, text: &str) -> Option<Refusal> {
    let length = units(text);
    match class {
        Class::Page if page_lines(text) > PAGE_LINES.max(page_lines(source)) => {
            Some(Refusal::PageTooLong)
        }
        Class::Quill
            if length > QUILL_UNITS || page_lines(text) > PAGE_LINES.max(page_lines(source)) =>
        {
            Some(Refusal::PageTooLong)
        }
        Class::Title if length > TITLE_UNITS => Some(Refusal::TooLong {
            length,
            limit: TITLE_UNITS,
        }),
        Class::Affix if length > AFFIX_UNITS => Some(Refusal::TooLong {
            length,
            limit: AFFIX_UNITS,
        }),
        Class::Holder if length > HOLDER_UNITS => Some(Refusal::TooLong {
            length,
            limit: HOLDER_UNITS,
        }),
        Class::Title
        | Class::Affix
        | Class::Name(_)
        | Class::Holder
        | Class::Chat
        | Class::Lore
        | Class::Kept
        | Class::Line
            if text.contains('\n') && !source.contains('\n') =>
        {
            Some(Refusal::LineBreak)
        }
        // Without it the command isn't one, and neither is its function.
        Class::Holder | Class::Chat if text.trim().is_empty() => Some(Refusal::Unwritable),
        // A selector, a name no list shows, everyone.
        Class::Holder if text.trim_start().starts_with(['@', '#']) || text.trim() == "*" => {
            Some(Refusal::ReadsAsCode)
        }
        Class::Holder => None,
        // A macro puts it into a string as it is, where that is an escape.
        Class::Kept if text.contains('\\') && !source.contains('\\') => Some(Refusal::ReadsAsCode),
        Class::Typed => {
            let new = |signal: &char| text.contains(*signal) && !source.contains(*signal);
            typed::SIGNALS
                .iter()
                .any(new)
                .then_some(Refusal::ReadsAsCode)
        }
        Class::Lore if source.contains('\n') && !same_lines(source, text) => {
            Some(Refusal::Lines(source.split('\n').count()))
        }
        Class::Chat if text.ends_with('\\') => Some(Refusal::Unwritable),
        Class::Chat if selectors(source) != selectors(text) => Some(Refusal::Selector),
        _ if super::visit::reads_as_json(text) && !super::visit::reads_as_json(source) => {
            Some(Refusal::ReadsAsCode)
        }
        _ => None,
    }
}
