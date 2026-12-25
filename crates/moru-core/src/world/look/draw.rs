//! From what a visitor kept of a place to its look. The numbers are the
//! game's own, read off its screens and renderers.

use std::collections::HashMap;
use std::ops::Range;

use super::fonts::Fonts;
use super::layout::{Letters, Paint};
use super::runs::{Run, Said, Value, ValueKind};
use super::sketch::{Dye, Frame, Panel, Sketch, Stands, Words};
use super::{Align, Document, Line, Look, Named, is_loose};
use crate::world::blocks;
use crate::world::nbt::Tag;
use crate::world::place::option;
use crate::world::plan::{Plan, RowId};
use crate::world::text::Answers;
use crate::world::visit::{Found, Lane};

/// Java 1.14, the first with signs of other wood than oak.
const WOODS: i32 = 1952;
const SIGN: (u32, u32) = (90, 10);
const HANGING_SIGN: (u32, u32) = (60, 9);
const SIGN_LINES: usize = 4;
/// A page, and how many lines of it there is room for.
const PAGE: (u32, u32) = (114, 9);
const PAGE_LINES: usize = 128 / 9;
const CHAT: (u32, u32) = (320, 9);
/// A line of chat that goes on begins with a space.
const INDENT: f32 = 4.0;
const DISPLAY_LINE: u32 = 10;
const TOOLTIP_LINE: u32 = 10;

const BLACK: u32 = 0;
const WHITE: u32 = 0xff_ffff;
const GRAY: u32 = 0xaa_aaaa;
/// What a container is called in its window.
const WINDOW: u32 = 0x40_4040;
const LORE: u32 = 0xaa_00aa;
/// Around black letters that glow.
const PALE: u32 = 0xf0_ebcc;

/// What each dye makes of a sign's text.
const DYES: [(&str, u32); 16] = [
    ("white", 0xff_ffff),
    ("orange", 0xff_681f),
    ("magenta", 0xff_00ff),
    ("light_blue", 0x9a_c0cd),
    ("yellow", 0xff_ff00),
    ("lime", 0xbf_ff00),
    ("pink", 0xff_69b4),
    ("gray", 0x80_8080),
    ("light_gray", 0xd3_d3d3),
    ("cyan", 0x00_ffff),
    ("purple", 0xa0_20f0),
    ("blue", 0x00_00ff),
    ("brown", 0x8b_4513),
    ("green", 0x00_ff00),
    ("red", 0xff_0000),
    ("black", BLACK),
];

/// One place of a document that is to be seen.
pub(super) struct Drawing<'d> {
    pub plan: &'d Plan,
    pub fonts: &'d Fonts,
    /// As the map has it.
    pub document: &'d Document,
    /// Of the game the map is played in.
    pub version: i32,
    /// It is a chunk.
    pub region: bool,
    pub in_macro: bool,
    /// Which of the document's texts was asked for.
    pub number: usize,
    /// Those with words in the look, in the order they were met.
    pub rows: Vec<RowId>,
}

/// A place in the document that is drawn, which may be a copy's, and the same
/// one in the map's.
#[derive(Clone, Copy)]
struct Scene<'s> {
    sketch: &'s Sketch,
    own: &'s Sketch,
    /// What the copy has instead of the map's own.
    answers: Option<&'s Answers>,
}

impl<'s> Scene<'s> {
    /// The words that stand so, and the map's own there.
    fn words(self, stands: Stands) -> Option<(&'s Words, &'s Words)> {
        let mut words = self.sketch.words.iter().zip(&self.own.words);
        words.find(|(words, _)| words.stands == stands)
    }
}

