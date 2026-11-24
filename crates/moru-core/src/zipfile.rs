//! Python's `zipfile` as the scanner uses it: reading jars and resource
//! packs, extracting members, and writing the export archives.
//!
//! Reading follows CPython 3.13 `zipfile` so a jar is accepted, rejected
//! and named exactly as v1 sees it: the end-of-central-directory search
//! (comment and prepended-data aware), ZIP64 records, CP437/UTF-8 names,
//! the Info-ZIP Unicode path field, the local-header name check, the
//! overlapped-entry check and the CRC check. Errors carry the Python
//! exception family because v1's scanner catches some families and not
//! others ([`ZipError`]).

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

/// The Python exception a zipfile operation raised, by the family v1's
/// handlers distinguish.
#[derive(Debug)]
pub enum ZipError {
    /// `zipfile.BadZipFile`.
    BadZip(String),
    /// `OSError`.
    Io(io::Error),
    /// `KeyError` from `getinfo`.
    Key(String),
    /// A `ValueError` (`UnicodeDecodeError` on a name flagged UTF-8).
    Value(String),
    /// Exceptions no v1 handler catches (encryption, unsupported
    /// compression, truncated or corrupt deflate data): the scan fails.
    Fatal(String),
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZipError::BadZip(message) | ZipError::Value(message) | ZipError::Fatal(message) => {
                f.write_str(message)
            }
            ZipError::Io(error) => write!(f, "{error}"),
            ZipError::Key(name) => write!(f, "There is no item named {name:?} in the archive"),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<io::Error> for ZipError {
    fn from(error: io::Error) -> Self {
        ZipError::Io(error)
    }
}

fn bad(message: impl Into<String>) -> ZipError {
    ZipError::BadZip(message.into())
}

const END_SIG: &[u8; 4] = b"PK\x05\x06";
const END64_LOCATOR_SIG: &[u8; 4] = b"PK\x06\x07";
const END64_SIG: &[u8; 4] = b"PK\x06\x06";
const CENTRAL_SIG: &[u8; 4] = b"PK\x01\x02";
const LOCAL_SIG: &[u8; 4] = b"PK\x03\x04";
const END_SIZE: usize = 22;
const END64_LOCATOR_SIZE: usize = 20;
const END64_SIZE: usize = 56;
const CENTRAL_SIZE: usize = 46;
const LOCAL_SIZE: usize = 30;
const MAX_COMMENT: usize = (1 << 16) - 1;
const MAX_EXTRACT_VERSION: u8 = 63;
const FLAG_ENCRYPTED: u16 = 0x1;
const FLAG_COMPRESSED_PATCH: u16 = 0x20;
const FLAG_STRONG_ENCRYPTION: u16 = 0x40;
const FLAG_UTF8: u16 = 0x800;
pub const STORED: u16 = 0;
pub const DEFLATED: u16 = 8;

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"))
}

/// One central-directory record (`zipfile.ZipInfo`).
#[derive(Debug, Clone)]
pub struct ZipInfo {
    /// The name as `namelist()` reports it.
    pub filename: String,
    orig_filename: String,
    flag_bits: u16,
    pub compress_type: u16,
    crc: u32,
    compress_size: u64,
    file_size: u64,
    header_offset: u64,
    end_offset: u64,
}

impl ZipInfo {
    /// `ZipInfo.is_dir()`.
    pub fn is_dir(&self) -> bool {
        self.filename.ends_with('/')
    }
}

/// An open archive (`zipfile.ZipFile(path)`), held in memory.
pub struct ZipFile {
    data: Vec<u8>,
    infos: Vec<ZipInfo>,
}

/// `_sanitize_filename` on POSIX: cut at the first NUL.
fn sanitize(name: &str) -> String {
    name.split('\0').next().unwrap_or("").to_owned()
}

/// CP437 bytes 0x80..=0xFF.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";

