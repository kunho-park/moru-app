//! Anvil region files: a table of 1,024 chunk locations, a table of their
//! timestamps, then one compressed record per chunk in 4 KiB sectors. Only a
//! translated chunk's record is written; every other byte stays.
//! https://minecraft.wiki/w/Region_file_format

use std::borrow::Cow;
use std::io::{self, Read, Write};

use flate2::{
    Compression,
    bufread::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};
use xxhash_rust::xxh32::xxh32;

use super::nbt;

const SECTOR: usize = 4096;
const HEADER: usize = 2 * SECTOR;
/// A location holds its size in one byte.
const MAX_SECTORS: usize = 255;
const MAX_OFFSET: usize = 0xFF_FFFF;
/// More than any chunk the game writes; it keeps a broken one from filling memory.
const MAX_NBT: usize = 128 * 1024 * 1024;
/// Set in the compression byte when the data is in the chunk's own `.mcc` file.
const EXTERNAL: u8 = 0x80;
const LZ4: u8 = 4;

/// Where one chunk's record lies.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    pub index: usize,
    sector: usize,
    sectors: usize,
}

/// Why a chunk's data can't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Unread {
    Damaged,
    Compression(u8),
}

pub(super) struct Record<'a> {
    pub compression: u8,
    pub external: bool,
    data: &'a [u8],
}

/// The chunks a region file holds. A file shorter than its tables, as the
/// game leaves behind for a region it never filled, has none.
pub(super) fn slots(file: &[u8]) -> Vec<Slot> {
    if file.len() < HEADER {
        return Vec::new();
    }
    file[..SECTOR]
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let entry = u32::from_be_bytes(*entry) as usize;
            (entry != 0).then_some(Slot {
                index,
                sector: entry >> 8,
                sectors: entry & 0xFF,
            })
        })
        .collect()
}

/// `(x, z)` of the chunk in `slot` of the region at `region`.
pub(super) fn chunk_at((x, z): (i64, i64), slot: usize) -> (i64, i64) {
    (x * 32 + (slot % 32) as i64, z * 32 + (slot / 32) as i64)
}

/// The region a file name puts its chunks in: `r.-1.2.mca`.
pub(super) fn region_at(name: &str) -> Option<(i64, i64)> {
    let mut parts = name.strip_prefix("r.")?.strip_suffix(".mca")?.split('.');
    let at = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(at)
}

/// The file beside the region that holds an external chunk.
pub(super) fn external_name(region: (i64, i64), slot: usize) -> String {
    let (x, z) = chunk_at(region, slot);
    format!("c.{x}.{z}.mcc")
}

impl Slot {
    pub fn record(self, file: &[u8]) -> Result<Record<'_>, Unread> {
        let start = self.sector * SECTOR;
        let head = file.get(start..start + 5).ok_or(Unread::Damaged)?;
        let length = u32::from_be_bytes(head[..4].try_into().expect("four bytes")) as usize;
        if self.sector < 2 || length == 0 || length + 4 > self.sectors * SECTOR {
            return Err(Unread::Damaged);
        }
        Ok(Record {
            compression: head[4] & !EXTERNAL,
            external: head[4] & EXTERNAL != 0,
            data: file
                .get(start + 5..start + 4 + length)
                .ok_or(Unread::Damaged)?,
        })
    }

    fn overlaps(self, other: Slot) -> bool {
        self.index != other.index
            && self.sector < other.sector + other.sectors
            && other.sector < self.sector + self.sectors
    }
}

impl<'a> Record<'a> {
    /// Whether the chunk is one of Java 1.18 or later, as far as its first
    /// bytes tell: before, there was a `Level` around all of it, and its
    /// entities could be in there, too.
    pub fn is_bare(&self) -> bool {
        const HEAD: usize = 512;
        let mut head = [0; HEAD];
        !self.external
            && self.compression == 2
            && ZlibDecoder::new(self.data).read_exact(&mut head).is_ok()
            && nbt::first_names(&head).any(|name| matches!(name, b"Status" | b"xPos"))
    }

    /// The chunk's NBT, into `buffer` when it has to be inflated.
    pub fn nbt<'b>(&self, buffer: &'b mut Vec<u8>) -> Result<&'b [u8], Unread>
    where
        'a: 'b,
    {
        inflate(self.compression, self.data, buffer)
    }
}

pub(super) fn inflate<'b>(
    compression: u8,
    data: &'b [u8],
    buffer: &'b mut Vec<u8>,
) -> Result<&'b [u8], Unread> {
    buffer.clear();
    let read = match compression {
        1 => bounded(GzDecoder::new(data), buffer),
        2 => bounded(ZlibDecoder::new(data), buffer),
        3 => return Ok(data),
        LZ4 => read_lz4(data, buffer),
        other => return Err(Unread::Compression(other)),
    };
    read.map_err(|_| Unread::Damaged)?;
    Ok(buffer)
}

pub(super) fn deflate(compression: u8, nbt: &[u8]) -> io::Result<Cow<'_, [u8]>> {
    Ok(match compression {
        1 => {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(nbt)?;
            Cow::Owned(encoder.finish()?)
        }
        2 => {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(nbt)?;
            Cow::Owned(encoder.finish()?)
        }
        3 => Cow::Borrowed(nbt),
        LZ4 => Cow::Owned(write_lz4(nbt)),
        _ => return Err(io::Error::other("unknown chunk compression")),
    })
}

