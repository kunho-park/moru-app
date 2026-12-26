//! Fonts, and text as shapes.

use std::borrow::Cow;
use std::sync::Arc;

use parley::fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, SourceCache};
use parley::{
    FontContext, FontFamily, FontFamilyName, FontWeight, GenericFamily, Layout, LayoutContext,
    PositionedLayoutItem, StyleProperty, WordBreak,
};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{Path, PathBuilder};

use crate::{Face, Weight};

/// A file that is no font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadFont;

impl std::fmt::Display for BadFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a font")
    }
}

impl std::error::Error for BadFont {}

struct Own {
    face: Face,
    family: String,
    /// The size its squares are pixels at.
    pixel: Option<f32>,
    data: Blob<u8>,
}

/// The fonts lettering can be set in.
pub struct Fonts {
    context: FontContext,
    layouts: LayoutContext<()>,
    own: Vec<Own>,
}

/// How a text is set.
#[derive(Clone, Debug)]
pub(crate) struct Style {
    families: Vec<FontFamilyName<'static>>,
    weight: FontWeight,
    pub pixel: Option<f32>,
}

/// A line of text at the size it was set in: its baseline at 0, its first
/// letter at 0.
pub(crate) struct Line {
    pub path: Option<Path>,
    pub width: f32,
    /// From the top of its letters to where most of them end, and to the end
    /// of the tails of a few.
    pub top: f32,
    pub foot: f32,
    pub bottom: f32,
    /// How much its strokes are thickened, for want of a bolder font.
    pub fat: f32,
}

/// The size outlines are taken at, to be scaled.
pub(crate) const UNIT: f32 = 100.0;

impl Fonts {
    /// `system` puts the computer's own fonts behind the added ones, for
    /// letters none of those has.
    pub fn new(system: bool) -> Self {
        let options = CollectionOptions {
            shared: false,
            system_fonts: system,
        };
        Fonts {
            context: FontContext {
                collection: Collection::new(options),
                source_cache: SourceCache::default(),
            },
            layouts: LayoutContext::new(),
            own: Vec::new(),
        }
    }

    /// Add a font file for a kind of lettering; the first added is preferred.
    /// `pixel` is the size a font of squares is made for.
    pub fn add(
        &mut self,
        data: impl Into<Arc<Vec<u8>>>,
        face: Face,
        pixel: Option<f32>,
    ) -> Result<(), BadFont> {
        let data = Blob::new(data.into());
        let own = FontRef::from_index(data.as_ref(), 0)
            .ok()
            .and_then(|font| {
                let names = font.localized_strings(skrifa::string::StringId::FAMILY_NAME);
                names.english_or_first().map(|name| name.to_string())
            })
            .ok_or(BadFont)?;
        // One family can serve two kinds, and its weights belong together.
        let family = match pixel {
            Some(size) => format!("{face:?} {size} {own}"),
            None => format!("{face:?} {own}"),
        };
        let named = FontInfoOverride {
            family_name: Some(&family),
            ..FontInfoOverride::default()
        };
        self.context
            .collection
            .register_fonts(data.clone(), Some(named));
        self.own.push(Own {
            face,
            family,
            pixel,
            data,
        });
        Ok(())
    }

