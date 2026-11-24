//! Every place the scan writes archive contents to disk.
//!
//! v1 unpacks resource-pack zips and jar members into `.mct_cache/` and
//! then treats them as ordinary files. Keeping that in these two functions
//! means reading members in memory instead only changes this module: the
//! rest of the scan sees paths, and the parsers already take text.

use std::fs;
use std::path::Path;

use crate::pypath;
use crate::zipfile::{ZipError, ZipFile};

/// Unpack one resource-pack zip into `extract_dir` (v1's
/// `_extract_resource_pack_sync`). The folder is created first, so a zip
/// that fails to open still leaves it behind and is not retried, as in v1.
pub fn unpack_resource_pack(zip_path: &str, extract_dir: &str) -> Result<(), ZipError> {
    fs::create_dir_all(extract_dir)?;
    ZipFile::open(Path::new(zip_path))?.extractall(Path::new(extract_dir))
}

/// `.mct_cache/extracted/<jar>/`, created; v1 creates it even when no
/// member is extracted.
pub fn jar_cache_dir(modpack: &str, jar_name: &str) -> Result<String, ZipError> {
    let dir = pypath::join(&pypath::join(modpack, ".mct_cache/extracted"), jar_name);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Extract one jar member below `extract_dir` (v1's `zf.extract(entry)`)
/// and return the path v1 then looks at, `extract_dir / entry`, when that
/// is a file.
pub fn extract_jar_member(
    zip: &ZipFile,
    entry: &str,
    extract_dir: &str,
) -> Result<Option<String>, ZipError> {
    zip.extract(entry, Path::new(extract_dir))?;
    let extracted = pypath::join(extract_dir, entry);
    Ok(Path::new(&extracted).is_file().then_some(extracted))
}
