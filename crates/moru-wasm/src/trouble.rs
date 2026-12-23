//! Why a map can't be translated, told apart as far as a page has different
//! things to say about it.

use std::io::Read;

use moru_core::world::Storage;
use wasm_bindgen::JsValue;
use zip::{CompressionMethod, ZipArchive};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The map's file.
    NotAZip,
    Damaged,
    Encrypted,
    /// Its files are packed in a way moru can't unpack.
    Method,
    /// The browser can't read it any more, or never could.
    Unreadable,
    /// What is in it.
    NotAMap,
    Bedrock,
    Several,
    Old,
    TooLarge,
    /// The browser has no memory left for it.
    NoRoom,
    /// The translation.
    AnotherMap,
    Patch,
    NewerPatch,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::NotAZip => "not-a-zip",
            Kind::Damaged => "damaged",
            Kind::Encrypted => "encrypted",
            Kind::Method => "method",
            Kind::Unreadable => "unreadable",
            Kind::NotAMap => "not-a-map",
            Kind::Bedrock => "bedrock",
            Kind::Several => "several",
            Kind::Old => "old",
            Kind::TooLarge => "too-large",
            Kind::NoRoom => "no-room",
            Kind::AnotherMap => "another-map",
            Kind::Patch => "patch",
            Kind::NewerPatch => "newer-patch",
        }
    }
}

/// The error a page catches: its kind, and what moru says for a report.
#[derive(Debug)]
pub struct Trouble {
    pub kind: Kind,
    message: String,
}

impl Trouble {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Trouble {
            kind,
            message: message.into(),
        }
    }

    /// What moru says about a patch's file.
    pub fn with_patch(message: String) -> Self {
        let kind = match code(&message) {
            "patch-newer" => Kind::NewerPatch,
            _ => Kind::Patch,
        };
        Trouble { kind, message }
    }

    /// What moru says about the `map` it got.
    pub fn with_map(message: String, map: &dyn Storage) -> Self {
        let kind = match code(&message) {
            "patch-mismatch" => Kind::AnotherMap,
            "world-bedrock" => Kind::Bedrock,
            "world-several" => Kind::Several,
            "world-old" => Kind::Old,
            "world-limit" | "world-large" => Kind::TooLarge,
            "world-destination" => Kind::NoRoom,
            _ if message.ends_with("out of memory") => Kind::NoRoom,
            code => look(map).unwrap_or(match code {
                "world-invalid" => Kind::NotAMap,
                _ => Kind::Damaged,
            }),
        };
        Trouble { kind, message }
    }
}

fn code(message: &str) -> &str {
    message.split_once(':').map_or(message, |(code, _)| code)
}

/// What is wrong with the zip itself.
fn look(map: &dyn Storage) -> Option<Kind> {
    let Ok(mut zip) = ZipArchive::new(map.open().ok()?) else {
        let mut head = [0; 2];
        let read = map.open().and_then(|mut file| file.read_exact(&mut head));
        return Some(match read.is_ok() && head == *b"PK" {
            true => Kind::Damaged,
            false => Kind::NotAZip,
        });
    };
    let mut level = false;
    for index in 0..zip.len() {
        let Ok(member) = zip.by_index_raw(index) else {
            return Some(Kind::Damaged);
        };
        if member.encrypted() {
            return Some(Kind::Encrypted);
        }
        if !matches!(
            member.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Some(Kind::Method);
        }
        let name = member.name().unwrap_or_default();
        level |= name == "level.dat"
            || name
                .split_once('/')
                .is_some_and(|(_, file)| file == "level.dat");
    }
    // A world whose first file can't be read.
    level.then_some(Kind::Damaged)
}

impl From<Trouble> for JsValue {
    fn from(trouble: Trouble) -> Self {
        let error = js_sys::Error::new(&trouble.message);
        let _ = js_sys::Reflect::set(&error, &"kind".into(), &trouble.kind.as_str().into());
        error.into()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::sync::Arc;

    use moru_core::world::patch::fingerprint_of;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn packed(files: &[&str]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"no level and no region file").unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// `zip` with a field changed that both headers of its first file have.
    fn with_field(mut zip: Vec<u8>, local: usize, value: u16) -> Vec<u8> {
        let listed = zip.windows(4).position(|at| at == b"PK\x01\x02").unwrap();
        for at in [local, listed + local + 2] {
            zip[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        zip
    }

    fn kind(zip: Vec<u8>) -> Kind {
        let map: Arc<[u8]> = zip.into();
        let message = fingerprint_of(Arc::new(map.clone())).unwrap_err();
        Trouble::with_map(message, &map).kind
    }

    #[test]
    fn a_file_that_is_no_readable_map_is_named_for_what_it_is() {
        const FLAGS: usize = 6;
        const METHOD: usize = 8;
        const DEFLATE64: u16 = 9;
        let world = || packed(&["Ruins/level.dat", "Ruins/region/r.0.0.mca"]);
        assert_eq!(
            kind(b"Rar!\x1a\x07\x01\x00 and so on".to_vec()),
            Kind::NotAZip
        );
        assert_eq!(kind(Vec::new()), Kind::NotAZip);
        assert_eq!(kind(packed(&["readme.txt"])), Kind::NotAMap);
        assert_eq!(
            kind(packed(&["mods/a.jar", "saves/a/level.dat"])),
            Kind::NotAMap
        );
        assert_eq!(kind(packed(&["a/level.dat", "b/level.dat"])), Kind::Several);
        assert_eq!(kind(packed(&["level.dat", "db/CURRENT"])), Kind::Bedrock);
        assert_eq!(kind(world()), Kind::Damaged);
        // Half a download.
        assert_eq!(kind(world()[..100].to_vec()), Kind::Damaged);
        assert_eq!(kind(with_field(world(), FLAGS, 1)), Kind::Encrypted);
        assert_eq!(kind(with_field(world(), METHOD, DEFLATE64)), Kind::Method);
    }
}
