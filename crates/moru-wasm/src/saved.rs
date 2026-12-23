//! The translated copy on its way to the browser. Every few megabytes go into
//! a blob, which the browser keeps outside the program's memory, on the disk
//! when it is large.

use std::io::{self, Seek, SeekFrom, Write};

use js_sys::{Array, Uint8Array};
use wasm_bindgen::JsValue;
use web_sys::{Blob, BlobPropertyBag};

const PIECE: usize = 4 * 1024 * 1024;

pub struct Saved {
    /// Pieces of [`PIECE`] bytes.
    pieces: Vec<Blob>,
    /// What comes after them.
    last: Vec<u8>,
    at: u64,
    /// Where a piece is when the browser copies it.
    handed: Uint8Array,
}

fn blob(parts: &[&JsValue]) -> io::Result<Blob> {
    let parts: Array = parts.iter().copied().collect();
    Blob::new_with_blob_sequence(&parts).map_err(no_room)
}

fn no_room(_: JsValue) -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, "the browser has no room")
}

impl Saved {
    pub fn new() -> Self {
        Saved {
            pieces: Vec::new(),
            last: Vec::with_capacity(PIECE),
            at: 0,
            handed: Uint8Array::new_with_length(PIECE as u32),
        }
    }

    fn in_pieces(&self) -> u64 {
        (self.pieces.len() * PIECE) as u64
    }

    fn end(&self) -> u64 {
        self.in_pieces() + self.last.len() as u64
    }

    /// The whole file.
    pub fn into_blob(mut self) -> io::Result<Blob> {
        self.hand_over()?;
        let parts: Array = self.pieces.iter().collect();
        let zip = BlobPropertyBag::new();
        zip.set_type("application/zip");
        Blob::new_with_blob_sequence_and_options(&parts, &zip).map_err(no_room)
    }

    fn hand_over(&mut self) -> io::Result<()> {
        let part = self.handed.subarray(0, self.last.len() as u32);
        part.copy_from(&self.last);
        self.pieces.push(blob(&[&part])?);
        self.last.clear();
        Ok(())
    }

    /// Write over a part of a finished piece, as a zip does with the sizes of
    /// a file that it only knows once the file is in it.
    fn correct(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let index = (self.at / PIECE as u64) as usize;
        let start = (self.at % PIECE as u64) as usize;
        let end = PIECE.min(start + bytes.len());
        let kept = |from: usize, to: usize| {
            self.pieces[index]
                .slice_with_f64_and_f64(from as f64, to as f64)
                .map_err(|_| io::Error::other("the browser lost a piece"))
        };
        let (before, after) = (kept(0, start)?, kept(end, PIECE)?);
        let new = Uint8Array::from(&bytes[..end - start]);
        self.pieces[index] = blob(&[&before, &new, &after])?;
        Ok(end - start)
    }
}

impl Write for Saved {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = match self.at.checked_sub(self.in_pieces()) {
            None => self.correct(bytes)?,
            Some(at) => {
                let at = at as usize;
                let end = PIECE.min(at + bytes.len());
                if self.last.len() < end {
                    self.last.resize(end, 0);
                }
                self.last[at..end].copy_from_slice(&bytes[..end - at]);
                if end == PIECE {
                    self.hand_over()?;
                }
                end - at
            }
        };
        self.at += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Saved {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.end().checked_add_signed(by),
        };
        self.at = at
            .filter(|at| *at <= self.end())
            .ok_or_else(|| io::Error::other("a place outside the file"))?;
        Ok(self.at)
    }
}