impl<'d> Drawing<'d> {
    /// Place number `place` of the document in `found`, whose bytes are
    /// `bytes`.
    pub fn look(
        &mut self,
        found: &Found,
        bytes: &[u8],
        place: usize,
        answers: Option<&Answers>,
    ) -> Look {
        let document = self.document;
        let own = document
            .found
            .sketches
            .as_ref()
            .expect("it is read for looks");
        let own_sketch = &own.all[place];
        let all = found.sketches.as_ref().map_or(&own.all, |new| &new.all);
        let same = |new: &&Sketch| new.words.len() == own_sketch.words.len();
        let scene = Scene {
            sketch: all.get(place).filter(same).unwrap_or(own_sketch),
            own: own_sketch,
            answers,
        };
        let holds = |words: &&Words| words.sites.contains(&Some(self.number));
        let at = scene.own.words.iter().position(|words| holds(&words));
        let at = at.expect("the place was found by it");
        let (words, own_words) = (&scene.sketch.words[at], &scene.own.words[at]);
        if own_words.sites[0] != Some(self.number)
            && let Some(look) = self.beside(words, own_words, answers)
        {
            return look;
        }
        match (&scene.sketch.frame, words.stands) {
            (Frame::Sign { id, back, dye }, _) => {
                let thing = scene.sketch.inside.map(|inside| &all[inside]);
                let block = self.block(thing, bytes).unwrap_or_else(|| id.clone());
                self.sign(scene, &block, *back, dye)
            }
            (
                Frame::Book {
                    signed,
                    generation,
                    pages,
                },
                stands @ (Stands::Page(_) | Stands::Title | Stands::Author),
            ) => self.book(scene, stands, (*signed, *generation, *pages)),
            (Frame::Item { id }, Stands::Name | Stands::ItemName | Stands::Line(_)) => {
                self.item(scene, id)
            }
            (Frame::Thing { id, .. }, stands @ (Stands::Name | Stands::Window)) => {
                let (of, color) = match stands {
                    Stands::Window => (Named::Container, WINDOW),
                    _ => (Named::Entity, WHITE),
                };
                let letters = self.letters(words, own_words, &Paint::plain(color), answers);
                Look::Name {
                    of,
                    id: some(id),
                    line: self.line(&letters),
                }
            }
            (Frame::Thing { panel, .. }, Stands::Text) if self.is_display() => {
                let letters = self.letters(words, own_words, &Paint::plain(WHITE), answers);
                self.display(&letters, panel)
            }
            (Frame::Message { key, runner }, _) => {
                self.message((words, own_words), key, runner.as_deref(), answers)
            }
            _ => {
                let letters = self.letters(words, own_words, &Paint::plain(WHITE), answers);
                Look::Text {
                    lines: self.lines(&letters, f32::INFINITY),
                }
            }
        }
    }

    /// A text that shows when the pointer is on other words.
    fn beside(&mut self, words: &Words, own: &Words, answers: Option<&Answers>) -> Option<Look> {
        let flow = own
            .sites
            .iter()
            .position(|site| *site == Some(self.number))?;
        let pieces = words.pieces.get(flow)?;
        let mut hovers = words.runs.hovers.iter();
        let runs = hovers.find(|runs| runs.iter().any(|run| pieces.contains(&run.at)))?;
        let origins = self.origins(words, own, answers);
        let mut letters = Letters::new(self.fonts);
        self.write(&mut letters, runs, &Paint::plain(WHITE), &origins);
        Some(Look::Tooltip {
            line_height: TOOLTIP_LINE,
            lines: self.lines(&letters, f32::INFINITY),
        })
    }

    // --- words --------------------------------------------------------------------

