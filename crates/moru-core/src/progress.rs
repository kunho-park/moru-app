//! What a scan of a modpack or a map tells while it runs, and why it ends
//! without a result.

use std::fmt;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanProgress {
    pub phase: ScanPhase,
    pub done: usize,
    pub total: Option<usize>,
}

pub(crate) trait Observer: Sync {
    const PAIR_ONLY: bool;
    fn check(&self) -> Result<(), ControlledScanError> {
        Ok(())
    }
    fn begin(&self, _phase: ScanPhase, _total: Option<usize>) {}
    fn advance(&self) {}
}

pub(crate) struct Inventory;
impl Observer for Inventory {
    const PAIR_ONLY: bool = false;
}