    /// The faces to look in, best first.
    fn like(face: Face) -> &'static [Face] {
        use Face::*;
        match face {
            Pixel => &[Pixel, Block, Sans],
            Sans => &[Sans],
            Condensed => &[Condensed, Sans],
            Rounded => &[Rounded, Sans],
            Serif => &[Serif, Sans],
            Blackletter => &[Blackletter, Serif, Sans],
            Hand => &[Hand, Rounded, Sans],
            Brush => &[Brush, Hand, Block, Sans],
            Block => &[Block, Sans],
        }
    }

    /// Smooth lettering of a kind.
    pub(crate) fn smooth(&self, face: Face, weight: Weight) -> Style {
        let mut families: Vec<FontFamilyName<'static>> = Vec::new();
        for face in Self::like(face) {
            for own in self
                .own
                .iter()
                .filter(|own| own.face == *face && own.pixel.is_none())
            {
                let name = FontFamilyName::Named(Cow::Owned(own.family.clone()));
                if !families.contains(&name) {
                    families.push(name);
                }
            }
        }
        families.push(FontFamilyName::Generic(match face {
            Face::Serif | Face::Blackletter => GenericFamily::Serif,
            _ => GenericFamily::SansSerif,
        }));
        let weight = match weight {
            Weight::Regular => 500.0,
            Weight::Bold => 700.0,
            Weight::Black => 900.0,
        };
        Style {
            families,
            weight: FontWeight::new(weight),
            pixel: None,
        }
    }

    /// The fonts of squares that have every letter of `text`.
    pub(crate) fn pixels(&self, text: &str) -> Vec<Style> {
        let has = |own: &&Own| {
            FontRef::from_index(own.data.as_ref(), 0).is_ok_and(|font| {
                let map = font.charmap();
                text.chars()
                    .all(|c| c.is_whitespace() || is_unseen(c) || map.map(c).is_some())
            })
        };
        self.own
            .iter()
            .filter(|own| own.pixel.is_some())
            .filter(has)
            .map(|own| Style {
                families: vec![FontFamilyName::Named(Cow::Owned(own.family.clone()))],
                weight: FontWeight::NORMAL,
                pixel: own.pixel,
            })
            .collect()
    }

    /// `text` ready to be broken into lines, at its font's own size or
    /// [`UNIT`], with `gap` more between its letters. `None` when a letter of
    /// it is in no font.
    pub(crate) fn shape(&mut self, text: &str, style: &Style, gap: f32) -> Option<Shaped> {
        let size = style.pixel.unwrap_or(UNIT);
        let mut builder =
            self.layouts
                .ranged_builder(&mut self.context, text, 1.0, style.pixel.is_some());
        builder.push_default(FontFamily::List(Cow::Borrowed(&style.families)));
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::FontWeight(style.weight));
        builder.push_default(StyleProperty::LetterSpacing(gap));
        // Korean has spaces to break at; Chinese and Japanese don't.
        if text.chars().any(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c)) {
            builder.push_default(StyleProperty::WordBreak(WordBreak::KeepAll));
        }
        let mut shaped = Shaped {
            layout: builder.build(text),
            size,
            wide: text.chars().any(is_wide),
        };
        shaped.layout.break_all_lines(None);
        shaped.is_whole(text).then_some(shaped)
    }
}

/// Whether a character only says how others are joined, broken, turned or
/// drawn, and is nothing to see itself.
pub(crate) fn is_unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{feff}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{e0000}'..='\u{e0fff}'
    )
}

/// Whether a letter fills a square, as those of Chinese, Japanese and Korean
/// do.
pub(crate) fn is_wide(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11ff}'
        | '\u{2e80}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{3ffff}'
    )
}

pub(crate) struct Shaped {
    layout: Layout<()>,
    pub size: f32,
    /// Whether it has letters that fill a square.
    pub wide: bool,
}

impl Shaped {
    /// Whether all of `text` can be seen. A font may know a letter and have
    /// no shape for it, and where no font knows one, nothing says so.
    fn is_whole(&self, text: &str) -> bool {
        let mut drawn = vec![false; text.len()];
        for run in self.layout.lines().flat_map(|line| line.runs()) {
            let Some(hand) = Hand::of(&run) else { continue };
            let mut shown = false;
            for letter in run.clusters() {
                // The first of some joined letters has the shape of all.
                if !letter.is_ligature_continuation() {
                    let mut glyphs = letter.glyphs();
                    shown = glyphs.clone().all(|glyph| glyph.id != 0)
                        && glyphs.any(|glyph| hand.draw(glyph.id, &mut Pen::default()));
                }
                drawn[letter.text_range()].fill(shown);
            }
        }
        let mut letters = text.char_indices();
        letters.all(|(at, c)| drawn[at] || c.is_whitespace() || is_unseen(c))
    }