    /// The row of each piece, by where it starts.
    fn origins(
        &self,
        words: &Words,
        own: &Words,
        answers: Option<&Answers>,
    ) -> HashMap<usize, RowId> {
        let mut origins = HashMap::new();
        for (flow, (pieces, number)) in words.pieces.iter().zip(&own.sites).enumerate() {
            let Some(site) = number.and_then(|number| self.document.site(number)) else {
                continue;
            };
            let loose = is_loose(site);
            let answer = answers.and_then(|answers| answers.of(&site.unit, site.id, loose));
            let line = match own.stands {
                Stands::Line(line) if flow == 0 => line,
                _ => 0,
            };
            let mut rows = self
                .plan
                .origins(&site.unit, site.id, loose, answer.as_ref());
            // A step of a line that is typed out is no text of its own.
            let asked = (Some(site.id.number) == Some(self.number)).then_some(self.rows[0]);
            let rows = if line < rows.len() {
                rows.swap_remove(line)
            } else {
                Vec::new()
            };
            let none = rows.iter().all(Option::is_none);
            for (start, row) in pieces.iter().zip(rows) {
                origins.extend(row.or(asked.filter(|_| none)).map(|row| (*start, row)));
            }
        }
        origins
    }

    /// The words on their way to being lines, as they look on `paint`.
    fn letters(
        &self,
        words: &Words,
        own: &Words,
        paint: &Paint,
        answers: Option<&Answers>,
    ) -> Letters<'d> {
        let origins = self.origins(words, own, answers);
        let mut letters = Letters::new(self.fonts);
        self.write(&mut letters, &words.runs.shown, paint, &origins);
        letters
    }

    fn write(
        &self,
        letters: &mut Letters<'_>,
        runs: &[Run],
        around: &Paint,
        origins: &HashMap<usize, RowId>,
    ) {
        for run in runs {
            let paint = around.styled(&run.style);
            let row = origins.get(&run.at).copied();
            match &run.said {
                Said::Words(text) => letters.words(text, &paint, row, self.in_macro),
                Said::Value(value) => {
                    let shown = stand_in(value);
                    letters.piece(shown, &paint, row, Some(value.clone()));
                }
                Said::Translation {
                    key,
                    fallback,
                    with,
                } => {
                    let value = || Value {
                        kind: ValueKind::Translation,
                        name: key.clone(),
                    };
                    let games = games_words(key);
                    let say = |text: &str, letters: &mut Letters<'_>| match fallback {
                        Some((_, at)) if games.is_none() => {
                            let row = origins.get(at).copied();
                            letters.words(text, &paint, row, self.in_macro);
                        }
                        _ => letters.piece(text, &paint, row, Some(value())),
                    };
                    let own = fallback.as_ref().map(|(text, _)| text);
                    let pattern = games.or(own).unwrap_or(key);
                    for part in filled(pattern, with.len()) {
                        match part {
                            Filled::Text(text) => say(text, letters),
                            Filled::Argument(n) => self.write(letters, &with[n], around, origins),
                        }
                    }
                }
            }
        }
    }

    /// All the lines `letters` take in a room, from its left end.
    fn lines(&mut self, letters: &Letters<'_>, room: f32) -> Vec<Line> {
        self.lines_from(letters, room, |_, _| 0.0)
    }

    /// [`Self::lines`], each from where `start` puts it by its letters and
    /// whether it goes on with the one before.
    fn lines_from(
        &mut self,
        letters: &Letters<'_>,
        room: f32,
        start: impl Fn(Range<usize>, bool) -> f32,
    ) -> Vec<Line> {
        let lines = letters.split(room).into_iter();
        let rows = &mut self.rows;
        let line = |(range, goes_on): (Range<usize>, bool)| {
            let x = start(range.clone(), goes_on);
            letters.line(range, x, &mut |row| index(rows, row))
        };
        lines.map(line).collect()
    }

    /// `letters` on one line, whatever they take.
    fn line(&mut self, letters: &Letters<'_>) -> Line {
        let rows = &mut self.rows;
        letters.line(0..letters.len(), 0.0, &mut |row| index(rows, row))
    }

    // --- places -------------------------------------------------------------------

    /// What block `thing` is, when the document says so beside it.
    fn block(&self, thing: Option<&Sketch>, bytes: &[u8]) -> Option<String> {
        let thing = thing?;
        let Frame::Thing { block, .. } = &thing.frame else {
            return None;
        };
        if block.is_some() || !self.region || thing.inside.is_some() {
            return block.clone();
        }
        let at = self.document.site(self.number)?.at?;
        blocks::name_at(Tag::root(bytes).ok()?, at)
    }

    fn sign(&mut self, scene: Scene<'_>, block: &str, back: bool, dye: &Dye) -> Look {
        let block = block.strip_prefix("minecraft:").unwrap_or(block);
        let hanging = block.contains("hanging_sign");
        let name = dye.color.as_deref().unwrap_or("black");
        let known = DYES.iter().find(|(own, _)| *own == name);
        let color = known.map_or(BLACK, |(_, color)| *color);
        let dark = [16, 8, 0].map(|shift| ((color >> shift & 0xff) * 2 / 5) << shift);
        let dark = dark.iter().sum();
        let (color, outline) = match (dye.glowing, color) {
            (false, _) => (dark, None),
            (true, BLACK) => (BLACK, Some(PALE)),
            (true, color) => (color, Some(dark)),
        };
        let (width, line_height) = if hanging { HANGING_SIGN } else { SIGN };
        let mut lines = Vec::with_capacity(SIGN_LINES);
        for line in 0..SIGN_LINES {
            lines.push(match scene.words(Stands::Line(line)) {
                Some((words, own)) => {
                    let paint = Paint::plain(color);
                    let letters = self.letters(words, own, &paint, scene.answers);
                    self.first_line(&letters, width)
                }
                None => Line {
                    width: Some(0.0),
                    ..Line::default()
                },
            });
        }
        Look::Sign {
            wood: wood(block, self.version),
            hanging,
            wall: block.contains("wall_"),
            back,
            dye: name.to_owned(),
            glowing: dye.glowing,
            outline: outline.map(|color| format!("#{color:06x}")),
            width,
            line_height,
            lines,
        }
    }

    /// What a sign shows of a line: as much as goes on the first one the game
    /// breaks it into, in the middle.
    fn first_line(&mut self, letters: &Letters<'_>, room: u32) -> Line {
        let all: Range<usize> = 0..letters.len();
        let shown = letters.split(room as f32).into_iter().next();
        let shown = shown.map_or(0..0, |(range, _)| range);
        let width = letters.width(shown.clone()).ceil() as u32;
        let x = f32::from(room as u16 / 2) - f32::from(width as u16 / 2);
        let x = letters.is_known(shown.clone()).then_some(x);
        let rows = &mut self.rows;
        let mut row_of = |row| index(rows, row);
        let (spans, end) = letters.spans(shown.clone(), x, &mut row_of);
        let (cut, _) = letters.spans(shown.end..all.end, end, &mut row_of);
        Line {
            spans,
            width: end.zip(x).map(|(end, x)| end - x),
            cut,
        }
    }

    fn book(
        &mut self,
        scene: Scene<'_>,
        stands: Stands,
        (signed, generation, pages): (bool, u8, usize),
    ) -> Look {
        let mut cover = |stands, color| {
            let (words, own) = scene.words(stands)?;
            let letters = self.letters(words, own, &Paint::plain(color), scene.answers);
            Some(self.line(&letters))
        };
        let (title, author) = (cover(Stands::Title, WHITE), cover(Stands::Author, GRAY));
        let page = match stands {
            Stands::Page(page) => Some(page),
            _ => None,
        };
        let (width, line_height) = PAGE;
        let mut lines = match page.and_then(|page| scene.words(Stands::Page(page))) {
            Some((words, own)) => {
                let letters = self.letters(words, own, &Paint::plain(BLACK), scene.answers);
                self.lines(&letters, width as f32)
            }
            None => Vec::new(),
        };
        let over = lines.split_off(lines.len().min(PAGE_LINES));
        Look::Book {
            signed,
            title,
            author,
            generation,
            page,
            pages,
            width,
            line_height,
            lines,
            over,
        }
    }
}

