//! A line the map types out: a list with a letter in each of its components,
//! or commands that each show more of it than the one before. To whoever
//! reads it, it is one text, and a translation comes out in as many steps.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use indexmap::IndexMap;

use super::place::{Step, order};
use super::plan::{FoundIn, Reason, SiteRef};
use super::scan::Kind;
use super::scenes::{Group, Together};
use super::sentence::{Part, dealt, letters as drawn};
use super::slots::{Goes, Slot, Slots};
use super::text::{Answer, Class, Unit, hangul, unspaced};
use super::visit::{Role, Site, SiteId};
use crate::font::halves;

fn letters(text: &str) -> usize {
    drawn(text).len()
}

/// How many letters and digits there are: none, one, or more.
pub(super) fn letters_of(text: &str) -> usize {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.take(2).count()
}

/// Whether a single character can be a word, as Han and Hangul are.
pub(super) fn is_word(c: char) -> bool {
    unspaced(c) || hangul(c)
}

// --- a letter in each element of a list -----------------------------------------------

/// An element of a list that may be a line in letters.
#[derive(Clone, Debug)]
pub(super) struct Element {
    /// `None` for anything but a component with one text.
    pub text: Option<String>,
    /// Not a component the game can read, so nothing else can go there.
    pub broken: bool,
}

/// What a component has besides its text.
#[derive(Clone, Debug, Default)]
pub(super) struct Look {
    pub rest: String,
    pub font: Option<String>,
}

/// What a list of components is when it isn't one of words.
pub(super) enum Spelled {
    /// A line, and which of its elements the map acts on instead of showing.
    Line(Vec<bool>),
    /// Every letter there is, to look one up in.
    Letters,
}

/// A shorter list is no line.
pub(super) const LEAST: usize = 3;

/// Characters of a map's own font that draw nothing and move what comes next.
fn spacer(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}')
}

fn bare(text: &str) -> Cow<'_, str> {
    if text.contains(spacer) {
        Cow::Owned(text.replace(spacer, ""))
    } else {
        Cow::Borrowed(text)
    }
}

/// What a map takes for a signal in a text, when it types that by functions
/// of its own.
pub(super) const SIGNALS: [char; 4] = ['^', '\\', '/', '%'];

/// Which elements are signals, or something the map fills in. Maps that bring
/// back an old game keep the way it wrote them: `^1` is a pause, `\E2` a
/// face, `\[C]` a name, and `/` waits for a click.
fn signals(elements: &[Element]) -> Vec<bool> {
    let texts: Vec<Option<Cow<'_, str>>> = elements
        .iter()
        .map(|element| element.text.as_deref().map(bare))
        .collect();
    let is = |at: Option<usize>, of: &dyn Fn(char) -> bool| {
        let text = at.and_then(|at| texts.get(at)?.as_deref());
        let mut chars = text.unwrap_or_default().chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if of(c))
    };
    let mut signals = vec![false; elements.len()];
    let mut at = 0;
    while at < elements.len() {
        let (one, two) = (Some(at + 1), Some(at + 2));
        let before = at.checked_sub(1);
        let after_signal = before.is_some_and(|before| signals[before]);
        let before = before.filter(|_| !after_signal);
        let count = match texts[at].as_deref() {
            None => 1,
            // Only what moves the next letter, or a picture.
            Some("") if elements[at].text.as_deref() != Some("") => 1,
            Some("\\") if is(one, &|c| c.is_ascii_uppercase()) => {
                if is(two, &|c| c.is_ascii_digit() || c == '+' || c == '-') {
                    3
                } else {
                    2 - usize::from(is(two, &char::is_alphabetic))
                }
            }
            Some("^") => 1 + usize::from(is(one, &|c| c.is_ascii_digit())),
            // `and/or`, `100%`.
            Some("/") if is(before, &char::is_alphanumeric) && is(one, &char::is_alphanumeric) => 0,
            Some("%") if is(before, &|c| c.is_ascii_digit()) => 0,
            Some("/" | "%") => 1,
            Some("$") if after_signal => 1,
            Some(text) if text.starts_with('\\') => 1,
            Some(_) => usize::from(elements[at].broken),
        };
        for signal in signals.iter_mut().skip(at).take(count) {
            *signal = true;
        }
        at += count.max(1);
    }
    signals
}