    /// Break it into at most `count` lines, as even as its words allow. The
    /// answer is how many there are.
    pub fn wrap(&mut self, count: usize) -> usize {
        self.layout.break_all_lines(None);
        let whole = self.layout.width();
        if self.layout.len() < count {
            let (mut low, mut high) = (whole / count as f32 * 0.8, whole);
            // Halved so often, a line as wide as a picture is right to a
            // part of a pixel.
            for _ in 0..12 {
                let middle = (low + high) / 2.0;
                self.layout.break_all_lines(Some(middle));
                match self.layout.len() <= count {
                    true => high = middle,
                    false => low = middle,
                }
            }
            self.layout.break_all_lines(Some(high));
        }
        self.layout.len()
    }

    pub fn lines(&self) -> Vec<Line> {
        self.layout.lines().map(|line| outline(&line)).collect()
    }
}

fn outline(line: &parley::Line<'_, ()>) -> Line {
    let mut pen = Pen::default();
    let mut feet: Vec<f32> = Vec::new();
    let (mut width, mut fat) = (0.0f32, 0.0);
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(glyphs) = item else {
            continue;
        };
        let run = glyphs.run();
        let Some(hand) = Hand::of(run) else { continue };
        if run.synthesis().embolden() {
            fat = run.font_size() * 0.035;
        }
        let mut at = glyphs.offset();
        for glyph in glyphs.glyphs() {
            (pen.x, pen.y, pen.foot) = (at + glyph.x, glyph.y, f32::MIN);
            at += glyph.advance;
            if hand.draw(glyph.id, &mut pen) {
                feet.push(pen.foot);
            }
        }
        width = width.max(at);
    }
    let path = pen.path.finish();
    let ink = path.as_ref().map(|path| path.bounds());
    feet.sort_by(f32::total_cmp);
    Line {
        width: ink.map_or(width, |ink| ink.right()),
        top: ink.map_or(0.0, |ink| ink.top()),
        foot: feet
            .get(feet.len().saturating_sub(1) / 2)
            .copied()
            .unwrap_or(0.0),
        bottom: ink.map_or(0.0, |ink| ink.bottom()),
        path,
        fat,
    }
}

/// Draws the glyphs of a run in its font.
struct Hand<'a> {
    outlines: OutlineGlyphCollection<'a>,
    size: Size,
    place: Vec<NormalizedCoord>,
}

impl<'a> Hand<'a> {
    fn of(run: &parley::Run<'a, ()>) -> Option<Self> {
        let font = FontRef::from_index(run.font().data.as_ref(), run.font().index).ok()?;
        let place = run.normalized_coords().iter();
        Some(Hand {
            outlines: font.outline_glyphs(),
            size: Size::new(run.font_size()),
            place: place
                .map(|coord| NormalizedCoord::from_bits(coord.to_bits()))
                .collect(),
        })
    }

    /// Draw a glyph, if there is anything to draw.
    fn draw(&self, glyph: u32, pen: &mut Pen) -> bool {
        let before = pen.strokes;
        let how = DrawSettings::unhinted(self.size, LocationRef::new(&self.place));
        self.outlines
            .get(GlyphId::new(glyph))
            .is_some_and(|shape| shape.draw(how, pen).is_ok())
            && pen.strokes > before
    }
}

/// Draws a glyph where it belongs in its line; fonts count upwards.
#[derive(Default)]
struct Pen {
    path: PathBuilder,
    x: f32,
    y: f32,
    /// How far down the glyph reaches.
    foot: f32,
    /// How many lines it drew.
    strokes: usize,
}

impl Pen {
    fn at(&mut self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (self.x + x, self.y - y);
        self.foot = self.foot.max(y);
        (x, y)
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.strokes += 1;
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let ((cx, cy), (x, y)) = (self.at(cx, cy), self.at(x, y));
        self.strokes += 1;
        self.path.quad_to(cx, cy, x, y);
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let ((ax, ay), (bx, by), (x, y)) = (self.at(ax, ay), self.at(bx, by), self.at(x, y));
        self.strokes += 1;
        self.path.cubic_to(ax, ay, bx, by, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }
}
