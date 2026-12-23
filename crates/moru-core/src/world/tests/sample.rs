//! Saves written by hand for the tests: NBT from SNBT, region files, zips.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};

use crate::archive::{NewMember, write_zip};
use crate::world::nbt::{self, Tag};

pub const SECTOR: usize = 4096;

/// Named-root NBT for an SNBT compound.
pub fn nbt(snbt: &str) -> Vec<u8> {
    let mut reader = Snbt { rest: snbt.trim() };
    let (ty, payload) = reader.value();
    assert_eq!(ty, 10, "a root is a compound");
    assert!(reader.rest.trim().is_empty(), "left over: {}", reader.rest);
    [&[10, 0, 0], payload.as_slice()].concat()
}

struct Snbt<'a> {
    rest: &'a str,
}

impl Snbt<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        match self.rest.strip_prefix(c) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn string(&mut self) -> String {
        self.space();
        let mut chars = self.rest.char_indices();
        let quote = match chars.next() {
            Some((_, c @ ('"' | '\''))) => c,
            _ => {
                let end = self
                    .rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "_-.+".contains(c)))
                    .unwrap_or(self.rest.len());
                let (word, rest) = self.rest.split_at(end);
                self.rest = rest;
                return word.to_owned();
            }
        };
        let mut text = String::new();
        while let Some((at, c)) = chars.next() {
            if c == quote {
                self.rest = &self.rest[at + 1..];
                return text;
            }
            text.push(if c == '\\' {
                match chars.next().expect("an escaped character").1 {
                    'n' => '\n',
                    c => c,
                }
            } else {
                c
            });
        }
        panic!("an unterminated string: {}", self.rest);
    }

    fn value(&mut self) -> (u8, Vec<u8>) {
        self.space();
        if self.eat('{') {
            let mut body = Vec::new();
            while !self.eat('}') {
                let key = self.string();
                assert!(self.eat(':'), "no colon after {key}: {}", self.rest);
                let (ty, payload) = self.value();
                body.push(ty);
                body.extend(nbt::encoded_string(&key).unwrap());
                body.extend(payload);
                self.eat(',');
            }
            body.push(0);
            return (10, body);
        }
        if self.eat('[') {
            for (mark, ty) in [("B;", 7), ("I;", 11), ("L;", 12)] {
                if let Some(rest) = self.rest.strip_prefix(mark) {
                    self.rest = rest;
                    let mut items = Vec::new();
                    while !self.eat(']') {
                        items.push(self.value().1);
                        self.eat(',');
                    }
                    let mut body = (items.len() as i32).to_be_bytes().to_vec();
                    body.extend(items.concat());
                    return (ty, body);
                }
            }
            let mut items = Vec::new();
            while !self.eat(']') {
                items.push(self.value());
                self.eat(',');
            }
            let same = items.windows(2).all(|pair| pair[0].0 == pair[1].0);
            let ty = if same {
                items.first().map_or(0, |item| item.0)
            } else {
                10
            };
            let mut body = vec![ty];
            body.extend((items.len() as i32).to_be_bytes());
            for (own, payload) in items {
                if same || own == 10 {
                    body.extend(payload);
                } else {
                    // How a list of mixed values is stored since 1.21.5.
                    body.extend([own, 0, 0]);
                    body.extend(payload);
                    body.push(0);
                }
            }
            return (9, body);
        }
        if self.rest.starts_with(['"', '\'']) {
            let text = self.string();
            return (8, nbt::encoded_string(&text).unwrap());
        }
        let word = self.string();
        if let "true" | "false" = word.as_str() {
            return (1, vec![u8::from(word == "true")]);
        }
        let number = &word[..word.len().saturating_sub(1)];
        match word.chars().last().expect("a value") {
            'b' => (1, number.parse::<i8>().unwrap().to_be_bytes().to_vec()),
            's' => (2, number.parse::<i16>().unwrap().to_be_bytes().to_vec()),
            'L' => (4, number.parse::<i64>().unwrap().to_be_bytes().to_vec()),
            'f' => (5, number.parse::<f32>().unwrap().to_be_bytes().to_vec()),
            'd' => (6, number.parse::<f64>().unwrap().to_be_bytes().to_vec()),
            _ => (3, word.parse::<i32>().unwrap().to_be_bytes().to_vec()),
        }
    }
}

pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// A region file; the bytes between records and in the timestamps are ones
/// no writer would make, to tell when they were touched.
pub fn anvil(chunks: &[(usize, u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 2 * SECTOR];
    out[SECTOR..].fill(0xD5);
    for (slot, compression, chunk) in chunks {
        let payload = match compression {
            1 => gzip(chunk),
            2 => zlib(chunk),
            4 => crate::world::region::deflate(4, chunk)
                .unwrap()
                .into_owned(),
            _ => chunk.clone(),
        };
        let sector = out.len() / SECTOR;
        let allocated = (5 + payload.len()).div_ceil(SECTOR);
        let entry = u32::try_from((sector << 8) | allocated).unwrap();
        out[slot * 4..slot * 4 + 4].copy_from_slice(&entry.to_be_bytes());
        out.extend_from_slice(&u32::try_from(payload.len() + 1).unwrap().to_be_bytes());
        out.push(*compression);
        out.extend_from_slice(&payload);
        out.resize((sector + allocated) * SECTOR, 0xEE);
    }
    out
}

/// The sectors a chunk's record lies in.
pub fn sectors(data: &[u8], slot: usize) -> &[u8] {
    let entry = u32::from_be_bytes(data[slot * 4..slot * 4 + 4].try_into().unwrap());
    let start = (entry >> 8) as usize * SECTOR;
    &data[start..start + (entry & 255) as usize * SECTOR]
}

/// A chunk's NBT, as SNBT.
pub fn chunk_text(data: &[u8], slot: usize) -> String {
    let slot = crate::world::region::slots(data)
        .into_iter()
        .find(|found| found.index == slot)
        .expect("the chunk");
    let mut buffer = Vec::new();
    text(slot.record(data).unwrap().nbt(&mut buffer).unwrap())
}

pub fn gzipped_text(data: &[u8]) -> String {
    let mut nbt = Vec::new();
    flate2::read::GzDecoder::new(data)
        .read_to_end(&mut nbt)
        .unwrap();
    text(&nbt)
}

/// NBT as SNBT, numbers left out: what a test looks for in it is text.
pub fn text(nbt: &[u8]) -> String {
    fn write(tag: Tag<'_>, out: &mut String) {
        match tag.ty {
            8 => out.push_str(&format!("{:?}", tag.string().unwrap())),
            9 => {
                out.push('[');
                for (index, item) in tag.list().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write(item.unwrapped(), out);
                }
                out.push(']');
            }
            10 => {
                out.push('{');
                for (index, (key, value)) in tag.compound().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str(std::str::from_utf8(key).unwrap());
                    out.push(':');
                    write(value, out);
                }
                out.push('}');
            }
            _ => out.push('#'),
        }
    }
    let mut out = String::new();
    write(Tag::root(nbt).unwrap(), &mut out);
    out
}

pub struct World {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub out: PathBuf,
}

impl World {
    pub fn new(version: i32, release: &str, data: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let world = World {
            root: base.join("Old Castle"),
            out: base.join("out"),
            _dir: dir,
        };
        fs::create_dir(&world.root).unwrap();
        fs::create_dir(&world.out).unwrap();
        world.file("session.lock", "☃".as_bytes());
        world.data(
            "level.dat",
            &format!(
                "{{Data:{{version:19133,DataVersion:{version},\
                 Version:{{Id:{version},Name:\"{release}\",Snapshot:0b}}{data}}}}}"
            ),
        );
        world
    }

    pub fn file(&self, path: &str, contents: impl AsRef<[u8]>) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, contents).unwrap();
    }

    pub fn data(&self, path: &str, snbt: &str) {
        self.file(path, gzip(&nbt(snbt)));
    }

    /// Chunks as `(slot, compression, SNBT)`.
    pub fn region(&self, path: &str, chunks: &[(usize, u8, &str)]) {
        let chunks: Vec<_> = chunks
            .iter()
            .map(|(slot, compression, snbt)| (*slot, *compression, nbt(snbt)))
            .collect();
        self.file(path, anvil(&chunks));
    }

    pub fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.root.join(path)).unwrap()
    }
}

pub fn zipped(members: &[(&str, &[u8])]) -> Vec<u8> {
    let members: Vec<_> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data,
            deflate: !name.ends_with(".png"),
        })
        .collect();
    write_zip(&members).unwrap()
}

/// Every file below `root`, by its path.
pub fn files_below(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, folder: &Path, found: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                found.push((name.replace('\\', "/"), fs::read(&path).unwrap()));
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}
