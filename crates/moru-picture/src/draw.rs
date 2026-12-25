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
    pub em: f32,
    /// Made of squares, and how many pixels wider its strokes are to be.
    pub pixel: Option<usize>,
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
    // Other letters of the same font measure a little otherwise.
    match own < stroke * 0.85 {
        true => (stroke - own).min(fit.em * 0.05),
        false => 0.0,
    }
}

/// Draw `fit` in the look of `old`, inside of `edge`: left, top, right and
/// bottom. `clear` when a pixel is there or not.
pub(crate) fn draw(
    out: &mut Image,
    fit: &Fit,
    old: &Old,
    frame: &Frame,
    edge: [u32; 4],
    clear: bool,
) {
    let look = &old.look;
    let outline = look.outline.map_or(0.0, |(_, width)| width);
    let (dx, dy) = look.depth.map_or((0.0, 0.0), |(_, by)| by);
    // The box holds the shadow as well, and the letters are to its one side.
    let (x, y) = (frame.x - dx / 2.0, frame.y);
    let more = match fit.pixel {
        Some(_) => 0.0,
        None => thicker(fit, old.stroke),
    };
    let mut ends = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (line, (u, v)) in fit.lines.iter().zip(&fit.starts) {
        let fat = (line.fat * fit.scale).max(more) / 2.0;
        let end = u + line.width * fit.scale + fit.pixel.unwrap_or(0) as f32;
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
        return;
    }
    let middle = (x + right_by, y + down_by);
    if let Some(thick) = fit.pixel {
        return draw_pixels(out, fit, thick, look, middle, frame.height, part);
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
    let more = more / fit.scale;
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
    let mix = |new: f32, old: f32| byte((new + old * behind * (1.0 - a)) / all);
    *pixel = [mix(r, old[0]), mix(g, old[1]), mix(b, old[2]), byte(all)];
}

/// Squares: every pixel is in a letter or not. `x` and `y` are the middle of
/// the box, which is `height` pixels high.
fn draw_pixels(
    out: &mut Image,
    fit: &Fit,
    thick: usize,
    look: &Look,
    (x, y): (f32, f32),
    height: f32,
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
}
