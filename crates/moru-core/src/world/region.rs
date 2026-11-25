//! Minecraft Anvil's two 4 KiB header sectors and inline chunk records.
//! https://minecraft.wiki/w/Region_file_format#Structure

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use flate2::{
    Compression,
    bufread::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};

const SECTOR: u64 = 4096;
const MAX_OFFSET: u64 = 0xFF_FFFF;
const SLOTS: usize = 1024;
pub(super) const MAX_NBT: usize = 16 * 1024 * 1024;
const INVALID: &str = "Invalid Minecraft Anvil region or chunk header.";

#[derive(Clone, Copy)]
pub(super) struct Slot {
    index: usize,
    sector: u64,
    sectors: u64,
}

impl Slot {
    pub fn index(self) -> usize {
        self.index
    }
}

pub(super) struct Region {
    slots: [u32; SLOTS],
    end: u64,
}

impl Region {
    pub fn read(file: &mut File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        if len < 2 * SECTOR || len % SECTOR != 0 || len / SECTOR > MAX_OFFSET + 255 {
            return Err(io::Error::other(INVALID));
        }
        file.rewind()?;
        let mut header = [0; SECTOR as usize];
        file.read_exact(&mut header)?;
        let slots = std::array::from_fn(|i| {
            u32::from_be_bytes(header[i * 4..i * 4 + 4].try_into().expect("location entry"))
        });
        let region = Self {
            slots,
            end: len / SECTOR,
        };
        let mut ranges = Vec::new();
        for slot in region.slots() {
            if slot.sectors == 0 || slot.sector < 2 || slot.sector + slot.sectors > region.end {
                return Err(io::Error::other(INVALID));
            }
            ranges.push((slot.sector, slot.sector + slot.sectors));
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(io::Error::other("Minecraft Anvil chunks overlap."));
        }
        Ok(region)
    }

    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        (0..SLOTS).filter_map(|index| self.slot(index))
    }

    pub fn slot(&self, index: usize) -> Option<Slot> {
        let entry = *self.slots.get(index)?;
        (entry != 0).then_some(Slot {
            index,
            sector: u64::from(entry >> 8),
            sectors: u64::from(entry & 0xFF),
        })
    }

    /// Write only this chunk's record. If it needs more sectors, append it and
    /// update its own location slot. Other chunks and the timestamp table stay
    /// byte-for-byte identical.
    pub fn write_chunk(
        &mut self,
        file: &mut File,
        slot: Slot,
        compression: u8,
        data: &[u8],
    ) -> io::Result<()> {
        let record = match compression {
            1 => {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data)?;
                std::borrow::Cow::Owned(encoder.finish()?)
            }
            2 => {
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data)?;
                std::borrow::Cow::Owned(encoder.finish()?)
            }
            3 => std::borrow::Cow::Borrowed(data),
            _ => return Err(io::Error::other("Unsupported Minecraft chunk compression.")),
        };
        let sectors = (record.len() as u64 + 5).div_ceil(SECTOR);
        if sectors > 255 {
            return Err(io::Error::other(
                "Translated chunk exceeds the Anvil inline chunk limit.",
            ));
        }
        let sector = if sectors <= slot.sectors {
            slot.sector
        } else {
            self.end
        };
        if sector > MAX_OFFSET {
            return Err(io::Error::other(
                "Minecraft Anvil region cannot hold the translated chunk.",
            ));
        }
        file.seek(SeekFrom::Start(sector * SECTOR))?;
        let len = u32::try_from(record.len() + 1).expect("inline record size");
        file.write_all(&len.to_be_bytes())?;
        file.write_all(&[compression])?;
        file.write_all(&record)?;
        if sector != slot.sector {
            self.end += sectors;
            file.set_len(self.end * SECTOR)?;
            file.seek(SeekFrom::Start(slot.index as u64 * 4))?;
            let entry =
                u32::try_from((sector << 8) | sectors).expect("24-bit offset and 8-bit size");
            file.write_all(&entry.to_be_bytes())?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Buffers {
    record: Vec<u8>,
    inflated: Vec<u8>,
}

pub(super) enum Chunk<'a> {
    Nbt { compression: u8, bytes: &'a [u8] },
    Unsupported { compression: u8, external: bool },
}

impl Buffers {
    pub fn read_chunk(&mut self, file: &mut File, slot: Slot) -> io::Result<Chunk<'_>> {
        file.seek(SeekFrom::Start(slot.sector * SECTOR))?;
        let mut header = [0; 5];
        file.read_exact(&mut header)?;
        let length = u32::from_be_bytes(header[..4].try_into().expect("chunk length"));
        if length == 0 || u64::from(length) + 4 > slot.sectors * SECTOR {
            return Err(io::Error::other(INVALID));
        }
        let compression = header[4] & 0x7F;
        let external = header[4] & 0x80 != 0;
        if external || !(1..=3).contains(&compression) {
            return Ok(Chunk::Unsupported {
                compression,
                external,
            });
        }
        self.record.resize((length - 1) as usize, 0);
        file.read_exact(&mut self.record)?;
        self.inflated.clear();
        let bytes = match compression {
            1 => {
                let mut decoder = GzDecoder::new(self.record.as_slice());
                bounded(&mut decoder, &mut self.inflated)?;
                if !decoder.get_ref().is_empty() {
                    return Err(io::Error::other(INVALID));
                }
                &self.inflated
            }
            2 => {
                let mut decoder = ZlibDecoder::new(self.record.as_slice());
                bounded(&mut decoder, &mut self.inflated)?;
                if !decoder.get_ref().is_empty() {
                    return Err(io::Error::other(INVALID));
                }
                &self.inflated
            }
            _ => &self.record,
        };
        Ok(Chunk::Nbt { compression, bytes })
    }
}

pub(super) fn bounded(mut reader: impl Read, output: &mut Vec<u8>) -> io::Result<()> {
    (&mut reader).take(MAX_NBT as u64 + 1).read_to_end(output)?;
    if output.len() > MAX_NBT {
        return Err(io::Error::other("Inflated Java NBT exceeds 16 MiB."));
    }
    Ok(())
}
