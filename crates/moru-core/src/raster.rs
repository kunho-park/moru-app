//! Local-only raster operations. The model proposes pixels; it never writes a pack asset.
//!
//! Originals are noninterlaced 8-bit RGB/RGBA with untagged or standard sRGB samples.
//! The decoder does not premultiply, rescale, or apply a color conversion. The
//! original's sRGB/gAMA/cHRM tags are retained exactly so even viewers that honor
//! them display untouched pixels the same way. Other profiles, transfer functions,
//! palettes, implicit transparency, and orientation metadata are not supported.
//! A proposal's ICC tag (e.g. from a browser canvas) is ignored without
//! decompression; its RGB is interpreted in the original's encoding. The
//! composed preview is the same PNG the user may export.

use std::io::Cursor;

use png::{BitDepth, ColorType, DecodeOptions, Decoder, Encoder, Limits, Transformations, chunk};
use serde::{Deserialize, Serialize};

mod assets;
#[cfg(test)]
mod tests;

pub use assets::{Candidate, discover, load};

const MAX_PNG_BYTES: usize = 20 * 1024 * 1024;
const MAX_PNG_CHUNKS: usize = 4096;
const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: u32 = 4 * 1024 * 1024;
pub const MAX_RECTS: usize = 32;
const CANVAS_SIDE: u32 = 1024;
const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Dimensions of a supported static PNG. Pixel decoding is separate.
pub fn dimensions(png: &[u8]) -> Result<(u32, u32), String> {
    Ok(inspect(png)?.size)
}

/// Boxes are on the original image, may touch but not overlap, and can cover
/// at most half of it. Off-image, empty, and excessive selections are errors.
pub fn validate(width: u32, height: u32, rects: &[Rect]) -> Result<(), String> {
    check_size(width, height)?;
    if rects.is_empty() || rects.len() > MAX_RECTS {
        return Err(format!("Select between 1 and {MAX_RECTS} image regions"));
    }

    let mut selected = 0;
    for (i, rect) in rects.iter().enumerate() {
        if rect.width == 0
            || rect.height == 0
            || rect.x > width
            || rect.y > height
            || rect.width > width - rect.x
            || rect.height > height - rect.y
        {
            return Err("A region is empty or outside the original image".into());
        }
        selected += rect.width * rect.height;
        if selected > width * height / 2 {
            return Err("Regions may cover at most half of the original image".into());
        }
        if rects[..i].iter().any(|prior| {
            rect.x < prior.x + prior.width
                && prior.x < rect.x + rect.width
                && rect.y < prior.y + prior.height
                && prior.y < rect.y + rect.height
        }) {
            return Err("Image regions overlap".into());
        }
    }
    Ok(())
}

/// Pixel-identical PNG for preview/vision egress. No comments, author text,
/// timestamps, or other non-color metadata from the original are emitted.
pub fn model_png(original: &[u8]) -> Result<Vec<u8>, String> {
    let mut header = inspect(original)?;
    let pixels = decode(original, header)?;
    header.pixel_dims = None;
    encode(header, &pixels)
}

/// Copy proposal RGB samples only inside approved opaque regions. All original
/// alpha samples and all unapproved samples (including hidden RGB) stay intact.
pub fn composite(original: &[u8], proposal: &[u8], rects: &[Rect]) -> Result<Vec<u8>, String> {
    composite_impl(original, proposal, rects, false)
}

/// Pad to an exact 1024×1024 API canvas, placing the source at (0, 0) at 1:1 scale.
/// The mask's transparent pixels allow edits; opaque pixels (including all
/// padding) are locked. The actual output still goes through [`composite_canvas`].
pub fn edit_canvas(original: &[u8], rects: &[Rect]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let source = inspect(original)?;
    let (width, height) = source.size;
    check_canvas(source.size)?;
    validate(width, height, rects)?;
    let pixels = decode(original, source)?;
    if source.color == ColorType::Rgba {
        for rect in rects {
            for y in rect.y..rect.y + rect.height {
                if pixels[source.row(rect, y)]
                    .iter()
                    .skip(3)
                    .step_by(4)
                    .any(|&a| a != 255)
                {
                    return Err("Selected regions must contain only opaque original pixels".into());
                }
            }
        }
    }

    let canvas = Header {
        size: (CANVAS_SIDE, CANVAS_SIDE),
        color: ColorType::Rgba,
        pixel_dims: None,
        ..source
    };
    let image = if source.size == canvas.size && source.color == ColorType::Rgba {
        encode(canvas, &pixels)?
    } else {
        let mut image = vec![0; canvas.byte_len()];
        let row_bytes = width as usize * 4;
        for (src, dst) in pixels
            .chunks_exact(source.stride())
            .zip(image.chunks_exact_mut(canvas.stride()))
        {
            let dst = &mut dst[..row_bytes];
            if source.color == ColorType::Rgba {
                dst.copy_from_slice(src);
            } else {
                for (&[r, g, b], dst) in src
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(dst.as_chunks_mut::<4>().0)
                {
                    *dst = [r, g, b, 255];
                }
            }
        }
        encode(canvas, &image)?
    };
    drop(pixels);

    let mask_header = Header::new(canvas.size, ColorType::Rgba);
    let mut mask = vec![255; mask_header.byte_len()];
    for rect in rects {
        for y in rect.y..rect.y + rect.height {
            for alpha in mask[mask_header.row(rect, y)].iter_mut().skip(3).step_by(4) {
                *alpha = 0;
            }
        }
    }
    Ok((image, encode(mask_header, &mask)?))
}