/// Whether a list is a line with a letter in each element, in its own
/// language or as a translation was dealt out over it.
pub(super) fn spelled(elements: &[Element]) -> Option<Spelled> {
    let signals = signals(elements);
    let (mut single, mut words, mut empty, mut other) = (0, 0, 0, 0);
    let (mut widest, mut spaced, mut wide) = (0, signals.contains(&true), false);
    let mut line = String::new();
    for (element, _) in elements
        .iter()
        .zip(&signals)
        .filter(|(_, signal)| !**signal)
    {
        let text = bare(element.text.as_deref().unwrap_or_default());
        match letters_of(&text) {
            0 if text.is_empty() => empty += 1,
            0 => other += 1,
            1 => single += 1,
            _ => words += 1,
        }
        spaced |= !text.is_empty() && letters_of(&text) == 0;
        if !text.trim().is_empty() {
            widest = widest.max(letters(&text));
        }
        spaced |= text.contains(char::is_whitespace);
        wide |= text.contains(is_word);
        line.push_str(&text);
    }
    let signs = signals.iter().filter(|signal| **signal).count();
    // A list of a few Han characters can be one of words.
    let own = match wide && empty + other + signs == 0 {
        true => single >= 8,
        false if words == 0 => single >= 2 && single + other + signs >= 4 - signs.min(1),
        false => single >= 4,
    };
    let own = own && single >= 4 * words;
    let shorter = widest <= 1
        && single > 0
        && empty > 0
        && single + empty >= 4
        && (wide || (single >= 2 && 3 * single >= empty));
    let longer = widest <= 2 && spaced && words > 0 && single + words >= 4;
    if !(own || shorter || longer) || is_bar(&line) {
        return None;
    }
    let mut seen = HashSet::new();
    let each_once = line
        .trim()
        .chars()
        .all(|c| !c.is_whitespace() && seen.insert(c));
    Some(if each_once && seen.len() >= 10 {
        Spelled::Letters
    } else {
        Spelled::Line(signals)
    })
}

/// Whether a line is what a font draws a bar with, like `F2000000`.
fn is_bar(line: &str) -> bool {
    let mut letters = line.chars().filter(|c| c.is_alphabetic());
    let first = letters.next();
    letters.all(|c| Some(c) == first) && line.contains(char::is_numeric)
}