fn decode_cp437(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| {
            if b < 0x80 {
                char::from(b)
            } else {
                CP437_HIGH
                    .chars()
                    .nth(usize::from(b - 0x80))
                    .expect("128 high glyphs")
            }
        })
        .collect()
}

fn decode_name(bytes: &[u8], flags: u16) -> Result<String, ZipError> {
    if flags & FLAG_UTF8 != 0 {
        String::from_utf8(bytes.to_vec())
            .map_err(|error| ZipError::Value(format!("'utf-8' codec can't decode bytes: {error}")))
    } else {
        Ok(decode_cp437(bytes))
    }
}

struct EndRecord {
    size_cd: u64,
    offset_cd: u64,
    location: u64,
}

/// `_EndRecData`: the end-of-central-directory record, or None.
fn end_record(data: &[u8]) -> Result<Option<EndRecord>, ZipError> {
    let filesize = data.len();
    if filesize < END_SIZE {
        return Ok(None);
    }
    let tail = &data[filesize - END_SIZE..];
    if &tail[..4] == END_SIG && tail[END_SIZE - 2..] == [0, 0] {
        return end_record64(data, filesize - END_SIZE, tail).map(Some);
    }
    let max_comment_start = filesize.saturating_sub(MAX_COMMENT + END_SIZE);
    let window = &data[max_comment_start..];
    let Some(start) = window.windows(4).rposition(|w| w == END_SIG) else {
        return Ok(None);
    };
    let record = &window[start..];
    if record.len() < END_SIZE {
        return Ok(None);
    }
    end_record64(data, max_comment_start + start, &record[..END_SIZE]).map(Some)
}

/// `_EndRecData64`: let a ZIP64 record override the plain one.
fn end_record64(data: &[u8], location: usize, record: &[u8]) -> Result<EndRecord, ZipError> {
    let plain = EndRecord {
        size_cd: u64::from(u32_at(record, 12)),
        offset_cd: u64::from(u32_at(record, 16)),
        location: location as u64,
    };
    let Some(locator_at) = location.checked_sub(END64_LOCATOR_SIZE) else {
        return Ok(plain);
    };
    let locator = &data[locator_at..locator_at + END64_LOCATOR_SIZE];
    if &locator[..4] != END64_LOCATOR_SIG {
        return Ok(plain);
    }
    let diskno = u32_at(locator, 4);
    let reloff = u64_at(locator, 8);
    let disks = u32_at(locator, 16);
    if diskno != 0 || disks > 1 {
        return Err(bad("zipfiles that span multiple disks are not supported"));
    }
    let offset = locator_at as i128 - END64_SIZE as i128;
    if i128::from(reloff) > offset {
        return Err(bad("Corrupt zip64 end of central directory locator"));
    }
    let offset = offset as u64;
    let read64 = |at: u64| -> Result<&[u8], ZipError> {
        let at = at as usize;
        data.get(at..at + END64_SIZE)
            .ok_or_else(|| ZipError::Io(io::Error::other("Unknown I/O error")))
    };
    let mut extrasz = offset - reloff;
    let mut record64 = read64(reloff)?;
    if &record64[..4] != END64_SIG && reloff != offset {
        extrasz = 0;
        record64 = read64(offset)?;
    }
    if &record64[..4] != END64_SIG {
        return Err(bad("Zip64 end of central directory record not found"));
    }
    let sz = u64_at(record64, 4);
    let dirsize = u64_at(record64, 40);
    let diroffset = u64_at(record64, 48);
    if diroffset.wrapping_add(dirsize) != reloff
        || sz.wrapping_add(12) != END64_SIZE as u64 + extrasz
    {
        return Err(bad("Corrupt zip64 end of central directory record"));
    }
    Ok(EndRecord {
        size_cd: dirsize,
        offset_cd: diroffset,
        location: offset - extrasz,
    })
}

