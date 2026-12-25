//! New letters in the place and the look of the old ones.

use tiny_skia::{
    Color, FillRule, GradientStop, LineJoin, LinearGradient, Paint, Pixmap, Point, Shader,
    SpreadMode, Stroke, Transform,
};

use crate::find::{self, Ground, Look, Old, line_height};
use crate::fonts::{Fonts, Line, Shaped, Style};
use crate::frame::Frame;
use crate::mask::Mask;
use crate::{Align, Canvas, Face, Image, Outcome, Piece, Reading, Weight, fill};

/// Below this many pixels a letter is hard to read where pixels show.
const SMALL: f32 = 9.0;

/// A piece that will be set.
struct Ready<'t> {
    at: usize,
    text: &'t str,
    old: Old,
    space: Space,
    fit: Fit,
}

pub(crate) fn redraw(
    canvas: &Canvas<'_>,
    reading: &Reading,
    texts: &[Option<&str>],
    fonts: &mut Fonts,
) -> (Image, Vec<Outcome>) {
    let image = canvas.image;
    let pieces = &reading.pieces;
    let frames: Vec<Frame> = pieces
        .iter()
        .map(|piece| Frame::of(piece, image.width, image.height))
        .collect();
    let new = |at: usize| {
        let text = texts.get(at).copied().flatten()?.trim();
        (!text.is_empty() && text != pieces[at].text).then_some(text)
    };
    let mut outcomes = vec![Outcome::Kept; pieces.len()];
    let mut ready: Vec<Ready<'_>> = Vec::new();
    for (at, piece) in pieces.iter().enumerate() {
        let Some(text) = new(at) else {
            continue;
        };
        let beside = |goes: bool| -> Vec<Frame> {
            (0..frames.len())
                .filter(|other| *other != at && new(*other).is_some() == goes)
                .map(|other| frames[other])
                .collect()
        };
        let (going, staying) = (beside(true), beside(false));
        let Some(old) = find::find(image, piece, &frames[at], &going, &staying) else {
            outcomes[at] = Outcome::NotFound;
            continue;
        };
        let others = [going, staying].concat();
        let space = Space::of(image, &frames[at], &old, &others, piece);
        match fit(text, piece, &space, canvas.coarse, fonts, f32::MAX) {
            Some(fit) => ready.push(Ready {
                at,
                text,
                old,
                space,
                fit,
            }),
            None => outcomes[at] = Outcome::NoFont,
        }
    }
    for (most, one) in sizes(pieces, &ready).into_iter().zip(&mut ready) {
        if one.fit.em > most * 1.01
            && let Some(fit) = fit(
                one.text,
                &pieces[one.at],
                &one.space,
                canvas.coarse,
                fonts,
                most,
            )
        {
            one.fit = fit;
        }
    }
    // All of the old goes before any of the new comes, which may reach into
    // the next piece's place.
    let mut out = image.clone();
    for Ready { old, .. } in &ready {
        fill::clear(&mut out, &old.mask, old.ground, canvas.plate);
    }
    let binary = canvas.nearest.is_some();
    for Ready { at, old, fit, .. } in &ready {
        let clear = binary && old.ground == Ground::Clear;
        draw(&mut out, fit, old, &frames[*at], clear);
        outcomes[*at] = Outcome::Set {
            height: fit.em,
            tight: fit.em < if canvas.coarse { SMALL } else { 7.0 },
        };
    }
    if let Some(nearest) = canvas.nearest {
        for (new, old) in out.pixels.iter_mut().zip(&image.pixels) {
            if new != old {
                let [r, g, b, a] = *new;
                *new = match a >= 128 {
                    true => {
                        let [r, g, b] = nearest([r, g, b]);
                        [r, g, b, 255]
                    }
                    false => [0; 4],
                };
            }
        }
    }
    (out, outcomes)
}

pub(crate) fn room(width: u32, height: u32, piece: &Piece, coarse: bool) -> (usize, usize) {
    let frame = Frame::of(piece, width, height);
    let line = line_height(piece, &frame);
    let least = if coarse { SMALL + 1.0 } else { 9.0 };
    let em = (line * 0.8).max(least);
    let letters = (frame.width / em).max(1.0) as usize;
    let lines = ((frame.height + em * 0.2) / (em * 1.2)).max(1.0) as usize;
    (letters, lines.max(piece.text.lines().count()))
}