/// The line as a player reads it.
pub(super) fn shown(elements: &[Element], signals: &[bool]) -> String {
    let texts = elements.iter().zip(signals).filter(|(_, signal)| !**signal);
    let texts = texts.filter_map(|(element, _)| element.text.as_deref());
    let line: String = texts.map(bare).collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fonts that each draw one letter, like the shaking ones maps have: no other
/// letter can be drawn that way.
const DRAWN: usize = 3;
/// So many colours with a letter each are one text in all of them.
const COLOURS: usize = 4;

/// The line in runs, of letters that look the same or of signals; `None` when
/// its letters are pictures.
pub(super) fn runs(
    elements: &[Element],
    signals: &[bool],
    looks: &[Look],
) -> Option<Vec<Vec<Part>>> {
    let text = |at: usize| elements[at].text.as_deref().unwrap_or_default();
    let blank = |at: usize| bare(text(at)).trim().is_empty();
    let mut fonts: HashMap<&str, HashSet<Cow<'_, str>>> = HashMap::new();
    for (at, look) in looks.iter().enumerate().filter(|(at, _)| !signals[*at]) {
        if let Some(font) = look.font.as_deref().filter(|_| !blank(at)) {
            let letter = bare(text(at)).to_lowercase();
            fonts.entry(font).or_default().insert(letter.into());
        }
    }
    if fonts.len() >= DRAWN && fonts.values().all(|letters| letters.len() == 1) {
        return None;
    }
    // Where a run of letters goes on whatever they look like.
    let cut = |mixed: bool| {
        let mut runs: Vec<Vec<Part>> = Vec::new();
        let mut look: Option<&str> = None;
        for at in 0..elements.len() {
            let part = match &elements[at].text {
                Some(text) if !signals[at] => Part::plain(text),
                Some(text) if !text.starts_with("\\[") => Part::signal(),
                _ => Part::Value,
            };
            let goes_on = match runs.last().and_then(|run| run.last()) {
                None => false,
                Some(last) if signals[at] => *last == part,
                Some(Part::Value) => false,
                Some(last) if last.is_signal() => false,
                Some(_) if mixed => true,
                // A space goes with the word that looks like it.
                Some(_) if blank(at) => {
                    let after = (at..elements.len()).find(|at| signals[*at] || !blank(*at));
                    let after = after.filter(|after| !signals[*after]);
                    look.is_none_or(|look| look == looks[at].rest)
                        || after.is_none_or(|after| looks[after].rest != looks[at].rest)
                }
                Some(_) => look.is_none_or(|look| look == looks[at].rest),
            };
            if !goes_on {
                runs.push(Vec::new());
                look = None;
            }
            if !signals[at] && !blank(at) {
                look = look.or(Some(&looks[at].rest));
            }
            runs.last_mut()?.push(part);
        }
        Some(runs)
    };
    let runs = cut(false)?;
    let words = |run: &&Vec<Part>| run[0].text().is_some() && !run[0].is_signal();
    let coloured = runs.iter().filter(words).count();
    let letters = (0..elements.len()).filter(|&at| !signals[at] && !blank(at));
    if coloured >= COLOURS && letters.count() < 2 * coloured {
        return cut(true);
    }
    Some(runs)
}

/// So many blanks in a row are no space between words: what is after them
/// stands in a place of its own.
const GAP: usize = 3;

/// The lines of a run, and in each the elements between wide gaps. What
/// breaks a line or indents the next is in none.
fn cells(run: &[Cow<'_, str>]) -> Vec<Vec<Range<usize>>> {
    let mut lines: Vec<Vec<Range<usize>>> = vec![Vec::new()];
    let mut at = 0;
    let mut apart = true;
    while at < run.len() {
        let blanks = run[at..].iter().take_while(|text| text.trim().is_empty());
        let between: String = blanks.clone().map(Cow::as_ref).collect();
        let blank = blanks.count();
        let breaks = between.matches('\n').count();
        let after_break = lines.len() > 1;
        lines.extend((0..breaks).map(|_| Vec::new()));
        let Some(line) = lines.last_mut() else { break };
        if breaks > 0 || letters(&between) >= GAP || (blank > 0 && after_break && line.is_empty()) {
            at += blank;
            apart = true;
            continue;
        }
        let end = at + blank.max(1);
        match line.last_mut().filter(|_| !apart) {
            Some(cell) => cell.end = end,
            None => line.push(at..end),
        }
        apart = false;
        at = end;
    }
    lines
}

/// What a run says, with a plain break where its lines end.
pub(super) fn said(run: &[Part]) -> String {
    let run: Vec<Cow<'_, str>> = run.iter().filter_map(Part::text).map(bare).collect();
    let line = |cells: &Vec<Range<usize>>| match (cells.first(), cells.last()) {
        (Some(first), Some(last)) => run[first.start..last.end].concat(),
        _ => String::new(),
    };
    cells(&run).iter().map(line).collect::<Vec<_>>().join("\n")
}

fn width(text: &str) -> u32 {
    text.chars().map(|c| halves(c, false)).sum()
}

/// `text` on `most` lines or fewer, none much longer than the others.
fn spread(text: &str, most: usize) -> Vec<String> {
    let mut words: Vec<&str> = Vec::new();
    for word in text.split_inclusive(' ') {
        let mut start = 0;
        for (at, c) in word.char_indices().filter(|(_, c)| unspaced(*c)) {
            words.push(&word[start..at + c.len_utf8()]);
            start = at + c.len_utf8();
        }
        words.extend((start < word.len()).then(|| &word[start..]));
    }
    let all = width(text);
    let mut room = all.div_ceil(u32::try_from(most).unwrap_or(1).max(1));
    loop {
        let mut lines = vec![String::new()];
        for word in &words {
            let line = lines.last().map_or("", String::as_str);
            if !line.is_empty() && width(line) + width(word.trim_end()) > room {
                lines.push(String::new());
            }
            if let Some(line) = lines.last_mut() {
                line.push_str(word);
            }
        }
        if lines.len() <= most || room >= all {
            return lines.iter().map(|line| line.trim().to_owned()).collect();
        }
        room += 4;
    }
}

/// `text` on as many lines as `own` are, blank ones for those it doesn't
/// need. `None` when there is no line for words.
fn lined(text: &str, own: &[String]) -> Option<Vec<String>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let worded = |line: &&str| !line.trim().is_empty();
    if lines.len() == own.len() {
        let last = lines.len() - 1;
        let line = |(at, line): (usize, &&str)| {
            let line = if at > 0 { line.trim_start() } else { line };
            let line = if at < last { line.trim_end() } else { line };
            line.to_owned()
        };
        return Some(lines.iter().enumerate().map(line).collect());
    }
    let mut new = vec![String::new(); own.len()];
    let lines: Vec<&str> = lines.into_iter().filter(worded).map(str::trim).collect();
    let places: Vec<usize> = (0..own.len())
        .filter(|at| worded(&own[*at].as_str()))
        .collect();
    if lines.is_empty() {
        return Some(new);
    }
    if places.is_empty() {
        return None;
    }
    let widest = own.iter().map(|line| width(line)).max().unwrap_or(0);
    let fits = lines.len() <= places.len() && lines.iter().all(|line| width(line) <= widest);
    let lines: Vec<String> = if fits {
        lines.into_iter().map(str::to_owned).collect()
    } else {
        let mut all = String::new();
        for line in lines {
            if !all.is_empty() && !(all.ends_with(unspaced) && line.starts_with(unspaced)) {
                all.push(' ');
            }
            all.push_str(line);
        }
        spread(&all, places.len())
    };
    for (line, place) in lines.into_iter().zip(places) {
        new[place] = line;
    }
    Some(new)
}

/// The parts of a text up to each comma, full stop or row of them.
fn clauses(text: &str) -> Vec<&str> {
    let stop = |c: char| ".,!?;:…—".contains(c) || wide_stop(c);
    let mut clauses = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        // Not the point of `3.5`.
        let ends = next.is_none_or(|next| !stop(next) && (next.is_whitespace() || wide_stop(c)));
        if stop(c) && ends {
            let end = at + c.len_utf8();
            clauses.push(&text[start..end]);
            start = end;
        }
    }
    clauses.extend((start < text.len()).then(|| &text[start..]));
    clauses
}