impl ZipFile {
    /// `zipfile.ZipFile(path, "r")`.
    pub fn open(path: &Path) -> Result<ZipFile, ZipError> {
        ZipFile::from_bytes(fs::read(path)?)
    }

    /// `_RealGetContents` over in-memory bytes.
    pub fn from_bytes(data: Vec<u8>) -> Result<ZipFile, ZipError> {
        let end = end_record(&data)?.ok_or_else(|| bad("File is not a zip file"))?;
        let concat = i128::from(end.location) - i128::from(end.size_cd) - i128::from(end.offset_cd);
        let start_dir = i128::from(end.offset_cd) + concat;
        if start_dir < 0 {
            return Err(bad("Bad offset for central directory"));
        }
        let start_dir = start_dir as usize;
        let cd_end = start_dir
            .saturating_add(end.size_cd as usize)
            .min(data.len());
        let directory = data.get(start_dir..cd_end).unwrap_or(&[]);
        let mut infos = Vec::new();
        let mut pos = 0usize;
        let mut total = 0u64;
        let take = |pos: &mut usize, n: usize| -> &[u8] {
            let start = (*pos).min(directory.len());
            let stop = start.saturating_add(n).min(directory.len());
            *pos = start + n;
            &directory[start..stop]
        };
        while total < end.size_cd {
            let header = take(&mut pos, CENTRAL_SIZE);
            if header.len() != CENTRAL_SIZE {
                return Err(bad("Truncated central directory"));
            }
            if &header[..4] != CENTRAL_SIG {
                return Err(bad("Bad magic number for central directory"));
            }
            let extract_version = header[6];
            let flag_bits = u16_at(header, 8);
            let compress_type = u16_at(header, 10);
            let crc = u32_at(header, 16);
            let compress_size = u64::from(u32_at(header, 20));
            let file_size = u64::from(u32_at(header, 24));
            let name_len = usize::from(u16_at(header, 28));
            let extra_len = usize::from(u16_at(header, 30));
            let comment_len = usize::from(u16_at(header, 32));
            let header_offset = u64::from(u32_at(header, 42));
            let raw_name = take(&mut pos, name_len).to_vec();
            let orig_filename = decode_name(&raw_name, flag_bits)?;
            let extra = take(&mut pos, extra_len).to_vec();
            take(&mut pos, comment_len);
            if extract_version > MAX_EXTRACT_VERSION {
                return Err(ZipError::Fatal(format!(
                    "zip file version {:.1}",
                    f64::from(extract_version) / 10.0
                )));
            }
            let mut info = ZipInfo {
                filename: sanitize(&orig_filename),
                orig_filename,
                flag_bits,
                compress_type,
                crc,
                compress_size,
                file_size,
                header_offset,
                end_offset: 0,
            };
            decode_extra(&mut info, &extra, crc32fast::hash(&raw_name))?;
            info.header_offset = (i128::from(info.header_offset) + concat) as u64;
            infos.push(info);
            total += (CENTRAL_SIZE + name_len + extra_len + comment_len) as u64;
        }
        let mut order: Vec<usize> = (0..infos.len()).collect();
        order.sort_by_key(|&index| infos[index].header_offset);
        let mut end_offset = start_dir as u64;
        for &index in order.iter().rev() {
            infos[index].end_offset = end_offset;
            end_offset = infos[index].header_offset;
        }
        Ok(ZipFile { data, infos })
    }

    /// `namelist()`, duplicates and directories included.
    pub fn namelist(&self) -> impl Iterator<Item = &str> {
        self.infos.iter().map(|info| info.filename.as_str())
    }

    /// `infolist()`.
    pub fn infolist(&self) -> &[ZipInfo] {
        &self.infos
    }

    /// `getinfo(name)`: the last record with that name.
    pub fn getinfo(&self, name: &str) -> Result<&ZipInfo, ZipError> {
        self.infos
            .iter()
            .rev()
            .find(|info| info.filename == name)
            .ok_or_else(|| ZipError::Key(name.to_owned()))
    }