/// Use only the aligned box pixels from a response on the exact padded canvas.
pub fn composite_canvas(
    original: &[u8],
    proposal: &[u8],
    rects: &[Rect],
) -> Result<Vec<u8>, String> {
    composite_impl(original, proposal, rects, true)
}

fn composite_impl(
    original: &[u8],
    proposal: &[u8],
    rects: &[Rect],
    padded: bool,
) -> Result<Vec<u8>, String> {
    let source = inspect(original)?;
    let edited = inspect_png(proposal, true)?;
    let expected = if padded {
        check_canvas(source.size)?;
        (CANVAS_SIDE, CANVAS_SIDE)
    } else {
        source.size
    };
    if edited.size != expected {
        return Err("Image edit returned different dimensions than requested".into());
    }
    validate(source.size.0, source.size.1, rects)?;

    let mut pixels = decode(original, source)?;
    let replacement = decode(proposal, edited)?;
    let mut changed = false;
    for rect in rects {
        for y in rect.y..rect.y + rect.height {
            let from = replacement[edited.row(rect, y)].chunks_exact(edited.channels());
            let to = pixels[source.row(rect, y)].chunks_exact_mut(source.channels());
            for (src, dst) in from.zip(to) {
                if dst.get(3).is_some_and(|&a| a != 255) {
                    return Err("Selected regions must contain only opaque original pixels".into());
                }
                if src.get(3).is_some_and(|&a| a != 255) {
                    return Err("An edited region contains nonopaque proposal pixels".into());
                }
                changed |= src[..3] != dst[..3];
                dst[..3].copy_from_slice(&src[..3]);
            }
        }
    }
    if !changed {
        return Err("The proposal did not visibly change any selected region".into());
    }
    drop(replacement);
    encode(source, &pixels)
}

fn check_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || width * height > MAX_PIXELS
    {
        return Err("PNG dimensions are outside the supported range".into());
    }
    Ok(())
}

fn check_canvas((width, height): (u32, u32)) -> Result<(), String> {
    if width > CANVAS_SIDE || height > CANVAS_SIDE {
        return Err(
            "This image is too large to edit at original scale on a 1024×1024 canvas".into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Header<'a> {
    size: (u32, u32),
    color: ColorType,
    gamma: Option<&'a [u8]>,
    chromaticities: Option<&'a [u8]>,
    srgb: Option<&'a [u8]>,
    pixel_dims: Option<&'a [u8]>,
}

impl Header<'_> {
    fn new(size: (u32, u32), color: ColorType) -> Self {
        Self {
            size,
            color,
            gamma: None,
            chromaticities: None,
            srgb: None,
            pixel_dims: None,
        }
    }

    fn channels(self) -> usize {
        self.color.samples()
    }

    fn stride(self) -> usize {
        self.size.0 as usize * self.channels()
    }

    fn byte_len(self) -> usize {
        self.stride() * self.size.1 as usize
    }

    fn row(self, rect: &Rect, y: u32) -> std::ops::Range<usize> {
        let start = y as usize * self.stride() + rect.x as usize * self.channels();
        start..start + rect.width as usize * self.channels()
    }
}

fn inspect(bytes: &[u8]) -> Result<Header<'_>, String> {
    inspect_png(bytes, false)
}