impl Drawing<'_> {
    fn is_display(&self) -> bool {
        let site = self.document.site(self.number);
        site.is_some_and(|site| site.lane == Lane::Displays)
    }

    fn display(&mut self, letters: &Letters<'_>, panel: &Panel) -> Look {
        let room = panel.width as f32;
        let lines = letters.split(room).into_iter();
        let widths = lines.map(|(range, _)| letters.width(range).ceil());
        let widest = widths.fold(0.0, f32::max);
        let [alpha, red, green, blue] = panel.background.to_be_bytes();
        let start = |range: Range<usize>, _| {
            let free = widest - letters.width(range).ceil();
            match panel.align {
                Align::Left => 0.0,
                Align::Center => free / 2.0,
                Align::Right => free,
            }
        };
        Look::Display {
            width: panel.width,
            line_height: DISPLAY_LINE,
            align: panel.align,
            background: (alpha > 0).then(|| format!("#{red:02x}{green:02x}{blue:02x}{alpha:02x}")),
            opacity: panel.opacity,
            shadow: panel.shadow,
            see_through: panel.see_through,
            lines: self.lines_from(letters, room, start),
        }
    }

    fn item(&mut self, scene: Scene<'_>, id: &str) -> Look {
        // The one someone gave it is in italics.
        let names = [
            (Stands::Name, Paint::italic(WHITE)),
            (Stands::ItemName, Paint::plain(WHITE)),
        ];
        let name = names.into_iter().find_map(|(stands, paint)| {
            let (words, own) = scene.words(stands)?;
            Some(self.letters(words, own, &paint, scene.answers))
        });
        let mut lore = Vec::new();
        while let Some((words, own)) = scene.words(Stands::Line(lore.len())) {
            let letters = self.letters(words, own, &Paint::italic(LORE), scene.answers);
            lore.push(self.line(&letters));
        }
        Look::Item {
            id: some(id),
            name: name.map(|letters| self.line(&letters)),
            lore,
            line_height: TOOLTIP_LINE,
        }
    }

    /// What a command shows, by the `key` of its row.
    fn message(
        &mut self,
        (words, own): (&Words, &Words),
        key: &str,
        runner: Option<&str>,
        answers: Option<&Answers>,
    ) -> Look {
        let white = Paint::plain(WHITE);
        let origins = self.origins(words, own, answers);
        let mut letters = Letters::new(self.fonts);
        let paint = self.speaks(&mut letters, key, runner);
        self.write(&mut letters, &words.runs.shown, &paint, &origins);
        match key {
            "tellraw" | "say" | "me" | "tell" | "teammsg" | "tm" => {
                let (width, line_height) = CHAT;
                let start = |_, goes_on| if goes_on { INDENT } else { 0.0 };
                Look::Chat {
                    width,
                    line_height,
                    lines: self.lines_from(&letters, width as f32, start),
                }
            }
            "title" => Look::Title {
                title: Some(self.line(&letters)),
                subtitle: None,
            },
            "subtitle" => Look::Title {
                title: None,
                subtitle: Some(self.line(&letters)),
            },
            "actionbar" => Look::ActionBar {
                line: self.line(&letters),
            },
            "bossbar" => Look::BossBar {
                line: self.line(&letters),
                color: "white".to_owned(),
                overlay: "progress".to_owned(),
            },
            _ => {
                let letters = self.letters(words, own, &white, answers);
                Look::Text {
                    lines: self.lines(&letters, f32::INFINITY),
                }
            }
        }
    }

    /// Who chat says a line is from, which goes in front of it, and how the
    /// line looks.
    fn speaks(&self, letters: &mut Letters<'_>, key: &str, runner: Option<&str>) -> Paint {
        let paint = match key {
            "tell" => Paint::italic(GRAY),
            _ => Paint::plain(WHITE),
        };
        let name = match runner {
            Some(runner) => option(runner, "name").unwrap_or(runner),
            None if self.region => "@",
            None => "Server",
        };
        let value = |name: &str| {
            Some(Value {
                kind: ValueKind::Selector,
                name: name.to_owned(),
            })
        };
        let who = runner.unwrap_or("@s");
        let (before, after) = match key {
            "say" => ("[", "] "),
            "me" => ("* ", " "),
            "tell" => ("", " whispers to you: "),
            "teammsg" | "tm" => ("<", "> "),
            _ => return paint,
        };
        letters.piece(before, &paint, None, None);
        letters.piece(name, &paint, None, value(who));
        letters.piece(after, &paint, None, None);
        paint
    }
}