    /// `read(name)`.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, ZipError> {
        self.read_info(self.getinfo(name)?)
    }

    /// `read(info)`: one record, even when its name repeats.
    pub fn read_info(&self, info: &ZipInfo) -> Result<Vec<u8>, ZipError> {
        let data_start = self.open_member(info)?;
        self.read_member(info, data_start)
    }

    /// `open(info)` up to the member's data: local header checks.
    fn open_member(&self, info: &ZipInfo) -> Result<usize, ZipError> {
        let at = info.header_offset as usize;
        let header = self
            .data
            .get(at..at.saturating_add(LOCAL_SIZE))
            .filter(|header| header.len() == LOCAL_SIZE)
            .ok_or_else(|| bad("Truncated file header"))?;
        if &header[..4] != LOCAL_SIG {
            return Err(bad("Bad magic number for file header"));
        }
        let local_flags = u16_at(header, 6);
        let name_len = usize::from(u16_at(header, 26));
        let extra_len = usize::from(u16_at(header, 28));
        let name_start = at + LOCAL_SIZE;
        let name_stop = (name_start + name_len).min(self.data.len());
        let raw_name = &self.data[name_start.min(name_stop)..name_stop];
        if info.flag_bits & FLAG_COMPRESSED_PATCH != 0 {
            return Err(ZipError::Fatal(
                "compressed patched data (flag bit 5)".to_owned(),
            ));
        }
        if info.flag_bits & FLAG_STRONG_ENCRYPTION != 0 {
            return Err(ZipError::Fatal("strong encryption (flag bit 6)".to_owned()));
        }
        let local_name = decode_name(raw_name, local_flags)?;
        if local_name != info.orig_filename {
            return Err(bad(format!(
                "File name in directory {:?} and header {:?} differ.",
                info.orig_filename, local_name
            )));
        }
        let data_start = name_start + name_len + extra_len;
        if data_start as u64 + info.compress_size > info.end_offset
            && info.end_offset != info.header_offset
        {
            return Err(bad(format!(
                "Overlapped entries: {:?} (possible zip bomb)",
                info.orig_filename
            )));
        }
        if info.flag_bits & FLAG_ENCRYPTED != 0 {
            return Err(ZipError::Fatal(format!(
                "File {:?} is encrypted, password required for extraction",
                info.filename
            )));
        }
        if !matches!(info.compress_type, STORED | DEFLATED) {
            return Err(ZipError::Fatal(format!(
                "compression method {} is not supported by moru-core",
                info.compress_type
            )));
        }
        Ok(data_start)
    }

    /// `ZipExtFile.read()`: inflate, cut to the recorded size, check CRC.
    fn read_member(&self, info: &ZipInfo, data_start: usize) -> Result<Vec<u8>, ZipError> {
        let stop = data_start as u64 + info.compress_size;
        if stop > self.data.len() as u64 {
            return Err(ZipError::Fatal(
                "EOFError: compressed data ended early".to_owned(),
            ));
        }
        let compressed = &self.data[data_start..stop as usize];
        let mut output = Vec::new();
        if info.compress_type == STORED {
            if info.compress_size < info.file_size {
                return Err(ZipError::Fatal(
                    "EOFError: stored data ended early".to_owned(),
                ));
            }
            output.extend_from_slice(&compressed[..info.file_size as usize]);
        } else {
            let mut decoder = DeflateDecoder::new(compressed);
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match decoder.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => output.extend_from_slice(&chunk[..n]),
                    // A stream cut short of its end block reads as data
                    // so far, as zlib's decompressobj does.
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                    Err(error) => return Err(ZipError::Fatal(format!("zlib.error: {error}"))),
                }
                if output.len() as u64 >= info.file_size {
                    break;
                }
            }
            output.truncate(info.file_size as usize);
        }
        if crc32fast::hash(&output) != info.crc {
            return Err(bad(format!("Bad CRC-32 for file {:?}", info.filename)));
        }
        Ok(output)
    }

    /// `_extract_member(info, target)` on POSIX: the member's path below
    /// `target` with empty, `.` and `..` components dropped. Returns the
    /// written path.
    pub fn extract_member(
        &self,
        info: &ZipInfo,
        target: &Path,
    ) -> Result<std::path::PathBuf, ZipError> {
        let arcname: Vec<&str> = info
            .filename
            .split('/')
            .filter(|part| !matches!(*part, "" | "." | ".."))
            .collect();
        if arcname.is_empty() && !info.is_dir() {
            return Err(ZipError::Value("Empty filename.".to_owned()));
        }
        let target_path = arcname
            .iter()
            .fold(target.to_path_buf(), |path, part| path.join(part));
        if let Some(parent) = target_path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            fs::create_dir_all(parent)?;
        }
        if info.is_dir() {
            if !target_path.is_dir() {
                fs::create_dir(&target_path)?;
            }
            return Ok(target_path);
        }
        let data_start = self.open_member(info)?;
        let mut file = fs::File::create(&target_path)?;
        let data = self.read_member(info, data_start)?;
        file.write_all(&data)?;
        Ok(target_path)
    }

    /// `extract(name, target)`.
    pub fn extract(&self, name: &str, target: &Path) -> Result<std::path::PathBuf, ZipError> {
        self.extract_member(self.getinfo(name)?, target)
    }

    /// `extractall(target)`: every record in order; the first error stops.
    pub fn extractall(&self, target: &Path) -> Result<(), ZipError> {
        for info in &self.infos {
            self.extract_member(info, target)?;
        }
        Ok(())
    }
}