fn wide_stop(c: char) -> bool {
    "、。，！？：；".contains(c)
}

/// [`dealt`], clause by clause when the new text has as many of them: the
/// line pauses at the same comma then, however long the words before it are.
fn paced(old: &[&str], new: &str) -> Vec<String> {
    let whole = old.concat();
    let (was, now) = (clauses(&whole), clauses(new));
    if was.len() != now.len() {
        return dealt(old, new);
    }
    let mut paced = vec![String::new(); old.len()];
    // The piece a clause begins in, and where there.
    let (mut piece, mut at) = (0, 0);
    for (was, now) in was.into_iter().zip(now) {
        let mut left = was.len();
        let mut own: Vec<(usize, &str)> = Vec::new();
        while left > 0 {
            let rest = &old[piece][at..];
            let taken = rest.len().min(left);
            own.push((piece, &rest[..taken]));
            left -= taken;
            at += taken;
            if at == old[piece].len() {
                (piece, at) = (piece + 1, 0);
            }
        }
        let texts: Vec<&str> = own.iter().map(|(_, text)| *text).collect();
        for ((piece, _), text) in own.iter().zip(dealt(&texts, now)) {
            paced[*piece].push_str(&text);
        }
    }
    paced
}

/// What each element of a run becomes when the run says `text`; `None` when
/// it has no element for a word of it.
pub(super) fn deal(run: &[Part], text: &str) -> Option<Vec<String>> {
    let old: Vec<&str> = run.iter().filter_map(Part::text).collect();
    let mut new: Vec<Cow<'_, str>> = old.iter().map(|text| bare(text)).collect();
    let cells = cells(&new);
    let own: Vec<String> = said(run).split('\n').map(str::to_owned).collect();
    for (cells, line) in cells.iter().zip(lined(text, &own)?) {
        let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
            if line.trim().is_empty() {
                continue;
            }
            return None;
        };
        let mut into = |cell: Range<usize>, text: &str| {
            let pieces: Vec<&str> = new[cell.clone()].iter().map(Cow::as_ref).collect();
            let pieces = paced(&pieces, text);
            for (slot, piece) in new[cell].iter_mut().zip(pieces) {
                *slot = Cow::Owned(piece);
            }
        };
        let columns: Vec<&str> = line
            .split("  ")
            .filter(|column| !column.is_empty())
            .collect();
        if cells.len() > 1 && columns.len() == cells.len() {
            for (cell, column) in cells.iter().zip(columns) {
                into(cell.clone(), column.trim());
            }
        } else {
            into(first.start..last.end, &line);
        }
    }
    Some(moved(&old, new))
}

/// `new` with what the elements of `old` have around their letters to move
/// them: a letter's own when the line has it, the usual one otherwise.
fn moved(old: &[&str], new: Vec<Cow<'_, str>>) -> Vec<String> {
    if !old.iter().any(|text| text.contains(spacer)) {
        return new.into_iter().map(Cow::into_owned).collect();
    }
    let mut around: HashMap<&str, (&str, &str)> = HashMap::new();
    let mut usual: IndexMap<(&str, &str), usize> = IndexMap::new();
    for text in old {
        let core = text.trim_matches(spacer);
        if letters(core) != 1 {
            continue;
        }
        let start = text.len() - text.trim_start_matches(spacer).len();
        let own = (&text[..start], &text[start + core.len()..]);
        around.insert(core, own);
        if core.contains(char::is_alphanumeric) {
            *usual.entry(own).or_default() += 1;
        }
    }
    let usual = usual.into_iter().max_by_key(|(_, count)| *count);
    let usual = usual.map_or(("", ""), |(own, _)| own);
    let dress = |(old, new): (&&str, Cow<'_, str>)| {
        // A break is one as it is, and so is what didn't change.
        if new.contains('\n') || bare(old) == new {
            return (*old).to_owned();
        }
        let dressed = drawn(&new).into_iter().flat_map(|letter| {
            let (before, after) = around.get(letter).copied().unwrap_or(match letter {
                " " => ("", ""),
                _ => usual,
            });
            [before, letter, after]
        });
        dressed.collect()
    };
    old.iter().zip(new).map(dress).collect()
}