// Read chunk framing before allocating a pixel buffer. In particular, reject
// unsupported profiles and animation anywhere in the file, not just before
// IDAT where the high-level decoder initially stops. No ancillary data is inflated.
fn inspect_png(bytes: &[u8], proposal: bool) -> Result<Header<'_>, String> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err("PNG exceeds the encoded size limit".into());
    }
    let mut remaining = bytes.strip_prefix(SIGNATURE).ok_or("Not a PNG image")?;
    let (kind, data) = take_chunk(&mut remaining).ok_or("Truncated PNG header")?;
    if kind != b"IHDR" || data.len() != 13 {
        return Err("Invalid PNG header".into());
    }
    let width = u32::from_be_bytes(data[..4].try_into().unwrap());
    let height = u32::from_be_bytes(data[4..8].try_into().unwrap());
    check_size(width, height)?;
    let color = match &data[8..] {
        [8, 2, 0, 0, 0] => ColorType::Rgb,
        [8, 6, 0, 0, 0] => ColorType::Rgba,
        _ => return Err("Only noninterlaced, 8-bit RGB and RGBA PNGs are supported".into()),
    };
    let mut header = Header::new((width, height), color);
    let mut saw_data = false;
    let mut data_ended = false;
    for _ in 0..MAX_PNG_CHUNKS {
        let (kind, payload) = take_chunk(&mut remaining).ok_or("Truncated PNG chunk")?;
        match kind {
            b"IDAT" if !data_ended => {
                saw_data = true;
                continue;
            }
            b"IEND" if saw_data && payload.is_empty() && remaining.is_empty() => return Ok(header),
            b"acTL" | b"fcTL" | b"fdAT" => return Err("Animated PNGs are not supported".into()),
            b"sRGB" if !saw_data && header.srgb.is_none() && matches!(payload, [0..=3]) => {
                header.srgb = Some(payload);
            }
            b"gAMA"
                if !saw_data && header.gamma.is_none() && payload == 45_455_u32.to_be_bytes() =>
            {
                header.gamma = Some(payload);
            }
            b"cHRM"
                if !saw_data && header.chromaticities.is_none() && srgb_chromaticities(payload) =>
            {
                header.chromaticities = Some(payload);
            }
            // Square pixels only; preserve DPI on the original-sized output.
            b"pHYs"
                if !saw_data
                    && header.pixel_dims.is_none()
                    && payload.len() == 9
                    && payload[..4] == payload[4..8]
                    && payload[..4] != [0; 4]
                    && payload[8] <= 1 =>
            {
                header.pixel_dims = Some(payload);
            }
            b"iCCP" if proposal && !saw_data => {}
            b"tEXt" | b"zTXt" | b"iTXt" | b"tIME" => {}
            _ => {
                return Err(
                    "PNG contains unsupported or invalid color, geometry, or chunk metadata".into(),
                );
            }
        }
        data_ended |= saw_data;
    }
    Err("PNG has too many chunks".into())
}

fn take_chunk<'a>(remaining: &mut &'a [u8]) -> Option<(&'a [u8; 4], &'a [u8])> {
    let (head, rest) = remaining.split_at_checked(8)?;
    let len = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
    let (payload, rest) = rest.split_at_checked(len)?;
    *remaining = rest.get(4..)?; // CRC is verified by the decoder.
    Some((head[4..].try_into().ok()?, payload))
}

fn srgb_chromaticities(data: &[u8]) -> bool {
    let standard = [
        31_270_u32, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000,
    ];
    data.len() == 32
        && standard
            .iter()
            .zip(data.as_chunks::<4>().0)
            .all(|(v, b)| *b == v.to_be_bytes())
}

fn reader(bytes: &[u8]) -> Result<png::Reader<Cursor<&[u8]>>, String> {
    let mut options = DecodeOptions::default();
    options.set_ignore_adler32(false);
    options.set_skip_ancillary_crc_failures(false);
    options.set_ignore_text_chunk(true);
    options.set_ignore_iccp_chunk(true);
    let mut decoder = Decoder::new_with_options(Cursor::new(bytes), options);
    decoder.set_transformations(Transformations::IDENTITY);
    decoder.set_limits(Limits {
        bytes: MAX_PNG_BYTES,
    });
    decoder.read_info().map_err(|error| error.to_string())
}

// Verify all rows without allocating a canvas during directory discovery.
fn verify(bytes: &[u8]) -> Result<(), String> {
    let mut reader = reader(bytes)?;
    while reader
        .next_row()
        .map_err(|error| error.to_string())?
        .is_some()
    {}
    reader.finish().map_err(|error| error.to_string())
}

fn decode(bytes: &[u8], header: Header<'_>) -> Result<Vec<u8>, String> {
    let mut reader = reader(bytes)?;
    let mut pixels = vec![0; header.byte_len()];
    reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    reader.finish().map_err(|error| error.to_string())?;
    Ok(pixels)
}

fn encode(header: Header<'_>, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let (width, height) = header.size;
    let mut encoder = Encoder::new(&mut output, width, height);
    encoder.set_color(header.color);
    encoder.set_depth(BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    for (kind, payload) in [
        (chunk::gAMA, header.gamma),
        (chunk::cHRM, header.chromaticities),
        (chunk::sRGB, header.srgb),
        (chunk::pHYs, header.pixel_dims),
    ] {
        if let Some(payload) = payload {
            writer
                .write_chunk(kind, payload)
                .map_err(|error| error.to_string())?;
        }
    }
    writer
        .write_image_data(pixels)
        .map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;
    Ok(output)
}
