use std::fs::File;
use std::io::{self, BufWriter, Seek, Write};
use std::path::Path;
use std::sync::Mutex;

use moru_cli::desktop_inputs::save_path;
use moru_web_client::CancellationToken;
use tempfile::NamedTempFile;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{detail, lock};

use super::paths::{PickedPath, parent};
use super::{ToolEvent, ToolStream};

const VIEW_BYTES: usize = 256 * 1024;
const VIEW_EVENTS: usize = 256;
const FILE_BYTES: usize = 32 * 1024 * 1024;
const CHUNK: usize = 8 * 1024;

struct StreamCapture {
    file: Option<BufWriter<File>>,
    bytes: usize,
    viewed: usize,
    events: usize,
    truncated: bool,
    overflowed: bool,
}

impl StreamCapture {
    fn new(dir: &Path, transient: bool) -> Result<Self, String> {
        let file = if transient {
            None
        } else {
            Some(BufWriter::new(tempfile::tempfile_in(dir).map_err(detail)?))
        };
        Ok(Self {
            file,
            bytes: 0,
            viewed: 0,
            events: 0,
            truncated: false,
            overflowed: false,
        })
    }
}

pub(super) struct Capture<'a> {
    streams: Mutex<[StreamCapture; 2]>,
    emit: &'a (dyn Fn(ToolEvent) + Send + Sync),
    stopped: CancellationToken,
}

impl<'a> Capture<'a> {
    pub(super) fn new(
        dir: &Path,
        transient: bool,
        emit: &'a (dyn Fn(ToolEvent) + Send + Sync),
    ) -> Result<Self, String> {
        Ok(Self {
            streams: Mutex::new([
                StreamCapture::new(dir, transient)?,
                StreamCapture::new(dir, transient)?,
            ]),
            emit,
            stopped: CancellationToken::new(),
        })
    }

    pub(super) fn push(&self, stream: ToolStream, mut text: &str) {
        if text.is_empty() {
            return;
        }
        let mut state = lock(&self.streams);
        let entry = &mut state[stream.index()];
        if entry.overflowed {
            return;
        }
        if text.len() > FILE_BYTES - entry.bytes
            || entry
                .file
                .as_mut()
                .is_some_and(|file| file.write_all(text.as_bytes()).is_err())
        {
            entry.overflowed = true;
            entry.truncated = true;
            self.stopped.cancel();
            return;
        }
        entry.bytes += text.len();
        while !text.is_empty() && entry.events < VIEW_EVENTS && entry.viewed < VIEW_BYTES {
            let len =
                text.floor_char_boundary(text.len().min(CHUNK).min(VIEW_BYTES - entry.viewed));
            if len == 0 {
                break;
            }
            let (part, rest) = text.split_at(len);
            (self.emit)(ToolEvent {
                stream,
                text: part.to_owned(),
            });
            entry.viewed += len;
            entry.events += 1;
            text = rest;
        }
        entry.truncated |= !text.is_empty();
    }

    pub(super) async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    pub(super) fn exceeded(&self) -> bool {
        self.stopped.is_cancelled()
    }

    /// A single terminal diagnostic remains visible even if the worker filled
    /// the view or the capture. It never contains worker or user input.
    pub(super) fn terminal_notice(&self, text: &'static str) {
        let stream = ToolStream::Stderr;
        let mut state = lock(&self.streams);
        let entry = &mut state[stream.index()];
        if !entry.overflowed && text.len() <= FILE_BYTES - entry.bytes {
            if entry
                .file
                .as_mut()
                .is_some_and(|file| file.write_all(text.as_bytes()).is_err())
            {
                entry.overflowed = true;
                entry.truncated = true;
            } else {
                entry.bytes += text.len();
            }
        }
        (self.emit)(ToolEvent {
            stream,
            text: text.to_owned(),
        });
    }

    pub(super) fn finish(self) -> Result<(SavedStreams, bool), String> {
        let [stdout, stderr] = self
            .streams
            .into_inner()
            .unwrap_or_else(|error| error.into_inner());
        let truncated = stdout.truncated || stderr.truncated;
        let finalize = |stream: StreamCapture| -> Result<Option<Mutex<File>>, String> {
            if stream.overflowed {
                return Ok(None);
            }
            stream
                .file
                .map(|file| file.into_inner().map(Mutex::new).map_err(detail))
                .transpose()
        };
        Ok((
            SavedStreams {
                files: [finalize(stdout)?, finalize(stderr)?],
                directories: Default::default(),
            },
            truncated,
        ))
    }
}

