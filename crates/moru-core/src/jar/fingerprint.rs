//! CurseForge's file fingerprint: MurmurHash2 with seed 1 over the file's
//! bytes without tab, LF, CR and space. Launchers and the CurseForge API
//! name a file by it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const MULTIPLIER: u32 = 0x5BD1_E995;
const CHUNK: usize = 1024 * 1024;

fn kept(byte: u8) -> bool {
    !matches!(byte, b'\t' | b'\n' | b'\r' | b' ')
}

/// The fingerprint of the file at `path`.
pub fn curseforge_fingerprint(path: &Path) -> io::Result<u32> {
    curseforge_fingerprint_of(File::open(path)?)
}

/// [`curseforge_fingerprint`] of every path, read in parallel, in order.
pub fn curseforge_fingerprints(paths: &[std::path::PathBuf]) -> Vec<io::Result<u32>> {
    use rayon::prelude::*;
    paths
        .par_iter()
        .map(|path| curseforge_fingerprint(path))
        .collect()
}

/// The fingerprint of everything `reader` holds from its start.
pub fn curseforge_fingerprint_of(reader: impl Read + Seek) -> io::Result<u32> {
    fingerprint_in_chunks(reader, CHUNK)
}

/// Murmur2 seeds with the normalized length, so the bytes are read twice
/// instead of keeping a normalized copy of a large jar. A word can span two
/// chunks: up to three bytes carry over.
fn fingerprint_in_chunks(mut reader: impl Read + Seek, chunk: usize) -> io::Result<u32> {
    let mut buf = vec![0; chunk];
    reader.seek(SeekFrom::Start(0))?;
    let mut length: u64 = 0;
    loop {
        let n = read_some(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        length += buf[..n].iter().filter(|&&byte| kept(byte)).count() as u64;
    }
    reader.seek(SeekFrom::Start(0))?;
    // The length enters the hash modulo 2^32, as the reference does.
    let mut h = 1 ^ (length as u32);
    let mut word = [0u8; 4];
    let mut filled = 0;
    loop {
        let n = read_some(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        for &byte in buf[..n].iter().filter(|&&byte| kept(byte)) {
            word[filled] = byte;
            filled += 1;
            if filled == 4 {
                let mut k = u32::from_le_bytes(word).wrapping_mul(MULTIPLIER);
                k ^= k >> 24;
                k = k.wrapping_mul(MULTIPLIER);
                h = h.wrapping_mul(MULTIPLIER) ^ k;
                filled = 0;
            }
        }
    }
    if filled > 0 {
        let mut tail = [0u8; 4];
        tail[..filled].copy_from_slice(&word[..filled]);
        h ^= u32::from_le_bytes(tail);
        h = h.wrapping_mul(MULTIPLIER);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(MULTIPLIER);
    h ^= h >> 15;
    Ok(h)
}

fn read_some(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn of(bytes: &[u8], chunk: usize) -> u32 {
        fingerprint_in_chunks(Cursor::new(bytes), chunk).unwrap()
    }

    /// The reference implementation matched the live API on JEI file
    /// 8858454; these bytes give the same value through it.
    #[test]
    fn murmur2_vector_and_only_curseforge_whitespace() {
        assert_eq!(of(b"moru!!!", CHUNK), 3_042_456_682);
        // Five-byte chunks split both normalized words and whitespace runs.
        assert_eq!(of(b" \tm\no\rr u!\t!\n!\r ", 5), 3_042_456_682);
        assert_eq!(of(b" \tm\no\rr u!\t!\n!\r ", CHUNK), 3_042_456_682);
        // A vertical tab is not whitespace to CurseForge.
        assert_ne!(of(b"moru!!!\x0b", CHUNK), 3_042_456_682);
    }

    #[test]
    fn every_tail_length_and_chunk_size_agree() {
        let data: Vec<u8> = (0u8..=255).cycle().take(1031).collect();
        for len in [0, 1, 2, 3, 4, 5, 6, 7, 8, 1031] {
            let whole = of(&data[..len], CHUNK);
            for chunk in [1, 2, 3, 5, 7, 64] {
                assert_eq!(of(&data[..len], chunk), whole, "len {len} chunk {chunk}");
            }
        }
    }

    #[test]
    fn reads_the_file_from_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fingerprint.bin");
        std::fs::write(&path, b"moru!!!").unwrap();
        assert_eq!(curseforge_fingerprint(&path).unwrap(), 3_042_456_682);
        let mut file = File::open(&path).unwrap();
        file.seek(SeekFrom::Start(3)).unwrap();
        assert_eq!(curseforge_fingerprint_of(file).unwrap(), 3_042_456_682);
    }
}
