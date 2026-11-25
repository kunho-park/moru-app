//! What the lane reads but does not own: the glossary and the translation
//! memory. The terms agent writes both; the lane only asks.

use std::collections::HashMap;
use std::sync::Mutex;

use moru_core::glossary::store::RunGlossary;
use moru_core::glossary::{LangPair, TermRule, select_terms};

/// One entry of a batch, as the glossary filter sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchEntry {
    pub file: String,
    pub key: String,
    /// The raw source text (placeholders not protected).
    pub source: String,
}

/// The rules a batch is prompted with and validated against.
pub trait TermSource: Send + Sync {
    /// The rules relevant to `entries`, in glossary order.
    fn terms_for(&self, pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule>;
}

/// Exact-match translation memory.
pub trait MemorySource: Send + Sync {
    fn exact(&self, pair: &LangPair, source: &str) -> Option<String>;
    fn remember(&self, pair: &LangPair, source: &str, target: &str);
}

/// A fixed rule list, filtered per batch the way v1 filtered its glossary.
#[derive(Debug, Clone, Default)]
pub struct StaticTerms {
    pub rules: Vec<TermRule>,
}

impl StaticTerms {
    pub fn new(rules: Vec<TermRule>) -> Self {
        StaticTerms { rules }
    }
}

impl TermSource for StaticTerms {
    fn terms_for(&self, _pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule> {
        select_terms(
            &self.rules,
            entries.iter().map(|e| (e.key.as_str(), e.source.as_str())),
        )
    }
}

impl TermSource for RunGlossary {
    fn terms_for(&self, pair: &LangPair, entries: &[BatchEntry]) -> Vec<TermRule> {
        RunGlossary::terms_for(
            self,
            pair,
            entries.iter().map(|e| (e.key.as_str(), e.source.as_str())),
        )
    }
}

/// A memory that lives as long as the process.
#[derive(Debug, Default)]
pub struct InMemoryMemory {
    rows: Mutex<HashMap<(LangPair, String), String>>,
}

impl InMemoryMemory {
    pub fn new() -> Self {
        InMemoryMemory::default()
    }

    pub fn len(&self) -> usize {
        self.rows.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl MemorySource for InMemoryMemory {
    fn exact(&self, pair: &LangPair, source: &str) -> Option<String> {
        let rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        rows.get(&(pair.clone(), source.to_owned())).cloned()
    }

    fn remember(&self, pair: &LangPair, source: &str, target: &str) {
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        rows.insert((pair.clone(), source.to_owned()), target.to_owned());
    }
}
