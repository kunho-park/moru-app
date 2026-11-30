//! `terms.jsonl`: the desk's conversation, one message per line, oldest
//! first. It is for showing a job's questions and answers, also after the
//! job finished; what was decided lives in the journal.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{MAX_MESSAGES, TermMessage};

pub const TERMS_FILE: &str = "terms.jsonl";

/// Lines past [`MAX_MESSAGES`] a log may hold before it drops the oldest.
const SLACK: usize = MAX_MESSAGES / 4;

/// A job's message log.
#[derive(Debug)]
pub struct TermLog {
    path: PathBuf,
    state: Mutex<LogState>,
}

#[derive(Debug)]
struct LogState {
    next_id: u64,
    lines: usize,
}

impl TermLog {
    /// Continue the log in a job's directory: ids go on after the last one.
    pub fn open(dir: &Path) -> TermLog {
        let path = dir.join(TERMS_FILE);
        let (mut next_id, mut lines) = (1, 0);
        if let Ok(file) = File::open(&path) {
            for message in messages(BufReader::new(file)) {
                next_id = next_id.max(message.id + 1);
                lines += 1;
            }
        }
        TermLog {
            path,
            state: Mutex::new(LogState { next_id, lines }),
        }
    }

    /// Start the log over, for a run that starts its journal over.
    pub fn start(dir: &Path) -> io::Result<TermLog> {
        let path = dir.join(TERMS_FILE);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        Ok(TermLog {
            path,
            state: Mutex::new(LogState {
                next_id: 1,
                lines: 0,
            }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The id the next message gets.
    pub fn next_id(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).next_id
    }

    /// Append one message. A full disk costs the record, never the run.
    pub fn append(&self, message: &TermMessage) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.next_id = state.next_id.max(message.id + 1);
        let mut line = serde_json::to_vec(message).expect("a message serializes");
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&self.path)?;
        if file.seek(SeekFrom::End(0))? > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0u8];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                // A crash tore the last line: start a fresh one.
                line.insert(0, b'\n');
            }
        }
        file.write_all(&line)?;
        file.sync_data()?;
        // Windows cannot replace the destination while this writer is open.
        drop(file);
        state.lines += 1;
        if state.lines > MAX_MESSAGES + SLACK {
            state.lines = self.keep_last()?;
        }
        Ok(())
    }

    /// Rewrite the log with its last [`MAX_MESSAGES`] messages.
    fn keep_last(&self) -> io::Result<usize> {
        let kept = read_messages_at(&self.path)?;
        let tmp = self.path.with_extension("tmp");
        {
            let mut out = io::BufWriter::new(File::create(&tmp)?);
            for message in &kept {
                serde_json::to_writer(&mut out, message)?;
                out.write_all(b"\n")?;
            }
            out.flush()?;
            out.get_ref().sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        Ok(kept.len())
    }
}

fn messages(input: impl BufRead) -> impl Iterator<Item = TermMessage> {
    // A torn or foreign line is skipped, like a journal's.
    input
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok())
}

fn read_messages_at(path: &Path) -> io::Result<Vec<TermMessage>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut kept: std::collections::VecDeque<TermMessage> = Default::default();
    for message in messages(BufReader::new(file)) {
        if kept.len() == MAX_MESSAGES {
            kept.pop_front();
        }
        kept.push_back(message);
    }
    Ok(kept.into())
}

/// A job's messages, oldest first, at most the last [`MAX_MESSAGES`]; none
/// for a job that never had any. Safe while the job runs.
pub fn read_messages(dir: &Path) -> io::Result<Vec<TermMessage>> {
    read_messages_at(&dir.join(TERMS_FILE))
}
