//! A Java class file's header and constant pool, and nothing after them:
//! every string literal written in the source is in the pool, so methods,
//! fields and bytecode are never read.

use std::borrow::Cow;
use std::collections::BTreeSet;

use simd_cesu8::mutf8;

const MAGIC: [u8; 4] = [0xCA, 0xFE, 0xBA, 0xBE];
/// Literal bytes one class may contribute; real classes hold far less.
const MAX_LITERAL_BYTES: usize = 1024 * 1024;
/// Class and member names past this are not real names.
const MAX_NAME_BYTES: usize = 512;

/// Payload bytes after the tag byte, per `CONSTANT_*` tag (JVMS 4.4).
/// `CONSTANT_Utf8` (1) is length-prefixed instead.
fn fixed_size(tag: u8) -> Option<usize> {
    Some(match tag {
        3 | 4 => 4,   // Integer, Float
        5 | 6 => 8,   // Long, Double
        7 | 8 => 2,   // Class, String
        9..=12 => 4,  // Field/Method/InterfaceMethodref, NameAndType
        15 => 3,      // MethodHandle
        16 => 2,      // MethodType
        17 | 18 => 4, // Dynamic, InvokeDynamic
        19 | 20 => 2, // Module, Package
        _ => return None,
    })
}

/// Java's modified UTF-8: NUL is `C0 80` and astral characters are
/// surrogate pairs. Anything else undecodable becomes U+FFFD.
pub fn decode_mutf8(raw: &[u8]) -> Cow<'_, str> {
    mutf8::decode_lossy(raw)
}

/// The parts of one class file's constant pool the hardcoded-text finder
/// acts on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassConstants {
    /// Values of the `CONSTANT_Utf8` entries a `CONSTANT_String` points
    /// at: the string literals written in the source, in pool order.
    pub literals: Vec<String>,
    /// `Owner.member` for every Field/Method/InterfaceMethodref, which
    /// tells what kind of class this is without decoding any bytecode.
    pub refs: BTreeSet<String>,
}

