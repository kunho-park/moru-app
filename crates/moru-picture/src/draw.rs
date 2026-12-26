//! Letters into pixels, with all that was drawn on the old ones.

use tiny_skia::{
    Color, FillRule, GradientStop, LineJoin, LinearGradient, Paint, Pixmap, Point, Shader,
    SpreadMode, Stroke, Transform,
};

use crate::Image;
use crate::find::{Look, Old};
use crate::fonts::Line;
use crate::frame::Frame;
use crate::mask::Mask;

/// Text that is ready to be drawn.
pub(crate) struct Fit {
    pub lines: Vec<Line>,
    /// From the size it was shaped at to pixels.
    pub scale: f32,
    /// Each line's start and baseline from the middle of the box.
    pub starts: Vec<(f32, f32)>,
    /// From the top of its letters to where most of them end, from a
    /// baseline.
    pub band: (f32, f32),
    /// How far down it had to go from where the old letters were, for lack of
    /// room above them, or up.
    pub shift: f32,
    pub em: f32,
    /// The size its font is made of squares for, if it is.
    pub squares: Option<f32>,
    /// How many pixels wider its strokes of squares are to be.
    pub thick: usize,
}

impl Fit {
    /// Where its letters begin and end, from the middle of the box.
    pub fn ends(&self) -> (f32, f32) {
        let ends = self.lines.iter().zip(&self.starts);
        let ends = ends.map(|(line, (x, _))| (*x, x + line.width * self.scale + self.thick as f32));
        ends.fold((f32::MAX, f32::MIN), |(from, to), (l, r)| {
            (from.min(l), to.max(r))
        })
    }
}

/// A line by itself, `scale` times as large as it was shaped and drawn `fine`
/// times as large as that, or less where that is large enough, and how fine
/// it is.
fn alone(line: &Line, scale: f32, fine: f32) -> Option<(Mask, f32)> {
    let path = line.path.as_ref()?;
    let ink = path.bounds();
    let area = ink.width() * ink.height() * scale * scale;
    let fine = (4_000_000.0 / area.max(1.0)).sqrt().min(fine);
    let scale = scale * fine;
    let size = |length: f32| (length * scale).ceil().max(1.0) as u32 + 2;
    let mut sheet = Pixmap::new(size(ink.width()), size(ink.height()))?;
    let at = Transform::from_translate(1.0, 1.0)
        .pre_scale(scale, scale)
        .pre_translate(-ink.left(), -ink.top());
    sheet.fill_path(path, &Paint::default(), FillRule::Winding, at, None);
    let part = [0, 0, sheet.width(), sheet.height()];
    let shown = |x, y| sheet.pixel(x, y).is_some_and(|pixel| pixel.alpha() > 127);
    Some((Mask::of(part, shown), fine))
}

/// How many pixels wider strokes of squares may be to look like the old ones:
/// all that is missing where only few of the gaps in and between letters get
/// narrow, or half a square, unless most do.
pub(crate) fn bolder(fit: &Fit, stroke: f32) -> usize {
    let own = fit.scale as usize;
    let by = ((stroke * 1.1).round() as usize)
        .saturating_sub(own)
        .min(own);
    let mut gaps = Vec::new();
    let lines = fit.lines.iter();
    for (letters, _) in lines.filter_map(|line| alone(line, fit.scale, 1.0)) {
        for row in letters.on.chunks(letters.width) {
            let mut last = None;
            for at in (0..row.len()).filter(|at| row[*at]) {
                gaps.extend(last.map(|last| at - last - 1).filter(|gap| *gap > 0));
                last = Some(at);
            }
        }
    }
    let fits = |by: &usize| {
        let narrow = gaps.iter().filter(|gap| **gap < by + own).count();
        let few = if by * 2 > own { 5 } else { 2 };
        narrow * few <= gaps.len()
    };
    [by, by.min(own / 2)].into_iter().find(fits).unwrap_or(0)
}

/// How much wider the strokes of new letters have to be to look like the old
/// ones, or to be bold in a font that is not, in pixels. Half of the narrow
/// gaps in a letter of many strokes stays open, though from `afar` one sees
/// its strokes better than the narrowest gaps.
fn thicker(fit: &Fit, stroke: f32, afar: bool) -> f32 {
    let (mut own, mut gaps, mut fat) = (0.0_f32, f32::MAX, 0.0_f32);
    for line in &fit.lines {
        if let Some((letters, fine)) = alone(line, fit.scale, 4.0) {
            own = own.max(letters.stroke() / fine);
            gaps = gaps.min(letters.gaps(if afar { 4 } else { 10 }) / fine);
            fat = fat.max(line.fat * fit.scale);
        }
    }
    // Other letters of the same font measure a little otherwise.
    let more = match own < stroke * 0.85 {
        true => (stroke - own).min(fit.em * 0.05),
        false => 0.0,
    };
    more.max(fat).min(gaps / 2.0)
}

