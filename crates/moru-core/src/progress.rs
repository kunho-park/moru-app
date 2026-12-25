//! What a scan of a modpack or a map tells while it runs, and why it ends
//! without a result.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// The scan could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError(pub String);

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScanError {}

/// Desktop scans can end without an inventory. Interruption is not a
/// malformed pack and must never be reported as a parsing failure.
#[derive(Debug)]
pub enum ControlledScanError {
    Interrupted,
    Scan(ScanError),
}

impl fmt::Display for ControlledScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Interrupted => f.write_str("scan interrupted"),
            Self::Scan(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ControlledScanError {}

impl From<ScanError> for ControlledScanError {
    fn from(value: ScanError) -> Self {
        Self::Scan(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    /// Directory entries visited; total is not known before traversal.
    Walk,
    /// Loose files and archives read (including validated cache hits).
    Read,
    /// Inventory files classified into source/target pairs.
    Pair,
    /// Language table groups resolved, one per namespace/format.
    Overlay,
}

/// What is being done to a map that gets a shared translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStep {
    /// Its files are read for the text in them.
    Read,
    /// The files with text are translated.
    Translate,
    /// The copy is put together.
    Write,
}

pub(crate) trait Observer: Sync {
    const PAIR_ONLY: bool;
    fn check(&self) -> Result<(), ControlledScanError> {
        Ok(())
    }
    fn begin(&self, _phase: ScanPhase, _total: Option<usize>) {}
    /// Whether a document of a map, or a chunk, is looked through for what is
    /// in these bytes of it.
    fn wants(&self, _bytes: &[u8]) -> bool {
        true
    }
    /// Whether it asks which translations the map's texts have in them.
    const TRANSLATIONS: bool = false;
    #[cfg(feature = "native")]
    fn found(&self, _read: &[crate::scanner::TranslationFile]) {}
    fn advance(&self) {}
    /// How many bytes of a map a step has behind it.
    fn done(&self, _step: CopyStep, _bytes: u64, _of: u64) {}
}

/// Adds up what the threads of a step have done.
pub(crate) struct Tally<'o, O> {
    observer: &'o O,
    step: CopyStep,
    of: u64,
    done: AtomicU64,
}

impl<'o, O: Observer> Tally<'o, O> {
    pub fn new(observer: &'o O, step: CopyStep, of: u64) -> Self {
        observer.done(step, 0, of);
        Tally {
            observer,
            step,
            of,
            done: AtomicU64::new(0),
        }
    }

    pub fn add(&self, bytes: u64) {
        let done = self.done.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.observer.done(self.step, done, self.of);
    }
}

pub(crate) struct Inventory;
impl Observer for Inventory {
    const PAIR_ONLY: bool = false;
}