// --- commands that each add a letter ----------------------------------------------------

/// What a command does to something that may be a line, put together letter
/// by letter.
#[derive(Clone, Debug)]
pub(super) struct Added {
    /// Where the map keeps it.
    pub to: String,
    /// What it puts there; `None` when all that was there is gone.
    pub letter: Option<Letter>,
}

#[derive(Clone, Debug)]
pub(super) struct Letter {
    pub element: Element,
    pub look: Look,
    pub puts: Puts,
    /// The numbers of the texts it is when it is no part of a line.
    pub alone: Range<usize>,
    /// It is in a string that a macro completes with what was there.
    pub quoted: bool,
}

/// Where a letter goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Puts {
    /// It is there from the start.
    First,
    Behind,
    Before,
}

/// A line that commands put together, letter by letter.
pub(super) struct Spelling {
    pub unit: Unit,
    /// Why it stays as it is.
    pub stays: Option<Reason>,
    pub letters: Vec<SiteRef>,
    pub quoted: bool,
}

/// Something of the map's that a command puts words into.
pub(super) struct Kept {
    /// The target and the path, as commands have them.
    pub to: String,
    /// The last name of the path.
    pub name: String,
    pub slot: Option<Slot>,
}

impl Kept {
    /// Where a macro puts a letter that keeps the rest, as `"$(line)!"` does,
    /// and what stands for the rest.
    pub fn grown(&self, text: &str) -> Option<(Puts, String)> {
        let was = format!("$({})", self.name);
        let behind = text.strip_prefix(&was).map(|new| (Puts::Behind, new));
        let before = || text.strip_suffix(&was).map(|new| (Puts::Before, new));
        let (puts, new) = behind.or_else(before)?;
        (letters(new) == 1).then_some((puts, was))
    }
}

/// Whether the path `to` is `other` or goes on from there.
fn leads_through(to: &str, other: &str) -> bool {
    let rest = to.strip_prefix(other);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
}

/// Forget what commands put where no other adds a letter.
pub(super) fn settle(found: &mut [FoundIn]) {
    let adds = |site: &Site| {
        let added = site.adds.as_ref()?;
        let letter = added.letter.as_ref()?;
        (letter.puts != Puts::First).then(|| added.to.clone())
    };
    let sites = found.iter().flat_map(|part| &part.found.sites);
    let lines: HashSet<String> = sites.filter_map(adds).collect();
    for part in found {
        part.found.sites.retain(|site| match &site.adds {
            Some(Added { to, letter: None }) => lines.iter().any(|line| leads_through(line, to)),
            Some(Added { to, .. }) => lines.contains(to),
            None => true,
        });
    }
}

pub(super) fn spellings(found: &[FoundIn], groups: &[Group], slots: &Slots<'_>) -> Vec<Spelling> {
    let site = |(document, index): SiteRef| &found[document].found.sites[index];
    let letter = |at: &SiteRef| site(*at).adds.as_ref()?.letter.as_ref();
    let all: HashSet<SiteRef> = sites(found).filter(|at| site(*at).adds.is_some()).collect();
    let mut taken: HashSet<SiteRef> = HashSet::new();
    let mut spellings = Vec::new();
    if all.is_empty() {
        return spellings;
    }
    for order in orders(found, groups, &all) {
        let mut open: IndexMap<&str, Vec<SiteRef>> = IndexMap::new();
        let mut done = Vec::new();
        for at in order.into_iter().filter(|at| !taken.contains(at)) {
            let Some(Added { to, .. }) = &site(at).adds else {
                continue;
            };
            let Some(letter) = letter(&at) else {
                let over = open.iter_mut().filter(|(line, _)| leads_through(line, to));
                done.extend(over.map(|(_, run)| std::mem::take(run)));
                continue;
            };
            let run = open.entry(to).or_default();
            match letter.puts {
                Puts::Before => run.insert(0, at),
                _ => run.push(at),
            }
        }
        for run in done.into_iter().chain(open.into_values()) {
            let letters = || run.iter().filter_map(letter);
            let elements: Vec<Element> = letters().map(|one| one.element.clone()).collect();
            let Some(Spelled::Line(signals)) = spelled(&elements) else {
                continue;
            };
            let looks: Vec<Look> = letters().map(|one| one.look.clone()).collect();
            let line = shown(&elements, &signals);
            // A string is a text only where that is all the map does with it.
            let goes = run.iter().filter_map(|at| site(*at).slot.as_ref());
            let goes = goes.map(|slot| slots.goes(slot, &line));
            let unshown = goes.filter(|goes| *goes != Goes::Shown).last();
            let lines = runs(&elements, &signals, &looks);
            let stays = match (unshown, &lines) {
                (Some(goes), _) => Some(goes.into()),
                (None, None) => Some(Reason::Drawn),
                (None, Some(_)) => None,
            };
            taken.extend(&run);
            spellings.push(Spelling {
                unit: Unit {
                    class: Class::Typed,
                    lines: lines.unwrap_or_else(|| vec![vec![Part::plain(&line)]]),
                },
                stays,
                quoted: letters().any(|one| one.quoted),
                letters: run,
            });
        }
    }
    spellings
}