pub(super) struct SavedStreams {
    files: [Option<Mutex<File>>; 2],
    pub(super) directories: Mutex<[Option<crate::locations::DirectoryGrant>; 2]>,
}

impl SavedStreams {
    pub(super) fn has(&self, stream: ToolStream) -> bool {
        self.files[stream.index()].is_some()
    }

    pub(super) fn save(&self, stream: ToolStream, dest: &PickedPath) -> Result<(), String> {
        let mut source = lock(
            self.files[stream.index()]
                .as_ref()
                .ok_or("No complete output was kept for this stream.")?,
        );
        dest.recheck()?;
        let path = save_path(&dest.path)?;
        let mut output = NamedTempFile::new_in(parent(&path)?).map_err(detail)?;
        source.rewind().map_err(detail)?;
        io::copy(&mut *source, output.as_file_mut()).map_err(detail)?;
        output.as_file().sync_all().map_err(detail)?;
        dest.recheck()?;
        output.persist_noclobber(&path).map_err(detail)?;
        Ok(())
    }
}

/// OS pipe boundaries need not align with text boundaries. Carry a partial
/// code point to the next read and replace only genuinely invalid bytes.
pub(super) async fn drain(
    mut reader: impl AsyncRead + Unpin,
    capture: &Capture<'_>,
    stream: ToolStream,
) -> io::Result<()> {
    let mut buffer = [0u8; CHUNK + 3];
    let mut carry = 0;
    loop {
        let count = reader.read(&mut buffer[carry..]).await?;
        if count == 0 {
            if carry != 0 {
                capture.push(stream, "\u{fffd}");
            }
            return Ok(());
        }
        carry = utf8(&mut buffer[..carry + count], |text| {
            capture.push(stream, text)
        });
    }
}

fn utf8(buffer: &mut [u8], mut emit: impl FnMut(&str)) -> usize {
    let mut start = 0;
    while start < buffer.len() {
        match std::str::from_utf8(&buffer[start..]) {
            Ok(text) => {
                emit(text);
                return 0;
            }
            Err(error) => {
                let end = start + error.valid_up_to();
                if end != start {
                    emit(std::str::from_utf8(&buffer[start..end]).expect("valid UTF-8 prefix"));
                }
                if let Some(skip) = error.error_len() {
                    emit("\u{fffd}");
                    start = end + skip;
                } else {
                    buffer.copy_within(end.., 0);
                    return buffer.len() - end;
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_multibyte_output_keeps_text_and_repairs_bad_bytes() {
        let mut first = [b'A', 0xed, 0x95];
        let mut text = String::new();
        assert_eq!(utf8(&mut first, |value| text.push_str(value)), 2);
        assert_eq!(&first[..2], &[0xed, 0x95]);
        let mut second = [first[0], first[1], 0x9c, 0xff, b'B'];
        assert_eq!(utf8(&mut second, |value| text.push_str(value)), 0);
        assert_eq!(text, "A한�B");
    }

    #[test]
    fn view_is_capped_but_saved_output_is_complete() {
        let dir = tempfile::tempdir().unwrap();
        let viewed = Mutex::new(String::new());
        let emit = |event: ToolEvent| lock(&viewed).push_str(&event.text);
        let capture = Capture::new(dir.path(), false, &emit).unwrap();
        let text = "한".repeat(VIEW_BYTES / 2);
        capture.push(ToolStream::Stdout, &text);
        let (saved, truncated) = capture.finish().unwrap();
        assert!(truncated);
        assert!(lock(&viewed).len() <= VIEW_BYTES);
        let path = dir.path().canonicalize().unwrap().join("captured.txt");
        let dest = PickedPath::new(&path, crate::ToolPickKind::SaveFile, false).unwrap();
        saved.save(ToolStream::Stdout, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(saved.save(ToolStream::Stdout, &dest).is_err());
    }
}