/// Where a piece may be set, upright around the middle of its box.
struct Space {
    /// Without what the look adds around the letters.
    width: f32,
    height: f32,
    /// How far it could go beyond the box to each side.
    left: f32,
    right: f32,
    up: f32,
    down: f32,
    /// How high the old capitals are.
    capital: f32,
    lines: usize,
}

impl Space {
    fn of(image: &Image, frame: &Frame, old: &Old, others: &[Frame], piece: &Piece) -> Self {
        let outline = old.look.outline.map_or(0.0, |(_, width)| width) * 2.0;
        let (dx, dy) = old.look.depth.map_or((0.0, 0.0), |(_, by)| by);
        let around = (outline + dx.abs(), outline + dy.abs());
        let free = |x: f32, y: f32| free(image, frame, old.ground, others, (x, y));
        Space {
            width: (frame.width - around.0).max(1.0),
            height: (frame.height - around.1).max(1.0),
            left: free(-1.0, 0.0),
            right: free(1.0, 0.0),
            up: free(0.0, -1.0),
            down: free(0.0, 1.0),
            capital: old.capital.max(1.0),
            lines: piece.text.lines().count().max(1),
        }
    }

    /// The width a text may have, as it stands to its box.
    fn wide(&self, align: Align) -> f32 {
        self.width
            + match align {
                Align::Left => self.right,
                Align::Right => self.left,
                Align::Center => self.left.min(self.right) * 2.0,
            }
    }
}

/// How far beyond the box to one side there is nothing but its ground.
fn free(image: &Image, frame: &Frame, ground: Ground, others: &[Frame], way: (f32, f32)) -> f32 {
    let same = |x: u32, y: u32| match ground {
        Ground::Clear => image.at(x, y)[3] < 128,
        Ground::Flat(colour) => {
            let [r, g, b, a] = image.at(x, y);
            let near = colour
                .iter()
                .zip([r, g, b])
                .all(|(a, b)| a.abs_diff(b) < 12);
            a >= 128 && near
        }
        Ground::Picture => false,
    };
    let (sin, cos) = frame.angle.to_radians().sin_cos();
    let (half, side, most) = match way.0 {
        0.0 => (frame.height / 2.0, frame.width / 2.0, frame.height * 0.8),
        _ => (frame.width / 2.0, frame.height / 2.0, frame.width * 2.5),
    };
    let mut far = 0.0;
    while far < most {
        let out = half + far + 2.0;
        let mut along = -side;
        while along <= side {
            let (u, v) = match way.0 {
                0.0 => (along, way.1 * out),
                _ => (way.0 * out, along),
            };
            let x = frame.x + u * cos - v * sin;
            let y = frame.y + u * sin + v * cos;
            let inside =
                (0.0..image.width as f32).contains(&x) && (0.0..image.height as f32).contains(&y);
            if !inside
                || !same(x as u32, y as u32)
                || others
                    .iter()
                    .any(|other| other.holds(x as u32, y as u32, 1.0))
            {
                return far;
            }
            along += 1.0;
        }
        far += 1.0;
    }
    most
}

/// Text that is ready to be drawn.
struct Fit {
    lines: Vec<Line>,
    /// From the size it was shaped at to pixels.
    scale: f32,
    /// Each line's start and baseline from the middle of the box.
    starts: Vec<(f32, f32)>,
    em: f32,
    /// Made of squares, and how many pixels wider its strokes are to be.
    pixel: Option<usize>,
}

/// The text at the best size its place allows, and no larger than `most`.
fn fit(
    text: &str,
    piece: &Piece,
    space: &Space,
    coarse: bool,
    fonts: &mut Fonts,
    most: f32,
) -> Option<Fit> {
    let style = fonts.smooth(piece.face, piece.weight);
    let smooth = best(text, &style, piece, space, coarse, fonts, most);
    // Squares stay sharp where a drawn letter blurs, and lettering made of
    // squares wants them at any size.
    let squares = piece.face == Face::Pixel || smooth.as_ref().is_none_or(|fit| fit.em < 11.5);
    if !coarse || !squares || piece.angle.abs() >= 1.0 {
        return smooth;
    }
    let styles = fonts.pixels(text);
    styles
        .iter()
        .filter_map(|style| best(text, style, piece, space, coarse, fonts, most))
        // Of two sizes that are about the same, the one with more squares
        // says more.
        .max_by(|a, b| {
            let worth = |fit: &Fit| fit.em * (1.0 + 0.012 * fit.em / fit.scale);
            worth(a).total_cmp(&worth(b))
        })
        .or(smooth)
}