/// The game's own words for `key`, in English as every map starts out.
fn games_words(key: &str) -> Option<&'static String> {
    #[cfg(feature = "native")]
    {
        use std::sync::LazyLock;

        use crate::glossary::vanilla;
        use crate::parsers::Entries;
        static WORDS: LazyLock<Entries> =
            LazyLock::new(|| vanilla::lang_file("en_us").unwrap_or_default());
        WORDS.get(key)
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = key;
        None
    }
}

/// A piece of what a translation says.
enum Filled<'p> {
    Text(&'p str),
    /// The argument that goes there.
    Argument(usize),
}

/// `pattern` with its `%s` and `%1$s` for one of `count` arguments each.
/// Anything else after a `%` makes the game show it as it is.
fn filled(pattern: &str, count: usize) -> Vec<Filled<'_>> {
    let mut parts = Vec::new();
    let (mut start, mut next) = (0, 0);
    let mut chars = pattern.char_indices();
    while let Some((at, c)) = chars.next() {
        if c != '%' {
            continue;
        }
        let rest = &pattern[at + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let numbered = rest[digits..].strip_prefix('$').filter(|_| digits > 0);
        let (kind, argument) = match numbered {
            Some(kind) => (kind, rest[..digits].parse().unwrap_or(0)),
            None => {
                next += usize::from(rest.starts_with('s'));
                (rest, next)
            }
        };
        let end = at + 1 + (rest.len() - kind.len()) + 1;
        let text = &pattern[start..at];
        match kind.chars().next() {
            Some('%') => parts.extend([Filled::Text(text), Filled::Text("%")]),
            Some('s') if (1..=count).contains(&argument) => {
                parts.extend([Filled::Text(text), Filled::Argument(argument - 1)]);
            }
            _ => return vec![Filled::Text(pattern)],
        }
        start = end;
        while chars.clone().next().is_some_and(|(at, _)| at < end) {
            chars.next();
        }
    }
    parts.push(Filled::Text(&pattern[start..]));
    parts
}

