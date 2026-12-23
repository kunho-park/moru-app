//! Java Edition NBT with the named compound root used by FTB Quests.
//! Skip numeric payloads instead of converting them to a value tree: even
//! NaN bits and the element type of an empty TAG_List remain untouched.

use super::{KeyPath, MAX_BYTES, MAX_DEPTH};
use flate2::{Compression, bufread::MultiGzDecoder, write::GzEncoder};
use simd_cesu8::mutf8;
use std::{
    borrow::Cow,
    io::{Read, Write},
    ops::Range,
};

const END: u8 = 0;
const BYTE_ARRAY: u8 = 7;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const INT_ARRAY: u8 = 11;
const LONG_ARRAY: u8 = 12;

pub(super) fn inflate(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    MultiGzDecoder::new(bytes)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|error| format!("invalid FTB Quests gzip: {error}"))?;
    if raw.len() > MAX_BYTES {
        return Err("inflated FTB Quests NBT exceeds 64 MiB".into());
    }
    Ok(raw)
}

pub(super) fn deflate(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(bytes)
        .and_then(|()| encoder.finish())
        .map_err(|error| format!("could not compress FTB Quests NBT: {error}"))
}

/// The most bytes an NBT string's length field can count.
pub(super) const MAX_STRING: usize = u16::MAX as usize;

/// How many bytes `text` takes as Java writes it; UTF-8, which some books
/// hold instead, never takes more.
pub(super) fn encoded_len(text: &str) -> usize {
    mutf8::encode(text).len()
}

pub(super) fn write_string(
    output: &mut Vec<u8>,
    original: &[u8],
    text: &str,
) -> Result<(), String> {
    // v1 also accepted ordinary UTF-8 in Java string fields. Retain that
    // dialect if this field demonstrably uses it, otherwise write Java MUTF-8.
    let length_error = || "FTB Quests NBT string exceeds 65535 encoded bytes".to_owned();
    u16::try_from(text.len()).map_err(|_| length_error())?;
    let encoded = if std::str::from_utf8(original).is_ok_and(mutf8::needs_encoded) {
        Cow::Borrowed(text.as_bytes())
    } else {
        mutf8::encode(text)
    };
    let len = u16::try_from(encoded.len()).map_err(|_| length_error())?;
    output.extend_from_slice(&len.to_be_bytes());
    output.extend_from_slice(encoded.as_ref());
    Ok(())
}

pub(super) fn visit<'a>(
    bytes: &'a [u8],
    visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
) -> Result<(), String> {
    let mut reader = Reader { bytes, offset: 0 };
    if reader.byte()? != COMPOUND {
        return Err(reader.error("expected a named compound root"));
    }
    let root_name = reader.string()?;
    KeyPath::default().field(&root_name, |path| reader.compound(path, 0, visit))?;
    if reader.offset != bytes.len() {
        return Err(reader.error("unexpected bytes after root compound"));
    }
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn error(&self, reason: &str) -> String {
        format!("invalid FTB Quests NBT at byte {}: {reason}", self.offset)
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or_else(|| self.error("invalid length"))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| self.error("truncated tag"))?;
        self.offset = end;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn string(&mut self) -> Result<Cow<'a, str>, String> {
        let length = u16::from_be_bytes(self.take(2)?.try_into().expect("read two bytes"));
        let text = self.take(usize::from(length))?;
        mutf8::decode(text).map_err(|_| self.error("invalid string encoding"))
    }

    fn length(&mut self) -> Result<usize, String> {
        let length = i32::from_be_bytes(self.take(4)?.try_into().expect("read four bytes"));
        usize::try_from(length).map_err(|_| self.error("negative list or array length"))
    }

    fn skip_elements(&mut self, count: usize, width: usize) -> Result<(), String> {
        let length = count
            .checked_mul(width)
            .ok_or_else(|| self.error("invalid length"))?;
        self.take(length)?;
        Ok(())
    }

    fn compound(
        &mut self,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<(), String> {
        loop {
            let tag = self.byte()?;
            if tag == END {
                return Ok(());
            }
            let name = self.string()?;
            path.field(&name, |path| self.value(tag, path, depth + 1, visit))?;
        }
    }

    fn list(
        &mut self,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<(), String> {
        let tag = self.byte()?;
        let count = self.length()?;
        if tag > LONG_ARRAY || (tag == END && count != 0) {
            return Err(self.error("invalid list element tag"));
        }
        if let Some(width) = numeric_size(tag) {
            return self.skip_elements(count, width);
        }
        if count > self.bytes.len() - self.offset {
            return Err(self.error("list length exceeds remaining data"));
        }
        for index in 0..count {
            path.element(index, |path| self.value(tag, path, depth + 1, visit))?;
        }
        Ok(())
    }

    fn value(
        &mut self,
        tag: u8,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(self.error("nesting exceeds 64 levels"));
        }
        if let Some(width) = numeric_size(tag) {
            self.take(width)?;
            return Ok(());
        }
        match tag {
            STRING => {
                let start = self.offset;
                let text = self.string()?;
                visit(&path.0, text, start..self.offset)
            }
            LIST => self.list(path, depth, visit),
            COMPOUND => self.compound(path, depth, visit),
            BYTE_ARRAY | INT_ARRAY | LONG_ARRAY => {
                let count = self.length()?;
                let width = match tag {
                    BYTE_ARRAY => 1,
                    INT_ARRAY => 4,
                    _ => 8,
                };
                self.skip_elements(count, width)
            }
            _ => Err(self.error("unknown tag id")),
        }
    }
}

fn numeric_size(tag: u8) -> Option<usize> {
    match tag {
        1 => Some(1),     // byte
        2 => Some(2),     // short
        3 | 5 => Some(4), // int / float
        4 | 6 => Some(8), // long / double
        _ => None,
    }
}