// --- commands that each show more -------------------------------------------------------

/// A line that commands type out.
pub(super) struct Typing {
    /// Where all of it stands.
    pub whole: SiteRef,
    /// Where a part of it does.
    pub steps: Vec<SiteRef>,
}

/// Most that can come at once.
const MAX_GROWTH: usize = 16;

/// What blinks where the next letter comes.
fn cursor(text: &str) -> &str {
    let last = text.char_indices().next_back();
    let at = last.filter(|(_, c)| "_|█▌▍▎▏▮■".contains(*c));
    at.map_or("", |(at, _)| &text[at..])
}

fn line(text: &str) -> &str {
    &text[..text.len() - cursor(text).len()]
}

/// Whether one of two texts is the other and a little more.
fn grows(one: &str, other: &str) -> bool {
    let (one, other) = (line(one), line(other));
    let (short, long) = if one.len() <= other.len() {
        (one, other)
    } else {
        (other, one)
    };
    let more = long.strip_prefix(short);
    more.is_some_and(|more| letters(more) <= MAX_GROWTH)
}

/// Lines that commands type out, among the texts that are `read`.
pub(super) fn typings(
    found: &[FoundIn],
    groups: &[Group],
    read: impl Fn(&Site) -> bool,
) -> Vec<Typing> {
    let site = |(document, index): SiteRef| &found[document].found.sites[index];
    let mut texts: HashMap<SiteRef, String> = HashMap::new();
    for (document, part) in found.iter().enumerate() {
        for (index, site) in part.found.sites.iter().enumerate() {
            let class = site.unit.class;
            if matches!(
                class,
                Class::Text | Class::Sign(_) | Class::Name(_) | Class::Kept
            ) && site.beside.is_none()
                && order(&site.trail).is_some()
                && !matches!(site.role, Role::Follows | Role::Scored)
                && read(site)
            {
                texts.insert((document, index), site.unit.shown());
            }
        }
    }
    let mut taken: HashSet<SiteRef> = HashSet::new();
    let mut typings = Vec::new();
    let orders = orders(found, groups, &texts.keys().copied().collect());
    // Two lines typed at once are told apart by who sees them, which one line
    // needn't say the same way at every step.
    for whom in [true, false] {
        for order in &orders {
            let mut open: IndexMap<(Class, &str, String), Vec<SiteRef>> = IndexMap::new();
            let mut done = Vec::new();
            for at in order.iter().filter(|at| !taken.contains(*at)) {
                let site = site(*at);
                let last = match site.unit.class {
                    Class::Text | Class::Kept => site.key.rsplit('.').next().unwrap_or_default(),
                    _ => "",
                };
                let whom = if whom { whom_of(site) } else { String::new() };
                let run = open.entry((site.unit.class, last, whom)).or_default();
                if run
                    .last()
                    .is_some_and(|last| !grows(&texts[last], &texts[at]))
                {
                    done.push(std::mem::take(run));
                }
                run.push(*at);
            }
            for run in done.into_iter().chain(open.into_values()) {
                if let Some(typing) = typing(&run, &texts, &site) {
                    taken.extend(typing.steps.iter().chain([&typing.whole]));
                    typings.push(typing);
                }
            }
        }
    }
    typings
}

/// Who sees a text a command shows, or what it is on.
fn whom_of(site: &Site) -> String {
    let own = site.trail.iter().rev();
    let thing = own
        .take_while(|step| !matches!(step, Step::Order(_)))
        .find_map(|step| match step {
            Step::Thing(thing) => Some((&thing.id, thing.at)),
            _ => None,
        });
    let to = order(&site.trail).and_then(|order| order.to.as_deref());
    format!("{to:?}{thing:?}")
}

fn sites(found: &[FoundIn]) -> impl Iterator<Item = SiteRef> {
    let documents = found.iter().enumerate();
    documents.flat_map(|(document, part)| (0..part.found.sites.len()).map(move |at| (document, at)))
}