/// Draw `fit` in the look of `old`, inside of `edge`: left, top, right and
/// bottom. Where pixels are `whole`, none has a part of two things. Some are
/// looked at from `afar`. The answer are the letters themselves.
pub(crate) fn draw(
    out: &mut Image,
    fit: &Fit,
    old: &Old,
    frame: &Frame,
    edge: [u32; 4],
    whole: bool,
    afar: bool,
) -> Mask {
    let look = &old.look;
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let (dx, dy) = look.depth.map_or((0.0, 0.0), |(_, by)| by);
    // The box holds the shadow as well, and the letters are to its one side.
    let (x, y) = (frame.x - dx / 2.0, frame.y);
    let more = match fit.squares {
        Some(_) => 0.0,
        None => thicker(fit, old.stroke, afar),
    };
    let fat = more / 2.0;
    let mut ends = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (line, (u, v)) in fit.lines.iter().zip(&fit.starts) {
        let end = u + line.width * fit.scale + fit.thick as f32;
        let down = [
            v + line.top * fit.scale - fat,
            v + line.bottom * fit.scale + fat,
        ];
        for (u, v) in down.iter().flat_map(|v| [(u - fat, *v), (end + fat, *v)]) {
            let (u, v) = frame.turned(u, v);
            ends = [
                ends[0].min(u),
                ends[1].min(v),
                ends[2].max(u),
                ends[3].max(v),
            ];
        }
    }
    let [left, top, right, bottom] = [
        x + ends[0] - outline + dx.min(0.0),
        y + ends[1] - outline + dy.min(0.0),
        x + ends[2] + outline + dx.max(0.0),
        y + ends[3] + outline + dy.max(0.0),
    ];
    // What would be over the edge goes back.
    let back = |from: f32, to: f32, side: usize| {
        let (low, high) = (edge[side] as f32, edge[side + 2] as f32);
        (low - from).max(0.0) - (to - high).max(0.0)
    };
    let (right_by, down_by) = (back(left, right, 0), back(top, bottom, 1));
    let clip = |at: f32, most: u32| at.clamp(0.0, most as f32) as u32;
    let part = [
        clip(left + right_by - 2.0, out.width),
        clip(top + down_by - 2.0, out.height),
        clip(right + right_by + 3.0, out.width),
        clip(bottom + down_by + 3.0, out.height),
    ];
    let [left, top, right, bottom] = part;
    if right <= left || bottom <= top {
        return Mask::of(part, |_, _| false);
    }
    let middle = (x + right_by, y + down_by);
    if fit.squares.is_some() {
        return draw_squares(out, fit, look, middle, frame.height, part);
    }
    let more = more / fit.scale;
    // What is too much for one sheet is drawn some rows at a time.
    let rows = ((SHEET / (right - left) as f32) as u32).max(1);
    let mut on = Vec::with_capacity(((right - left) * (bottom - top)) as usize);
    for top in (top..bottom).step_by(rows as usize) {
        let part = [left, top, right, (top + rows).min(bottom)];
        draw_smooth(out, fit, look, frame, middle, (more, whole), part);
        on.extend(cover(fit, frame, middle, more, part));
    }
    Mask::of(part, |_, _| false).with(on)
}

/// How many pixels a sheet to draw on has at the most.
const SHEET: f32 = 24_000_000.0;

/// Which pixels of `part` are letters for the most part, row by row.
fn cover(
    fit: &Fit,
    frame: &Frame,
    (x, y): (f32, f32),
    more: f32,
    [left, top, right, bottom]: [u32; 4],
) -> Vec<bool> {
    let Some(mut sheet) = Pixmap::new(right - left, bottom - top) else {
        return Vec::new();
    };
    let paint = Paint::default();
    for (line, (u, v)) in fit.lines.iter().zip(&fit.starts) {
        let Some(path) = &line.path else { continue };
        let at = Transform::from_translate(x - left as f32, y - top as f32)
            .pre_concat(Transform::from_rotate(frame.angle))
            .pre_translate(*u, *v)
            .pre_scale(fit.scale, fit.scale);
        sheet.fill_path(path, &paint, FillRule::Winding, at, None);
        if more > 0.0 {
            let stroke = Stroke {
                width: more,
                ..Stroke::default()
            };
            sheet.stroke_path(path, &paint, &stroke, at, None);
        }
    }
    let pixels = sheet.pixels().iter();
    pixels.map(|pixel| pixel.alpha() > 127).collect()
}