/// The best of the ways to break a text into lines. Its own breaks count as
/// long as it can be read with them.
fn best(
    text: &str,
    style: &Style,
    piece: &Piece,
    space: &Space,
    coarse: bool,
    fonts: &mut Fonts,
    most: f32,
) -> Option<Fit> {
    let own = match text.contains('\n') {
        true => fonts
            .shape(text, style, 0.0)
            .and_then(|shaped| set(&shaped, style, piece, space, coarse, most)),
        false => None,
    };
    if own.as_ref().is_some_and(|fit| fit.em >= SMALL) {
        return own;
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lines = ((space.height + space.up + space.down) / (SMALL * 1.15)) as usize;
    let mut ways = Vec::from_iter(own.map(|fit| (fit.em, fit)));
    for count in 1..=lines.clamp(1, 12).max(space.lines) {
        let mut shaped = fonts.shape(&flat, style, 0.0)?;
        if shaped.wrap(count) != count {
            continue;
        }
        let Some(fit) = set(&shaped, style, piece, space, coarse, most) else {
            continue;
        };
        let fit = match count == 1 && display(piece.face) && style.pixel.is_none() {
            true => spread(&flat, fit, style, piece, space, fonts),
            false => fit,
        };
        // As many lines as before look like before.
        let worth = fit.em * if count == space.lines { 1.12 } else { 1.0 };
        ways.push((worth, fit));
    }
    ways.into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, fit)| fit)
}

/// Letters somebody drew to fill a place.
fn display(face: Face) -> bool {
    matches!(face, Face::Block | Face::Brush | Face::Blackletter)
}

/// Put some of the room a shorter text leaves between its letters.
fn spread(
    text: &str,
    fit: Fit,
    style: &Style,
    piece: &Piece,
    space: &Space,
    fonts: &mut Fonts,
) -> Fit {
    let gaps = text.chars().count().saturating_sub(1).max(1) as f32;
    let slack = space.width * 0.9 - fit.lines[0].width * fit.scale;
    let gap = (slack / gaps).min(fit.em * 0.14);
    if gap < fit.em * 0.02 {
        return fit;
    }
    match fonts.shape(text, style, gap / fit.scale) {
        Some(shaped) => place(shaped.lines(), fit.scale, fit.em, style, piece, space),
        None => fit,
    }
}

fn set(
    shaped: &Shaped,
    style: &Style,
    piece: &Piece,
    space: &Space,
    coarse: bool,
    most: f32,
) -> Option<Fit> {
    let lines = shaped.lines();
    let one = lines
        .iter()
        .map(|line| line.bottom - line.top)
        .fold(1.0, f32::max);
    let wide = lines.iter().map(|line| line.width).fold(1.0, f32::max);
    // A syllable of many strokes needs to be higher than a capital was, and
    // fewer lines leave each more of the place.
    let fewer = (space.lines as f32 / lines.len() as f32).clamp(1.0, 1.4);
    let mut high = space.capital * 1.2 * fewer / one;
    if display(piece.face) && lines.len() == 1 {
        let empty = 1.0 - wide * high / space.width;
        high *= 1.0 + 0.6 * (empty - 0.2).clamp(0.0, 0.5);
    }
    let size = shaped.size;
    let least = if coarse { 12.0 } else { 0.0 } / size;
    // On a drawing, a little over the edge does no harm. What is free around
    // the box is for letters that would be too small without it.
    let over = space.height * if lines.len() == 1 { 0.3 } else { 0.04 };
    let height = space.height + space.up.max(over) + space.down.max(over);
    let all = pitch(style, piece) * size * (lines.len() - 1) as f32 + one;
    let scale = high
        .min((space.height + over) / all)
        .max(least)
        .min(height / all)
        .min(space.wide(piece.align) / wide)
        .min(most / size);
    let scale = match style.pixel {
        // Half a pixel more than there is room for can't be seen; a font a
        // size smaller can.
        Some(_) => (scale + 0.12).floor(),
        None => scale,
    };
    (scale > 0.0).then(|| place(lines, scale, size * scale, style, piece, space))
}