/// `id`, when anything says it.
fn some(id: &str) -> Option<String> {
    (!id.is_empty()).then(|| id.to_owned())
}

/// The number of `row` in the look, which it gets when it is new.
fn index(rows: &mut Vec<RowId>, row: RowId) -> usize {
    let known = rows.iter().position(|known| *known == row);
    known.unwrap_or_else(|| {
        rows.push(row);
        rows.len() - 1
    })
}

/// What stands for a value, as wide as it often is.
fn stand_in(value: &Value) -> &str {
    match value.kind {
        ValueKind::Score => "0",
        ValueKind::Nbt => {
            let last = value.name.rsplit('.').next().unwrap_or(&value.name);
            last.split('[').next().unwrap_or(last)
        }
        _ => &value.name,
    }
}

/// The wood of a sign by its block. One that is only called a sign is of oak
/// while there is no other.
fn wood(block: &str, version: i32) -> Option<String> {
    let suffixes = ["_wall_hanging_sign", "_hanging_sign", "_wall_sign", "_sign"];
    let mut woods = suffixes
        .iter()
        .filter_map(|suffix| block.strip_suffix(suffix));
    match woods.next() {
        Some("hanging") => None,
        Some("standing" | "wall") => Some("oak".to_owned()),
        Some(wood) => Some(wood.to_owned()),
        None => (version < WOODS).then(|| "oak".to_owned()),
    }
}