/// `ZipInfo._decodeExtra`: ZIP64 sizes/offset and the Unicode path field.
fn decode_extra(info: &mut ZipInfo, extra: &[u8], name_crc: u32) -> Result<(), ZipError> {
    let mut extra = extra;
    while extra.len() >= 4 {
        let tp = u16_at(extra, 0);
        let ln = usize::from(u16_at(extra, 2));
        if ln + 4 > extra.len() {
            return Err(bad(format!("Corrupt extra field {tp:04x} (size={ln})")));
        }
        let body = &extra[4..ln + 4];
        if tp == 0x0001 {
            let mut data = body;
            let mut next = |field: &str| -> Result<u64, ZipError> {
                if data.len() < 8 {
                    return Err(bad(format!(
                        "Corrupt zip64 extra field. {field} not found."
                    )));
                }
                let value = u64_at(data, 0);
                data = &data[8..];
                Ok(value)
            };
            if info.file_size == 0xFFFF_FFFF {
                info.file_size = next("File size")?;
            }
            if info.compress_size == 0xFFFF_FFFF {
                info.compress_size = next("Compress size")?;
            }
            if info.header_offset == 0xFFFF_FFFF {
                info.header_offset = next("Header offset")?;
            }
        } else if tp == 0x7075 {
            if body.len() < 5 {
                return Err(bad("Corrupt unicode path extra field (0x7075)"));
            }
            if body[0] == 1 && u32_at(body, 1) == name_crc {
                let name = std::str::from_utf8(&body[5..]).map_err(|_| {
                    bad("Corrupt unicode path extra field (0x7075): invalid utf-8 bytes")
                })?;
                if !name.is_empty() {
                    info.filename = sanitize(name);
                }
            }
        }
        extra = &extra[ln + 4..];
    }
    Ok(())
}

/// A member to write: name, compression method, contents.
pub struct NewMember<'a> {
    pub name: &'a str,
    pub method: u16,
    pub data: &'a [u8],
}

