//! Whether what a job delivered still shows what it holds. A run, a change
//! in the review desk and another choice of what to leave out all move the
//! job on from its files, its instance and its page on moru.gg.

use std::fs;
use std::path::Path;

use moru_translate::JobDir;
use moru_translate::job::RESULT_FILE;
use moru_translate::review::Review;

use crate::detail;

/// What `job` delivers now, for the receipt of a delivery.
pub(crate) fn stamp(job: &JobDir) -> Result<Option<String>, String> {
    Review::new(job).stamp().map_err(detail)
}

/// Whether `job` delivers something else than when the receipt at `written`
/// was saved with `stamp`. The receipts of 2.0 have none: they kept how many
/// changes were made in review, and a later run left a newer result.
pub(crate) fn moved_on(
    job: &JobDir,
    stamp: Option<&str>,
    revision: Option<u64>,
    written: &Path,
) -> Result<bool, String> {
    if stamp.is_some() {
        return Ok(self::stamp(job)?.as_deref() != stamp);
    }
    let modified = |path: &Path| fs::metadata(path).and_then(|info| info.modified()).ok();
    let reviewed = Review::new(job).revision().map_err(detail)?;
    Ok(reviewed != revision.unwrap_or(0)
        || modified(&job.dir.join(RESULT_FILE)) > modified(written))
}