/// From one line to the next, in sizes of the font.
fn pitch(style: &Style, piece: &Piece) -> f32 {
    match style.pixel {
        Some(size) => (size + 1.0) / size,
        None if display(piece.face) => 1.02,
        None => 1.16,
    }
}

fn place(
    lines: Vec<Line>,
    scale: f32,
    em: f32,
    style: &Style,
    piece: &Piece,
    space: &Space,
) -> Fit {
    let count = lines.len();
    let of = |line: &Line| (line.bottom - line.top) * scale;
    let height = lines.iter().map(of).fold(1.0, f32::max);
    let own = pitch(style, piece) * em;
    // As many lines as before stand where those stood.
    let pitch = match count > 1 && count == space.lines {
        true => own.max((space.height - space.capital) / (count - 1) as f32),
        false => own,
    };
    let top = lines.iter().map(|line| line.top).fold(f32::MAX, f32::min) * scale;
    let all = pitch * (count - 1) as f32 + height;
    // In the middle, unless the picture ends there or something else begins.
    let over = ((all - space.height) / 2.0).max(0.0);
    let shift =
        (over - space.up.max(over * 0.5)).max(0.0) - (over - space.down.max(over * 0.5)).max(0.0);
    let first = -all / 2.0 - top + shift;
    let starts = lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let width = line.width * scale;
            let x = match piece.align {
                Align::Left => -space.width / 2.0,
                Align::Center => -width / 2.0,
                Align::Right => space.width / 2.0 - width,
            };
            (x, first + pitch * at as f32)
        })
        .collect();
    // One pixel more would close the letters of a smaller font.
    let thick = |size: f32| match piece.weight > Weight::Regular && size >= 14.0 {
        true => scale as usize,
        false => 0,
    };
    Fit {
        lines,
        scale,
        starts,
        em,
        pixel: style.pixel.map(thick),
    }
}