/// Letters of any shape, their strokes `more` wider than the font's, as far as
/// they are in `part`.
fn draw_smooth(
    out: &mut Image,
    fit: &Fit,
    look: &Look,
    frame: &Frame,
    middle: (f32, f32),
    (more, whole): (f32, bool),
    [left, top, right, bottom]: [u32; 4],
) {
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let (dx, dy) = look.depth.map_or((0.0, 0.0), |(_, by)| by);
    let area = (right - left) as f32 * (bottom - top) as f32;
    let finer = [8u32, 4, 2, 1]
        .into_iter()
        .find(|k| area * (k * k) as f32 <= SHEET)
        .unwrap_or(1);
    let k = finer as f32;
    let Some(mut sheet) = Pixmap::new((right - left) * finer, (bottom - top) * finer) else {
        return;
    };
    let base = Transform::from_scale(k, k).pre_translate(-(left as f32), -(top as f32));
    let line_at = |at: usize, by: (f32, f32)| {
        let (x, y) = fit.starts[at];
        base.pre_translate(middle.0 + by.0, middle.1 + by.1)
            .pre_concat(Transform::from_rotate(frame.angle))
            .pre_translate(x, y)
            .pre_scale(fit.scale, fit.scale)
    };
    let mut pass = |by: (f32, f32), around: f32, paint: &dyn Fn(usize) -> Paint<'static>| {
        for (at, line) in fit.lines.iter().enumerate() {
            let Some(path) = &line.path else { continue };
            let (paint, transform) = (paint(at), line_at(at, by));
            sheet.fill_path(path, &paint, FillRule::Winding, transform, None);
            let width = around * 2.0 / fit.scale + more;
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
            anti_alias: !whole,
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
        anti_alias: !whole,
        ..Paint::default()
    });

    let mut cells = Vec::with_capacity((finer * finer) as usize);
    for (x, y) in (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y))) {
        cells.clear();
        for row in 0..finer {
            let start = ((y - top) * finer + row) * sheet.width() + (x - left) * finer;
            let start = start as usize;
            cells.extend_from_slice(&sheet.pixels()[start..start + finer as usize]);
        }
        if whole {
            cells
                .sort_unstable_by_key(|cell| [cell.alpha(), cell.red(), cell.green(), cell.blue()]);
            let same = cells.chunk_by(|a, b| a == b);
            let empty = cells.partition_point(|cell| cell.alpha() == 0);
            let most = same
                .filter(|cells| cells[0].alpha() > 0)
                .max_by_key(|cells| cells.len());
            if let Some([cell, ..]) = most
                && empty * 2 <= cells.len()
            {
                *out.at_mut(x, y) = [cell.red(), cell.green(), cell.blue(), 255];
            }
            continue;
        }
        let sum = cells.iter().fold([0.0f32; 4], |sum, cell| {
            let cell = [cell.red(), cell.green(), cell.blue(), cell.alpha()];
            std::array::from_fn(|at| sum[at] + f32::from(cell[at]))
        });
        over(
            out.at_mut(x, y),
            sum.map(|c| c / (cells.len() as f32 * 255.0)),
        );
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

/// A premultiplied colour over a pixel.
fn over(pixel: &mut [u8; 4], [r, g, b, a]: [f32; 4]) {
    if a <= 0.002 {
        return;
    }
    let byte = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    let behind = f32::from(pixel[3]) / 255.0;
    let all = a + behind * (1.0 - a);
    let old = pixel.map(|c| f32::from(c) / 255.0);
    let mix = |new: f32, old: f32| byte((new + old * behind * (1.0 - a)) / all);
    *pixel = [mix(r, old[0]), mix(g, old[1]), mix(b, old[2]), byte(all)];
}

/// Squares: every pixel is in a letter or not. `x` and `y` are the middle of
/// the box, which is `height` pixels high.
fn draw_squares(
    out: &mut Image,
    fit: &Fit,
    look: &Look,
    (x, y): (f32, f32),
    height: f32,
    part: [u32; 4],
) -> Mask {
    let [left, top, right, bottom] = part;
    let Some(mut sheet) = Pixmap::new(right - left, bottom - top) else {
        return Mask::of(part, |_, _| false);
    };
    let paint = Paint {
        anti_alias: false,
        ..Paint::default()
    };
    // Computers differ in the last digits. What is halfway between two pixels
    // has to go to the same one on each.
    let whole = |at: f32| ((at * 16.0).round() / 16.0).round();
    for (line, (dx, dy)) in fit.lines.iter().zip(&fit.starts) {
        let Some(path) = &line.path else { continue };
        let at = Transform::from_translate(whole(x + dx) - left as f32, whole(y + dy) - top as f32)
            .pre_scale(fit.scale, fit.scale);
        sheet.fill_path(path, &paint, FillRule::Winding, at, None);
    }
    let letters = Mask::of(part, |x, y| {
        sheet
            .pixel(x - left, y - top)
            .is_some_and(|pixel| pixel.alpha() > 127)
    })
    .swept((fit.thick as f32, 0.0));
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let outlined = letters.grown(outline.round() as usize, |_| true);
    let mut put = |x: i64, y: i64, [r, g, b]: [u8; 3]| {
        if (0..i64::from(out.width)).contains(&x) && (0..i64::from(out.height)).contains(&y) {
            *out.at_mut(x as u32, y as u32) = [r, g, b, 255];
        }
    };
    if let Some((colour, (dx, dy))) = look.depth {
        // Both together end on the pixel where the old ones did.
        let whole = |by: f32| ((outline + by.abs()).round() - outline.round()) * by.signum();
        let (dx, dy) = (whole(dx), whole(dy));
        let steps = dx.abs().max(dy.abs()) as i64;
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
    for (x, row) in letters.pixels() {
        let down = (row as f32 + 0.5 - y) / height + 0.5;
        let band = (down * bands as f32).max(0.0) as usize;
        put(i64::from(x), i64::from(row), look.fill[band.min(bands - 1)]);
    }
    letters
}