/// The orders in which the commands of `all` may run: the ones the map tells,
/// functions that are numbered, and command blocks in a row.
fn orders(found: &[FoundIn], groups: &[Group], all: &HashSet<SiteRef>) -> Vec<Vec<SiteRef>> {
    let told = groups
        .iter()
        .filter(|group| matches!(group.together, Together::Commands | Together::Functions));
    let told = told.map(|group| {
        let order = group.texts.iter().map(|met| met.at);
        order.filter(|at| all.contains(at)).collect()
    });
    let mut orders: Vec<Vec<SiteRef>> = told.collect();
    let (mut functions, others): (Vec<SiteRef>, Vec<SiteRef>) = sites(found)
        .filter(|at| all.contains(at))
        .partition(|at| found[at.0].source.kind == Kind::Function);
    functions.sort_by_cached_key(|&(document, index)| {
        (counted(&found[document].source.id), document, index)
    });
    orders.push(functions);
    let site = |at: &SiteRef| &found[at.0].found.sites[at.1];
    let blocks: Vec<(SiteRef, [i32; 3])> = others
        .iter()
        .filter(|at| matches!(found[at.0].source.kind, Kind::Region { .. }))
        .filter_map(|at| Some((*at, site(at).at?)))
        .collect();
    for axis in 0..3 {
        for way in [1, -1] {
            let mut row = blocks.clone();
            row.sort_by_cached_key(|((document, index), at)| {
                let mut line = *at;
                line[axis] = 0;
                (&found[*document].area, line, way * at[axis], *index)
            });
            orders.push(row.into_iter().map(|(at, _)| at).collect());
        }
    }
    orders
}

/// `talk/line_2` before `talk/line_10`.
fn counted(id: &str) -> String {
    let mut out = String::with_capacity(id.len() + 8);
    let mut digits = 0;
    for (at, c) in id.char_indices() {
        if c.is_ascii_digit() && digits == 0 {
            digits = id[at..].bytes().take_while(u8::is_ascii_digit).count();
            out.extend((digits..8).map(|_| '0'));
        }
        digits = if c.is_ascii_digit() { digits } else { 0 };
        out.push(c);
    }
    out
}

/// Whether the texts of a run are one line that is typed, and not a few that
/// only begin alike: `Part I`, `Part II`.
fn typing<'f>(
    run: &[SiteRef],
    texts: &HashMap<SiteRef, String>,
    site: &dyn Fn(SiteRef) -> &'f Site,
) -> Option<Typing> {
    let text = |at: &SiteRef| line(&texts[at]);
    let longest = run.iter().map(|at| text(at).len()).max()?;
    let mut wholes = run.iter().filter(|at| text(at).len() == longest);
    let bare = wholes.clone().find(|at| cursor(&texts[*at]).is_empty());
    let whole = *bare.or(wholes.next())?;
    let all = text(&whole);
    // What was typed and taken back again is no part of it.
    let parts = run.iter().map(text).filter(|part| all.starts_with(part));
    let ends: BTreeSet<usize> = parts.map(str::len).collect();
    let first = *ends.first()?;
    let grown: Vec<&str> = ends
        .iter()
        .zip(ends.iter().skip(1))
        .map(|(from, to)| &all[*from..*to])
        .collect();
    let from_one = letters(&all[..first]) == 1;
    let start = if from_one { &all[..first] } else { "" };
    let own = grown
        .iter()
        .flat_map(|more| more.chars())
        .chain(start.chars());
    let own: HashSet<char> = own
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    let numeral = all.chars().all(|c| "IVXLCDM".contains(c));
    let few = grown.iter().filter(|more| letters(more) <= 3).count();
    let by_letter = 3 * few >= 2 * grown.len()
        && (ends.len() >= 4
            || (from_one && !grown.is_empty() && ends.len().max(run.len() - 1) >= 3));
    let by_word = ends.len() >= 5
        && grown
            .iter()
            .all(|more| more.split_whitespace().count() <= 1);
    if own.len() < 2 || numeral || !(by_letter || by_word) {
        return None;
    }
    let unit = &site(whole).unit;
    let steps: Vec<SiteRef> = run
        .iter()
        .copied()
        .filter(|at| site(*at).unit != *unit && reached(&site(*at).unit, unit).is_some())
        .collect();
    (!steps.is_empty()).then_some(Typing { whole, steps })
}

/// How far a step has come: the piece of the whole that is being typed, how
/// much of it is there, and what blinks behind it.
struct Reached<'u> {
    line: usize,
    part: usize,
    length: usize,
    cursor: &'u str,
}

