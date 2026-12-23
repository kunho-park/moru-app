//! What this app did and what went wrong with it, in a file of its own: a
//! person can open its folder and send it along with a report. Only names,
//! states and errors go in, never a text of a pack or a key.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::{VERSION, Workbench, blocking, detail, lock};

const FILE: &str = "moru.log";
const EARLIER: &str = "moru.earlier.log";
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) struct Logs {
    folder: PathBuf,
    file: Mutex<Option<File>>,
}

impl Logs {
    pub(crate) fn new(data: &Path) -> Self {
        Self {
            folder: data.join("logs"),
            file: Mutex::default(),
        }
    }

    /// Add a line. A disk that takes none costs the line, nothing else.
    pub(crate) fn line(&self, words: fmt::Arguments<'_>) {
        let mut file = lock(&self.file);
        let _ = self.write(&mut file, words);
    }

    fn write(&self, file: &mut Option<File>, words: fmt::Arguments<'_>) -> std::io::Result<()> {
        let path = self.folder.join(FILE);
        if fs::metadata(&path).is_ok_and(|info| info.len() > MAX_BYTES) {
            // Windows moves no file that is open.
            *file = None;
            fs::rename(&path, self.folder.join(EARLIER))?;
        }
        let file = match file {
            Some(file) => file,
            None => {
                fs::create_dir_all(&self.folder)?;
                file.insert(OpenOptions::new().create(true).append(true).open(&path)?)
            }
        };
        let at = OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .unwrap_or_else(|_| OffsetDateTime::now_utc());
        let at = at.format(&Rfc3339).unwrap_or_default();
        // One line each, whatever an error has in it.
        let words = words.to_string().replace(['\r', '\n'], " ");
        file.write_all(format!("{at} {words}\n").as_bytes())
    }
}

impl Workbench {
    /// Keep the engine's warnings and this process's panics in the log too.
    /// For the app itself: a test process has many workbenches.
    pub fn keep_log(&self) {
        let os = std::env::consts::OS;
        self.0
            .logs
            .line(format_args!("moru {VERSION} on {os} started"));
        let this = self.clone();
        moru_core::notes::keep_with(move |words| this.0.logs.line(words));
        let (this, shown) = (self.clone(), std::panic::take_hook());
        std::panic::set_hook(Box::new(move |panic| {
            this.0.logs.line(format_args!("{panic}"));
            shown(panic);
        }));
    }

    pub async fn open_logs(&self) -> Result<(), String> {
        let this = self.clone();
        blocking(move || {
            fs::create_dir_all(&this.0.logs.folder).map_err(detail)?;
            this.0.shell.open_directory(&this.0.logs.folder)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_dated_and_an_old_log_makes_room() {
        let data = tempfile::tempdir().unwrap();
        let logs = Logs::new(data.path());
        logs.line(format_args!("job a: failed: two\nlines"));
        let read = |name: &str| fs::read_to_string(data.path().join("logs").join(name)).unwrap();
        let line = read(FILE);
        assert!(line.ends_with("Z job a: failed: two lines\n"), "{line}");

        let full = "x".repeat(MAX_BYTES as usize);
        fs::write(data.path().join("logs").join(FILE), full).unwrap();
        logs.line(format_args!("still"));
        logs.line(format_args!("new"));
        assert_eq!(read(FILE).lines().count(), 1);
        assert!(read(EARLIER).ends_with("still\n"));
    }
}
