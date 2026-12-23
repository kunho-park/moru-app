//! `golden/prompts.json`
use moru_core::golden::{GoldenError, SectionReport};
use std::path::Path;
pub fn check_dir(_dir: &Path) -> Result<Vec<SectionReport>, GoldenError> {
    Ok(Vec::new())
}