fn reached<'u>(step: &'u Unit, whole: &Unit) -> Option<Reached<'u>> {
    if step.lines.len() != whole.lines.len() {
        return None;
    }
    let mut reached: Option<Reached<'u>> = None;
    for (at, (own, all)) in step.lines.iter().zip(&whole.lines).enumerate() {
        for (part, piece) in own.iter().enumerate() {
            let text = piece.text();
            let empty = text.is_some_and(|text| line(text).trim().is_empty());
            if reached.is_some() || all.get(part).is_none() {
                // Only what blinks can come after what is being typed.
                if !empty {
                    return None;
                }
                continue;
            }
            if *piece == all[part] {
                continue;
            }
            let (text, all) = (text?, all[part].text()?);
            let (length, cursor) = if all.starts_with(text) {
                (text.len(), "")
            } else if all.starts_with(line(text)) {
                (line(text).len(), cursor(text))
            } else {
                return None;
            };
            reached = Some(Reached {
                line: at,
                part,
                length,
                cursor,
            });
        }
        if reached.is_none() && own.len() < all.len() {
            let part = own.len().checked_sub(1)?;
            reached = Some(Reached {
                line: at,
                part,
                length: all[part].text().map_or(0, str::len),
                cursor: "",
            });
        }
    }
    reached
}

/// What each step shows when the whole `unit` becomes `answer`: as much of it
/// as the step had of the source, and never less than the one before.
pub(super) fn steps(
    unit: &Unit,
    answer: Option<&Answer>,
    steps: &[(SiteId, Unit)],
) -> Vec<(SiteId, Option<Answer>)> {
    let reached: Vec<Option<Reached<'_>>> =
        steps.iter().map(|(_, step)| reached(step, unit)).collect();
    // How far each piece is typed, step by step, and how far that is in the
    // new text.
    let mut ends: HashMap<(usize, usize), BTreeSet<usize>> = HashMap::new();
    for one in reached.iter().flatten() {
        ends.entry((one.line, one.part))
            .or_default()
            .insert(one.length);
    }
    let new = |line: usize, part: usize| answer?.get(line)?.texts.get(part)?.as_deref();
    let cuts: HashMap<(usize, usize), HashMap<usize, usize>> = ends
        .into_iter()
        .filter_map(|((line, part), ends)| {
            let old = unit.lines[line][part].text()?;
            let cuts = cuts(old, new(line, part)?, ends);
            Some(((line, part), cuts))
        })
        .collect();
    let step = |(reached, (id, step)): (Option<Reached<'_>>, &(SiteId, Unit))| {
        let mut own = step.kept();
        for (at, line) in own.iter_mut().enumerate() {
            for (part, text) in line.texts.iter_mut().enumerate() {
                let typed = reached
                    .as_ref()
                    .filter(|one| (at, part) >= (one.line, one.part));
                *text = match typed {
                    None => new(at, part).map(str::to_owned),
                    Some(one) if (at, part) == (one.line, one.part) => new(at, part).map(|new| {
                        let end = cuts[&(at, part)][&one.length];
                        format!("{}{}", &new[..end], one.cursor)
                    }),
                    Some(_) => None,
                };
            }
        }
        let kept = own.iter().all(super::text::NewLine::is_kept);
        (*id, (!kept).then_some(own))
    };
    reached.into_iter().zip(steps).map(step).collect()
}

/// Where the new text is cut for each end of a step in the old one.
fn cuts(old: &str, new: &str, ends: BTreeSet<usize>) -> HashMap<usize, usize> {
    // Who speaks is there from the first step on.
    let (old_tag, new_tag) = (tag(old), tag(new));
    let tagged = old_tag > 0 && new_tag > 0 && ends.first().is_some_and(|first| *first >= old_tag);
    let (from, to) = if tagged { (old_tag, new_tag) } else { (0, 0) };
    let mut pieces = Vec::with_capacity(ends.len() + 1);
    let mut at = from;
    for &end in ends.iter().chain([&old.len()]) {
        pieces.push(&old[at..end]);
        at = end;
    }
    let edge = |text: &str, at: usize| {
        let beside = |c: Option<char>| c.is_none_or(char::is_whitespace);
        beside(text[..at].chars().next_back()) || beside(text[at..].chars().next())
    };
    let by_word = ends.len() > 1 && ends.iter().all(|end| edge(old, *end));
    let mut end = to;
    let dealt = paced(&pieces, &new[to..]);
    ends.into_iter()
        .zip(dealt)
        .map(|(was, piece)| {
            end += piece.len();
            let more = |at: usize| {
                new[at..]
                    .find(char::is_whitespace)
                    .unwrap_or(new.len() - at)
            };
            let inside = !edge(new, end) && !new[..end].ends_with(unspaced);
            (
                was,
                if by_word && inside {
                    end + more(end)
                } else {
                    end
                },
            )
        })
        .collect()
}

/// Where the text after `[Guide] ` or `Guide: ` begins.
fn tag(text: &str) -> usize {
    const MOST: usize = 40;
    let close = match text.trim_start().chars().next() {
        Some('[') => text.find(']').map(|at| at + 1),
        Some('<') => text.find('>').map(|at| at + 1),
        _ => text.find(": ").map(|at| at + 1),
    };
    let close = close.filter(|close| *close <= MOST && !text[..*close].contains('\n'));
    close.map_or(0, |close| text.len() - text[close..].trim_start().len())
}