/// Put `data`, compressed as the record was, in `slot`'s place. It stays where
/// it was while it fits its own sectors, and otherwise goes to the end of the
/// file. The answer is what the chunk's `.mcc` file has to hold when the
/// record can't.
pub(super) fn replace(
    file: &mut Vec<u8>,
    slot: Slot,
    compression: u8,
    data: Cow<'_, [u8]>,
) -> io::Result<Option<Vec<u8>>> {
    let needed = (data.len() + 5).div_ceil(SECTOR);
    let external = needed > MAX_SECTORS;
    let mut record = Vec::with_capacity(5 + if external { 0 } else { data.len() });
    let length = if external { 1 } else { data.len() + 1 };
    record.extend_from_slice(
        &u32::try_from(length)
            .expect("a record's length")
            .to_be_bytes(),
    );
    record.push(if external {
        compression | EXTERNAL
    } else {
        compression
    });
    if !external {
        record.extend_from_slice(&data);
    }
    let sectors = record.len().div_ceil(SECTOR);
    let shared = slots(file).into_iter().any(|other| slot.overlaps(other));
    let sector = if sectors <= slot.sectors && !shared {
        slot.sector
    } else {
        let end = file.len().div_ceil(SECTOR);
        if end > MAX_OFFSET {
            return Err(io::Error::other("the region file has no room left"));
        }
        let entry = u32::try_from((end << 8) | sectors).expect("24-bit offset and 8-bit size");
        file[slot.index * 4..slot.index * 4 + 4].copy_from_slice(&entry.to_be_bytes());
        end
    };
    let start = sector * SECTOR;
    if file.len() < start + sectors * SECTOR {
        file.resize(start + sectors * SECTOR, 0);
    }
    file[start..start + record.len()].copy_from_slice(&record);
    Ok(external.then(|| data.into_owned()))
}

pub(super) fn bounded(mut reader: impl Read, output: &mut Vec<u8>) -> io::Result<()> {
    (&mut reader).take(MAX_NBT as u64 + 1).read_to_end(output)?;
    if output.len() > MAX_NBT {
        return Err(io::Error::other("the NBT is too large"));
    }
    Ok(())
}

// lz4-java's block stream, which the game writes when a server asks for LZ4:
// every block has a header with its sizes and a checksum of its text.
// https://github.com/lz4/lz4-java/blob/master/src/java/net/jpountz/lz4/LZ4BlockOutputStream.java
const BLOCK_MAGIC: &[u8; 8] = b"LZ4Block";
const BLOCK_HEADER: usize = 21;
const BLOCK: usize = 1 << 16;
/// `log2(BLOCK) - 10`, which the reader only uses to size its buffer.
const BLOCK_LEVEL: u8 = 6;
const RAW_BLOCK: u8 = 0x10;
const LZ4_BLOCK: u8 = 0x20;

fn checksum(block: &[u8]) -> u32 {
    xxh32(block, 0x9747_b28c) & 0x0FFF_FFFF
}

fn read_lz4(mut data: &[u8], output: &mut Vec<u8>) -> io::Result<()> {
    let bad = || io::Error::other("a damaged LZ4 block");
    loop {
        let (header, rest) = data.split_at_checked(BLOCK_HEADER).ok_or_else(bad)?;
        let word =
            |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes"));
        let (packed, length, sum) = (word(9) as usize, word(13) as usize, word(17));
        if &header[..8] != BLOCK_MAGIC || length > MAX_NBT - output.len() {
            return Err(bad());
        }
        if length == 0 {
            return Ok(());
        }
        let (block, rest) = rest.split_at_checked(packed).ok_or_else(bad)?;
        let start = output.len();
        match header[8] & 0xF0 {
            RAW_BLOCK if packed == length => output.extend_from_slice(block),
            LZ4_BLOCK => {
                output.resize(start + length, 0);
                let written = lz4_flex::block::decompress_into(block, &mut output[start..])
                    .map_err(io::Error::other)?;
                if written != length {
                    return Err(bad());
                }
            }
            _ => return Err(bad()),
        }
        if checksum(&output[start..]) != sum {
            return Err(bad());
        }
        data = rest;
    }
}

fn write_lz4(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() / 2 + BLOCK_HEADER);
    let header = |output: &mut Vec<u8>, method: u8, packed: usize, block: &[u8]| {
        output.extend_from_slice(BLOCK_MAGIC);
        output.push(method | BLOCK_LEVEL);
        for word in [packed as u32, block.len() as u32] {
            output.extend_from_slice(&word.to_le_bytes());
        }
        let sum = if block.is_empty() { 0 } else { checksum(block) };
        output.extend_from_slice(&sum.to_le_bytes());
    };
    for block in data.chunks(BLOCK) {
        let packed = lz4_flex::block::compress(block);
        if packed.len() < block.len() {
            header(&mut output, LZ4_BLOCK, packed.len(), block);
            output.extend_from_slice(&packed);
        } else {
            header(&mut output, RAW_BLOCK, block.len(), block);
            output.extend_from_slice(block);
        }
    }
    header(&mut output, RAW_BLOCK, 0, &[]);
    output
}