#[derive(Clone, Copy)]
enum Slot {
    Empty,
    Utf8 { start: usize, len: usize },
    Class(u16),
    NameAndType(u16),
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

/// The pool of `data`, or `None` for anything that is not a class file
/// read to the end of its pool: truncated data, another magic number, an
/// unknown tag. A misparsed pool yields confident nonsense, while a class
/// that is skipped merely goes unreported.
pub fn parse_constant_pool(data: &[u8]) -> Option<ClassConstants> {
    if data.len() < 10 || data[..4] != MAGIC {
        return None;
    }
    // 4..8 minor and major version (the pool format never changed), 8..10
    // constant_pool_count; valid indices are 1..count.
    let count = usize::from(u16_at(data, 8));
    let end = data.len();
    let mut pos = 10;
    let mut slots = vec![Slot::Empty; count.max(1)];
    let mut strings = Vec::new();
    let mut members = Vec::new();
    let mut index = 1;
    while index < count {
        let &tag = data.get(pos)?;
        pos += 1;
        if tag == 1 {
            if pos + 2 > end {
                return None;
            }
            let len = usize::from(u16_at(data, pos));
            pos += 2;
            if pos + len > end {
                return None;
            }
            slots[index] = Slot::Utf8 { start: pos, len };
            pos += len;
        } else {
            let size = fixed_size(tag)?;
            if pos + size > end {
                return None;
            }
            match tag {
                8 => strings.push(u16_at(data, pos)),
                7 => slots[index] = Slot::Class(u16_at(data, pos)),
                12 => slots[index] = Slot::NameAndType(u16_at(data, pos)),
                9..=11 => members.push((u16_at(data, pos), u16_at(data, pos + 2))),
                _ => {}
            }
            pos += size;
            // JVMS 4.4.5: a Long or Double takes two slots. Missing this
            // shifts every later index by one without failing.
            if matches!(tag, 5 | 6) {
                index += 1;
            }
        }
        index += 1;
    }
    // A hostile pool can point 65k String entries at one 64 KiB Utf8 entry:
    // each target is decoded once, the literal bytes are capped, and owner or
    // member names longer than any real one are not decoded at all.
    let utf8 = |at: u16, max: usize| match slots.get(usize::from(at)) {
        Some(&Slot::Utf8 { start, len }) if len <= max => {
            Some(decode_mutf8(&data[start..start + len]))
        }
        _ => None,
    };
    let mut taken = vec![false; slots.len()];
    let mut budget = MAX_LITERAL_BYTES;
    let mut literals = Vec::new();
    for at in strings {
        let Some(seen) = taken.get_mut(usize::from(at)) else {
            continue;
        };
        let Some(&Slot::Utf8 { len, .. }) = slots.get(usize::from(at)) else {
            continue;
        };
        if *seen || len > budget {
            continue;
        }
        *seen = true;
        budget -= len;
        literals.extend(utf8(at, len).map(Cow::into_owned));
    }
    let mut refs = BTreeSet::new();
    for (class, name_and_type) in members {
        let owner = match slots.get(usize::from(class)) {
            Some(&Slot::Class(name)) => utf8(name, MAX_NAME_BYTES),
            _ => None,
        };
        let member = match slots.get(usize::from(name_and_type)) {
            Some(&Slot::NameAndType(name)) => utf8(name, MAX_NAME_BYTES),
            _ => None,
        };
        if let (Some(owner), Some(member)) = (owner, member)
            && !owner.is_empty()
            && !member.is_empty()
        {
            let simple = owner.rsplit('/').next().unwrap_or(&owner);
            refs.insert(format!("{simple}.{member}"));
        }
    }
    Some(ClassConstants { literals, refs })
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! Class files built byte by byte: a synthesized pool is the only way
    //! to test what the parser promises without shipping compiled jars.

    pub fn utf8(text: &str) -> Vec<u8> {
        let raw = simd_cesu8::mutf8::encode(text);
        let mut out = vec![1];
        out.extend_from_slice(&u16::try_from(raw.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&raw);
        out
    }

    pub fn string(utf8_index: u16) -> Vec<u8> {
        let mut out = vec![8];
        out.extend_from_slice(&utf8_index.to_be_bytes());
        out
    }

    pub fn class_entry(utf8_index: u16) -> Vec<u8> {
        let mut out = vec![7];
        out.extend_from_slice(&utf8_index.to_be_bytes());
        out
    }

    pub fn name_and_type(name_index: u16) -> Vec<u8> {
        let mut out = vec![12];
        out.extend_from_slice(&name_index.to_be_bytes());
        out.extend_from_slice(&name_index.to_be_bytes());
        out
    }

    pub fn methodref(class_index: u16, nat_index: u16) -> Vec<u8> {
        let mut out = vec![10];
        out.extend_from_slice(&class_index.to_be_bytes());
        out.extend_from_slice(&nat_index.to_be_bytes());
        out
    }

    pub fn long(value: i64) -> Vec<u8> {
        let mut out = vec![5];
        out.extend_from_slice(&value.to_be_bytes());
        out
    }

    /// A class file whose pool holds `entries`. `tail` stands in for
    /// access_flags onward, which the parser must never read.
    pub fn class_file(entries: &[Vec<u8>], tail: &[u8]) -> Vec<u8> {
        let count: u16 = 1 + entries
            .iter()
            .map(|entry| if matches!(entry[0], 5 | 6) { 2 } else { 1 })
            .sum::<u16>();
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 65];
        out.extend_from_slice(&count.to_be_bytes());
        for entry in entries {
            out.extend_from_slice(entry);
        }
        out.extend_from_slice(tail);
        out
    }

    /// A class file whose only string literals are `literals`.
    pub fn literal_class(literals: &[&str]) -> Vec<u8> {
        let mut entries = Vec::new();
        for text in literals {
            entries.push(utf8(text));
            entries.push(string(u16::try_from(entries.len()).unwrap()));
        }
        class_file(&entries, &[0x00, 0x21])
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    /// A Utf8 entry is a literal only when a CONSTANT_String points at it:
    /// method names, field names and descriptors live in the same pool.
    #[test]
    fn only_string_constants_become_literals() {
        let parsed = parse_constant_pool(&class_file(
            &[
                utf8("a real literal"),
                utf8("getDisplayName"),
                utf8("()Ljava/lang/String;"),
                string(1),
            ],
            &[0x00, 0x21],
        ))
        .unwrap();
        assert_eq!(parsed.literals, ["a real literal"]);
    }

    /// Miscounting a Long's two slots does not fail: it silently resolves
    /// literals to the wrong Utf8 entries.
    #[test]
    fn long_constant_consumes_two_pool_slots() {
        let parsed = parse_constant_pool(&class_file(
            &[long(1234), utf8("after the long"), string(3)],
            &[0x00, 0x21],
        ))
        .unwrap();
        assert_eq!(parsed.literals, ["after the long"]);
    }

    #[test]
    fn member_refs_resolve_to_owner_dot_member() {
        let parsed = parse_constant_pool(&class_file(
            &[
                utf8("net/minecraft/network/chat/Component"),
                class_entry(1),
                utf8("literal"),
                name_and_type(3),
                methodref(2, 4),
            ],
            &[0x00, 0x21],
        ))
        .unwrap();
        assert!(parsed.refs.contains("Component.literal"));
    }

    #[test]
    fn parser_stops_before_access_flags() {
        let parsed =
            parse_constant_pool(&class_file(&[utf8("hello there"), string(1)], &[0xFF; 64]))
                .unwrap();
        assert_eq!(parsed.literals, ["hello there"]);
    }

    #[test]
    fn unparseable_input_returns_none() {
        let header = |count: u16| {
            let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 65];
            out.extend_from_slice(&count.to_be_bytes());
            out
        };
        let mut bad_magic = b"PK\x03\x04".to_vec();
        bad_magic.extend([0; 32]);
        let mut unknown_tag = header(2);
        unknown_tag.extend([99, 0, 0]);
        for (label, data) in [
            ("empty", Vec::new()),
            ("bad magic", bad_magic),
            ("truncated pool", header(40)),
            ("unknown tag", unknown_tag),
        ] {
            assert_eq!(parse_constant_pool(&data), None, "{label}");
        }
    }

    #[test]
    fn modified_utf8_null_is_decoded() {
        assert_eq!(decode_mutf8(b"a\xc0\x80b"), "a\0b");
        assert_eq!(decode_mutf8("책".as_bytes()), "책");
        // Astral characters arrive as surrogate pairs.
        assert_eq!(decode_mutf8(&simd_cesu8::mutf8::encode("📖")), "📖");
    }

    /// 65,533 String entries all naming one 64 KiB Utf8 entry would expand
    /// to 4 GiB of literals; the parser decodes it once.
    fn pathological() -> Vec<u8> {
        let page = format!(r#"{{"text":"{}"}}"#, "word ".repeat(13_000));
        let mut entries = vec![utf8(&page)];
        entries.extend(std::iter::repeat_n(string(1), 65_533));
        class_file(&entries, &[0x00, 0x21])
    }

    #[test]
    fn repeated_string_entries_decode_once() {
        let started = std::time::Instant::now();
        let parsed = parse_constant_pool(&pathological()).unwrap();
        assert_eq!(parsed.literals.len(), 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
}