/// Pieces of one look get one size: the smallest any of them needs, unless
/// that one is far smaller than the rest.
fn sizes(pieces: &[Piece], ready: &[Ready<'_>]) -> Vec<f32> {
    let alike = |a: &Ready<'_>, b: &Ready<'_>| {
        let (one, other) = (&pieces[a.at], &pieces[b.at]);
        one.face == other.face
            && one.weight == other.weight
            && (a.space.capital / b.space.capital - 1.0).abs() < 0.16
    };
    ready
        .iter()
        .map(|this| {
            let ems = ready
                .iter()
                .filter(|other| alike(this, other))
                .map(|other| other.fit.em);
            let largest = ems.clone().fold(0.0, f32::max);
            ems.fold(f32::MAX, f32::min).max(largest * 0.7)
        })
        .collect()
}

/// How much wider the strokes of new letters have to be to look like the old
/// ones, in pixels; a letter of many strokes has no room for much.
fn thicker(fit: &Fit, stroke: f32) -> f32 {
    const FINE: f32 = 4.0;
    let mut own = 0.0f32;
    for line in &fit.lines {
        let Some(path) = &line.path else { continue };
        let ink = path.bounds();
        let scale = fit.scale * FINE;
        let size = |length: f32| (length * scale).ceil().max(1.0) as u32 + 2;
        let Some(mut sheet) = Pixmap::new(size(ink.width()), size(ink.height())) else {
            continue;
        };
        let at = Transform::from_translate(1.0, 1.0)
            .pre_scale(scale, scale)
            .pre_translate(-ink.left(), -ink.top());
        let paint = Paint::default();
        sheet.fill_path(path, &paint, FillRule::Winding, at, None);
        let letters = Mask::of([0, 0, sheet.width(), sheet.height()], |x, y| {
            sheet.pixel(x, y).is_some_and(|pixel| pixel.alpha() > 127)
        });
        own = own.max(letters.stroke() / FINE);
    }
    (stroke - own).clamp(0.0, fit.em * 0.05)
}

fn draw(out: &mut Image, fit: &Fit, old: &Old, frame: &Frame, clear: bool) {
    let look = &old.look;
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let (dx, dy) = look.depth.map_or((0.0, 0.0), |(_, by)| by);
    // The look is drawn to the sides of the letters, which stay in the
    // middle of the whole.
    let (mx, my) = (-dx / 2.0, -dy / 2.0);
    let wide = fit
        .lines
        .iter()
        .zip(&fit.starts)
        .flat_map(|(line, (x, _))| [x.abs(), (x + line.width * fit.scale).abs()])
        .fold(0.0, f32::max);
    let high = fit
        .lines
        .iter()
        .zip(&fit.starts)
        .flat_map(|(line, (_, y))| {
            [
                (y + line.top * fit.scale).abs(),
                (y + line.bottom * fit.scale).abs(),
            ]
        })
        .fold(0.0, f32::max);
    let extra = outline + dx.abs().max(dy.abs()) + 3.0;
    let around = frame.sized(wide * 2.0, high * 2.0);
    let part = around.bounds(extra, out.width, out.height);
    let [left, top, right, bottom] = part;
    if right <= left || bottom <= top {
        return;
    }
    if let Some(thick) = fit.pixel {
        let at = (frame.x + mx, frame.y + my);
        return draw_pixels(out, fit, thick, look, frame, at, part);
    }
    let area = (right - left) as f32 * (bottom - top) as f32;
    let finer = [8u32, 4, 2, 1]
        .into_iter()
        .find(|k| area * (k * k) as f32 <= 24_000_000.0)
        .unwrap_or(1);
    let k = finer as f32;
    let Some(mut sheet) = Pixmap::new((right - left) * finer, (bottom - top) * finer) else {
        return;
    };
    let more = thicker(fit, old.stroke) / fit.scale;
    let base = Transform::from_scale(k, k).pre_translate(-(left as f32), -(top as f32));
    let line_at = |at: usize, by: (f32, f32)| {
        let (x, y) = fit.starts[at];
        base.pre_translate(frame.x + mx + by.0, frame.y + my + by.1)
            .pre_concat(Transform::from_rotate(frame.angle))
            .pre_translate(x, y)
            .pre_scale(fit.scale, fit.scale)
    };
    let mut pass = |by: (f32, f32), around: f32, paint: &dyn Fn(usize) -> Paint<'static>| {
        for (at, line) in fit.lines.iter().enumerate() {
            let Some(path) = &line.path else { continue };
            let (paint, transform) = (paint(at), line_at(at, by));
            sheet.fill_path(path, &paint, FillRule::Winding, transform, None);
            let width = around * 2.0 / fit.scale + line.fat.max(more);
            if width > 0.0 {
                let stroke = Stroke {
                    width,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                sheet.stroke_path(path, &paint, &stroke, transform, None);
            }
        }
    };
    let flat = |[r, g, b]: [u8; 3]| {
        move |_: usize| Paint {
            shader: Shader::SolidColor(Color::from_rgba8(r, g, b, 255)),
            anti_alias: true,
            ..Paint::default()
        }
    };
    if let Some((colour, _)) = look.depth {
        let steps = (dx.abs().max(dy.abs()) * k / 2.0).ceil().clamp(1.0, 64.0) as i32;
        for step in (1..=steps).rev() {
            let share = step as f32 / steps as f32;
            pass((dx * share, dy * share), outline, &flat(colour));
        }
    }
    if let Some((colour, width)) = look.outline {
        pass((0.0, 0.0), width, &flat(colour));
    }
    pass((0.0, 0.0), 0.0, &|at| Paint {
        shader: shade(&look.fill, frame.height, fit.starts[at].1, fit.scale),
        anti_alias: true,
        ..Paint::default()
    });

    let cells = (finer * finer) as f32 * 255.0;
    for y in top..bottom {
        for x in left..right {
            let mut sum = [0.0f32; 4];
            for sy in 0..finer {
                for sx in 0..finer {
                    let at = sheet
                        .pixel((x - left) * finer + sx, (y - top) * finer + sy)
                        .expect("in the sheet");
                    let [r, g, b, a] = [at.red(), at.green(), at.blue(), at.alpha()].map(f32::from);
                    sum = [sum[0] + r, sum[1] + g, sum[2] + b, sum[3] + a];
                }
            }
            over(out.at_mut(x, y), sum.map(|c| c / cells), clear);
        }
    }
}

/// The old letters' colours from the top of the box to its bottom, for a
/// line of its own scale that starts at `start`.
fn shade(fill: &[[u8; 3]], height: f32, start: f32, scale: f32) -> Shader<'static> {
    let colour = |[r, g, b]: [u8; 3]| Color::from_rgba8(r, g, b, 255);
    let plain = Shader::SolidColor(colour(fill[0]));
    if fill.len() == 1 {
        return plain;
    }
    let bands = fill.len() as f32;
    let stops = fill
        .iter()
        .enumerate()
        .map(|(at, rgb)| GradientStop::new((at as f32 + 0.5) / bands, colour(*rgb)))
        .collect();
    let y = |at: f32| Point::from_xy(0.0, (at - start) / scale);
    LinearGradient::new(
        y(-height / 2.0),
        y(height / 2.0),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap_or(plain)
}

/// A premultiplied colour over a pixel. Where a pixel is there or not, half
/// of one is.
fn over(pixel: &mut [u8; 4], [r, g, b, a]: [f32; 4], clear: bool) {
    if a <= 0.002 {
        return;
    }
    let byte = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    let behind = f32::from(pixel[3]) / 255.0;
    if clear && behind == 0.0 {
        if a >= 0.5 {
            *pixel = [byte(r / a), byte(g / a), byte(b / a), 255];
        }
        return;
    }
    let all = a + behind * (1.0 - a);
    let old = pixel.map(|c| f32::from(c) / 255.0);
    let mixed = [r, g, b]
        .iter()
        .zip(old)
        .map(|(new, old)| byte((new + old * behind * (1.0 - a)) / all))
        .collect::<Vec<u8>>();
    *pixel = [mixed[0], mixed[1], mixed[2], byte(all)];
}

/// Squares: every pixel is in a letter or not.
fn draw_pixels(
    out: &mut Image,
    fit: &Fit,
    thick: usize,
    look: &Look,
    frame: &Frame,
    (x, y): (f32, f32),
    part: [u32; 4],
) {
    let [left, top, right, bottom] = part;
    let Some(mut sheet) = Pixmap::new(right - left, bottom - top) else {
        return;
    };
    let paint = Paint {
        anti_alias: false,
        ..Paint::default()
    };
    for (line, (dx, dy)) in fit.lines.iter().zip(&fit.starts) {
        let Some(path) = &line.path else { continue };
        let at = Transform::from_translate(
            (x + dx).round() - left as f32,
            (y + dy).round() - top as f32,
        )
        .pre_scale(fit.scale, fit.scale);
        sheet.fill_path(path, &paint, FillRule::Winding, at, None);
    }
    let letters = Mask::of(part, |x, y| {
        sheet
            .pixel(x - left, y - top)
            .is_some_and(|pixel| pixel.alpha() > 127)
    })
    .swept((thick as f32, 0.0));
    let outlined = match look.outline {
        Some((_, width)) => letters.grown(width.round().max(1.0) as usize, |_| true),
        None => letters.clone(),
    };
    let mut put = |x: i64, y: i64, [r, g, b]: [u8; 3]| {
        if (0..i64::from(out.width)).contains(&x) && (0..i64::from(out.height)).contains(&y) {
            *out.at_mut(x as u32, y as u32) = [r, g, b, 255];
        }
    };
    if let Some((colour, (dx, dy))) = look.depth {
        let steps = dx.abs().max(dy.abs()).round().max(1.0) as i64;
        for step in 1..=steps {
            let share = step as f32 / steps as f32;
            let by = ((dx * share).round() as i64, (dy * share).round() as i64);
            for (x, y) in outlined.pixels() {
                put(i64::from(x) + by.0, i64::from(y) + by.1, colour);
            }
        }
    }
    if let Some((colour, _)) = look.outline {
        for (x, y) in outlined.pixels() {
            put(i64::from(x), i64::from(y), colour);
        }
    }
    let bands = look.fill.len();
    for (x, y) in letters.pixels() {
        let (_, v) = frame.upright(x as f32 + 0.5, y as f32 + 0.5);
        let band = ((v / frame.height + 0.5) * bands as f32).max(0.0) as usize;
        put(i64::from(x), i64::from(y), look.fill[band.min(bands - 1)]);
    }
}