/// Archive bytes for `members`, in order. Timestamps are fixed at
/// 1980-01-01 so the same tree always zips to the same bytes.
pub fn write_archive(members: &[NewMember<'_>]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for member in members {
        let compressed = match member.method {
            STORED => member.data.to_vec(),
            DEFLATED => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
                encoder.write_all(member.data)?;
                encoder.finish()?
            }
            other => return Err(io::Error::other(format!("unsupported method {other}"))),
        };
        let crc = crc32fast::hash(member.data);
        let name = member.name.as_bytes();
        let flags: u16 = if member.name.is_ascii() { 0 } else { FLAG_UTF8 };
        let too_big = |n: usize| {
            u32::try_from(n)
                .map_err(|_| io::Error::other("member too large for a non-ZIP64 archive"))
        };
        let offset = too_big(out.len())?;
        let (csize, usize_) = (too_big(compressed.len())?, too_big(member.data.len())?);
        let version: u16 = 20;
        let date: u16 = 1 << 5 | 1; // 1980-01-01
        let mut local = Vec::with_capacity(LOCAL_SIZE + name.len());
        local.extend_from_slice(LOCAL_SIG);
        local.extend_from_slice(&version.to_le_bytes());
        local.extend_from_slice(&flags.to_le_bytes());
        local.extend_from_slice(&member.method.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&date.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&csize.to_le_bytes());
        local.extend_from_slice(&usize_.to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name);
        out.extend_from_slice(&local);
        out.extend_from_slice(&compressed);

        let external: u32 = if member.name.ends_with('/') {
            (0o40755 << 16) | 0x10
        } else {
            0o100644 << 16
        };
        central.extend_from_slice(CENTRAL_SIG);
        central.extend_from_slice(&(3u16 << 8 | version).to_le_bytes());
        central.extend_from_slice(&version.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&member.method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&csize.to_le_bytes());
        central.extend_from_slice(&usize_.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 8]);
        central.extend_from_slice(&external.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let count = u16::try_from(members.len()).map_err(|_| io::Error::other("too many members"))?;
    let cd_offset = u32::try_from(out.len()).map_err(|_| io::Error::other("archive too large"))?;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(END_SIG);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_archives_read_back() {
        let bytes = write_archive(&[
            NewMember {
                name: "a/",
                method: STORED,
                data: b"",
            },
            NewMember {
                name: "a/b.json",
                method: DEFLATED,
                data: b"{\"k\": \"v\"}",
            },
            NewMember {
                name: "한.txt",
                method: STORED,
                data: "가".as_bytes(),
            },
            NewMember {
                name: "a/b.json",
                method: STORED,
                data: b"second",
            },
        ])
        .unwrap();
        let zip = ZipFile::from_bytes(bytes).unwrap();
        assert_eq!(
            zip.namelist().collect::<Vec<_>>(),
            ["a/", "a/b.json", "한.txt", "a/b.json"]
        );
        assert_eq!(zip.read("a/b.json").unwrap(), b"second");
        assert_eq!(zip.read("한.txt").unwrap(), "가".as_bytes());
        assert!(matches!(zip.read("missing"), Err(ZipError::Key(_))));
    }

    #[test]
    fn prepended_data_is_tolerated() {
        let mut bytes = b"#!/bin/sh\nexit 0\n".to_vec();
        bytes.extend(
            write_archive(&[NewMember {
                name: "x",
                method: DEFLATED,
                data: b"hello",
            }])
            .unwrap(),
        );
        let zip = ZipFile::from_bytes(bytes).unwrap();
        assert_eq!(zip.read("x").unwrap(), b"hello");
    }

    #[test]
    fn not_a_zip_is_bad_zip() {
        assert!(matches!(
            ZipFile::from_bytes(b"nope".to_vec()),
            Err(ZipError::BadZip(_))
        ));
        assert!(matches!(
            ZipFile::from_bytes(vec![0; 100]),
            Err(ZipError::BadZip(_))
        ));
    }

    #[test]
    fn cp437_names_decode() {
        assert_eq!(decode_cp437(&[0x80, 0x41, 0xE1, 0xFF]), "ÇAß\u{A0}");
    }
}
