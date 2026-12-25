//! Java big-endian named NBT. Views point into the original bytes; we never
//! deserialize or reserialize unrelated tags (including lists and float bits).
//! https://minecraft.wiki/w/NBT_format

use std::{borrow::Cow, ops::Range};

use simd_cesu8::mutf8;

const END: u8 = 0;
pub(crate) const BYTES: u8 = 7;
pub(crate) const STRING: u8 = 8;
pub(crate) const LIST: u8 = 9;
pub(crate) const COMPOUND: u8 = 10;
/// The game's own limit.
const MAX_DEPTH: usize = 512;
const INVALID: &str = "Invalid or truncated Java NBT.";

type Result<T, E = &'static str> = std::result::Result<T, E>;

#[derive(Clone, Copy)]
pub(crate) struct Tag<'a> {
    pub ty: u8,
    pub start: usize,
    bytes: &'a [u8],
}

impl<'a> Tag<'a> {
    pub fn root(bytes: &'a [u8]) -> Result<Self> {
        let mut input = Cursor { bytes, pos: 0 };
        if input.byte()? != COMPOUND {
            return Err(INVALID);
        }
        input.string()?;
        let root = input.tag(COMPOUND)?;
        if input.pos != bytes.len() {
            return Err(INVALID);
        }
        Ok(root)
    }

    pub fn range(self) -> Range<usize> {
        self.start..self.start + self.bytes.len()
    }

    pub fn string(self) -> Option<Cow<'a, str>> {
        (self.ty == STRING)
            .then(|| mutf8::decode(&self.bytes[2..]).ok())
            .flatten()
    }

    pub fn int(self) -> Option<i32> {
        (self.ty == 3).then(|| i32::from_be_bytes(self.bytes.try_into().expect("int tag")))
    }

    /// Any whole number.
    pub fn number(self) -> Option<i64> {
        Some(match self.ty {
            1 => i64::from(i8::from_be_bytes(self.bytes.try_into().ok()?)),
            2 => i64::from(i16::from_be_bytes(self.bytes.try_into().ok()?)),
            3 => i64::from(self.int()?),
            4 => i64::from_be_bytes(self.bytes.try_into().ok()?),
            _ => return None,
        })
    }

    /// The bytes of an array's numbers.
    pub fn array(self) -> &'a [u8] {
        if matches!(self.ty, 7 | 11 | 12) {
            &self.bytes[4..]
        } else {
            &[]
        }
    }

    pub fn double(self) -> Option<f64> {
        (self.ty == 6).then(|| f64::from_be_bytes(self.bytes.try_into().expect("double tag")))
    }

    /// Whether a byte, the NBT boolean, is set.
    pub fn is_true(self) -> bool {
        self.ty == 1 && self.bytes != [0]
    }

    /// From 1.21.5 a list on disk holds one type only: a list of mixed values
    /// wraps each that isn't a compound in one with a single unnamed member.
    pub fn unwrapped(self) -> Self {
        let mut members = self.compound();
        match (members.next(), members.next()) {
            (Some((b"", value)), None) => value,
            _ => self,
        }
    }

    pub fn compound(self) -> impl Iterator<Item = (&'a [u8], Self)> {
        let mut cursor = Cursor {
            bytes: if self.ty == COMPOUND {
                self.bytes
            } else {
                &[END]
            },
            pos: 0,
        };
        std::iter::from_fn(move || {
            let ty = cursor.byte().ok()?;
            if ty == END {
                return None;
            }
            let key = cursor.string().expect("validated compound name");
            let mut tag = cursor.tag(ty).expect("validated compound member");
            tag.start += self.start;
            Some((key, tag))
        })
        .fuse()
    }

    pub fn get(self, name: &[u8]) -> Option<Self> {
        let mut matching = self
            .compound()
            .filter_map(|(key, tag)| (key == name).then_some(tag));
        let first = matching.next()?;
        matching.next().is_none().then_some(first)
    }

    pub fn list(self) -> impl Iterator<Item = Self> {
        let mut cursor = Cursor {
            bytes: self.bytes,
            pos: 0,
        };
        let (ty, length) = if self.ty == LIST {
            (
                cursor.byte().expect("validated list type"),
                cursor.length().expect("validated list length"),
            )
        } else {
            (END, 0)
        };
        (0..length).map(move |_| {
            let mut tag = cursor.tag(ty).expect("validated list entry");
            tag.start += self.start;
            tag
        })
    }
}

/// The names of the root's members in `bytes`, which can end anywhere.
pub(crate) fn first_names(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut input = Cursor { bytes, pos: 0 };
    let is_root = input.byte() == Ok(COMPOUND) && input.string().is_ok();
    std::iter::from_fn(move || {
        let ty = input.byte().ok().filter(|ty| is_root && *ty != END)?;
        let name = input.string().ok()?;
        if input.skip(ty, 1).is_err() {
            input.pos = bytes.len();
        }
        Some(name)
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(INVALID)?;
        let bytes = self.bytes.get(self.pos..end).ok_or(INVALID)?;
        self.pos = end;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().expect("two bytes"));
        self.take(usize::from(n))
    }

    fn length(&mut self) -> Result<usize> {
        let n = i32::from_be_bytes(self.take(4)?.try_into().expect("four bytes"));
        usize::try_from(n).map_err(|_| INVALID)
    }

    fn fixed(&mut self, n: usize, width: usize) -> Result<()> {
        self.take(n.checked_mul(width).ok_or(INVALID)?)?;
        Ok(())
    }

    fn tag(&mut self, ty: u8) -> Result<Tag<'a>> {
        let start = self.pos;
        self.skip(ty, 0)?;
        Ok(Tag {
            ty,
            start,
            bytes: &self.bytes[start..self.pos],
        })
    }

    fn skip(&mut self, ty: u8, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err("The NBT is nested deeper than the game reads.");
        }
        if let Some(width) = numeric_width(ty) {
            return self.fixed(1, width);
        }
        match ty {
            7 | 11 | 12 => {
                let n = self.length()?;
                self.fixed(
                    n,
                    match ty {
                        7 => 1,
                        11 => 4,
                        _ => 8,
                    },
                )?;
            }
            STRING => {
                self.string()?;
            }
            LIST => {
                let ty = self.byte()?;
                let n = self.length()?;
                if ty > 12 || (ty == END && n != 0) {
                    return Err(INVALID);
                }
                if let Some(width) = numeric_width(ty) {
                    self.fixed(n, width)?;
                } else {
                    for _ in 0..n {
                        self.skip(ty, depth + 1)?;
                    }
                }
            }
            COMPOUND => loop {
                let ty = self.byte()?;
                if ty == END {
                    break;
                }
                self.string()?;
                self.skip(ty, depth + 1)?;
            },
            _ => return Err(INVALID),
        }
        Ok(())
    }
}

fn numeric_width(ty: u8) -> Option<usize> {
    match ty {
        1 => Some(1),
        2 => Some(2),
        3 | 5 => Some(4),
        4 | 6 => Some(8),
        _ => None,
    }
}

pub(crate) fn encoded_string(text: &str) -> Result<Vec<u8>> {
    let bytes = mutf8::encode(text);
    let len =
        u16::try_from(bytes.len()).map_err(|_| "The text is longer than an NBT string can be.")?;
    let mut output = Vec::with_capacity(2 + bytes.len());
    output.extend_from_slice(&len.to_be_bytes());
    output.extend_from_slice(&bytes);
    Ok(output)
}
