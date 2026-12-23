//! The map's zip where a page has it. A picked file is read in pieces and
//! never held as a whole.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use js_sys::Uint8Array;
use moru_core::world::{Storage, Stream};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Blob, FileReaderSync};

use crate::saved::Saved;
use crate::trouble::{Kind, Trouble};

/// Read at once where the last read didn't end, as for one small file of many.
const LEAST: usize = 64 * 1024;
/// Read at once when everything is read in a row.
const MOST: usize = 1024 * 1024;

#[derive(Clone)]
enum Source {
    Bytes(Uint8Array),
    /// Only a worker has the reader that a file is read with here.
    File(Blob, FileReaderSync),
}

#[derive(Clone)]
pub struct Picked {
    source: Source,
    size: u64,
    /// Whether the browser could not read the file: it was changed, moved or
    /// is not on the device.
    lost: Arc<AtomicBool>,
}

impl Picked {
    /// The `Blob`, `File` or `Uint8Array` a page gives. A file can only be
    /// read in a worker.
    pub fn new(zip: &JsValue) -> Result<Self, Trouble> {
        if let Some(bytes) = zip.dyn_ref::<Uint8Array>() {
            let size = u64::from(bytes.length());
            return Ok(Self::of(Source::Bytes(bytes.clone()), size));
        }
        let unreadable = |why: &str| Trouble::new(Kind::Unreadable, why);
        let file = zip.dyn_ref::<Blob>().ok_or(unreadable("this is no file"))?;
        let reader =
            FileReaderSync::new().map_err(|_| unreadable("a file can only be read in a worker"))?;
        Ok(Self::of(
            Source::File(file.clone(), reader),
            file.size() as u64,
        ))
    }

    fn of(source: Source, size: u64) -> Self {
        Picked {
            source,
            size,
            lost: Arc::default(),
        }
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Fill `into` with what is at `at`.
    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let end = at + into.len() as u64;
        let piece = match &self.source {
            Source::Bytes(bytes) => bytes.subarray(at as u32, end as u32),
            Source::File(file, reader) => file
                .slice_with_f64_and_f64(at as f64, end as f64)
                .and_then(|piece| reader.read_as_array_buffer(&piece))
                .map(|buffer| Uint8Array::new(&buffer))
                .unwrap_or_else(|_| Uint8Array::new_with_length(0)),
        };
        if piece.length() as usize != into.len() {
            self.lost.store(true, Ordering::Relaxed);
            return Err(io::Error::other("the browser can't read the file"));
        }
        piece.copy_to(into);
        Ok(())
    }
}

impl Storage for Picked {
    fn open(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Window {
            of: self.clone(),
            at: 0,
            start: 0,
            held: Vec::new(),
            next: LEAST,
        }))
    }

    fn keep(&self, inner: &mut dyn Read, _: u64) -> io::Result<Arc<dyn Storage>> {
        Ok(Arc::new(match &self.source {
            Source::Bytes(_) => {
                let mut bytes = Vec::new();
                inner.read_to_end(&mut bytes)?;
                Self::of(Source::Bytes(bytes.as_slice().into()), bytes.len() as u64)
            }
            Source::File(_, reader) => {
                let mut kept = Saved::new();
                io::copy(inner, &mut kept)?;
                let file = kept.into_blob()?;
                let size = file.size() as u64;
                Self::of(Source::File(file, reader.clone()), size)
            }
        }))
    }
}

/// The part of a zip that was read last.
struct Window {
    of: Picked,
    at: u64,
    start: u64,
    held: Vec<u8>,
    /// How much to read when the next read goes on where this part ends.
    next: usize,
}

impl Window {
    fn end(&self) -> u64 {
        self.start + self.held.len() as u64
    }

    /// Move to where `at` is.
    fn slide(&mut self) -> io::Result<()> {
        self.next = match self.at == self.end() {
            true => (self.next * 2).min(MOST),
            false => LEAST,
        };
        let size = self.of.size;
        let length = size.min(self.next as u64);
        // The list of files is at the end, and is looked for from there.
        self.start = self.at.min(size - length);
        self.held.resize(length as usize, 0);
        let read = self.of.read_at(self.start, &mut self.held);
        if read.is_err() {
            self.held.clear();
        }
        read
    }
}

impl Read for Window {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if into.is_empty() || self.at >= self.of.size {
            return Ok(0);
        }
        if self.at < self.start || self.at >= self.end() {
            self.slide()?;
        }
        let held = &self.held[(self.at - self.start) as usize..];
        let length = held.len().min(into.len());
        into[..length].copy_from_slice(&held[..length]);
        self.at += length as u64;
        Ok(length)
    }
}

impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.of.size.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::other("a place before the file"))?;
        Ok(self.at)
    }
}
