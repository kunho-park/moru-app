//! Byte-stream framing (SSE, NDJSON) and the failure type the stream driver
//! turns into an `error` event.

use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::retry;

/// One server-sent event or one NDJSON line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// The `event:` name; `None` for NDJSON and unnamed SSE events.
    pub event: Option<String>,
    pub data: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    Sse,
    Ndjson,
}

/// Incremental splitter: push bytes as they arrive, take complete frames.
#[derive(Debug)]
pub struct FrameReader {
    framing: Framing,
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl FrameReader {
    pub fn new(framing: Framing) -> Self {
        FrameReader {
            framing,
            buffer: Vec::new(),
            event: None,
            data: Vec::new(),
        }
    }

    pub fn push(&mut self, bytes: &[u8], frames: &mut Vec<Frame>) {
        self.buffer.extend_from_slice(bytes);
        let mut start = 0;
        while let Some(offset) = self.buffer[start..].iter().position(|&byte| byte == b'\n') {
            let end = start + offset;
            let mut line = &self.buffer[start..end];
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            let line = String::from_utf8_lossy(line).into_owned();
            self.line(&line, frames);
            start = end + 1;
        }
        self.buffer.drain(..start);
    }

    /// Flush whatever the stream left without a final newline.
    pub fn finish(&mut self, frames: &mut Vec<Frame>) {
        if !self.buffer.is_empty() {
            let rest = String::from_utf8_lossy(&std::mem::take(&mut self.buffer)).into_owned();
            self.line(rest.trim_end_matches('\r'), frames);
        }
        if self.framing == Framing::Sse {
            self.dispatch(frames);
        }
    }

    fn line(&mut self, line: &str, frames: &mut Vec<Frame>) {
        match self.framing {
            Framing::Ndjson => {
                if !line.trim().is_empty() {
                    frames.push(Frame {
                        event: None,
                        data: line.to_owned(),
                    });
                }
            }
            Framing::Sse => {
                if line.is_empty() {
                    self.dispatch(frames);
                    return;
                }
                if line.starts_with(':') {
                    return;
                }
                let (field, value) = match line.split_once(':') {
                    Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                    None => (line, ""),
                };
                match field {
                    "event" => self.event = Some(value.to_owned()),
                    "data" => self.data.push(value.to_owned()),
                    _ => {}
                }
            }
        }
    }

    fn dispatch(&mut self, frames: &mut Vec<Frame>) {
        if self.data.is_empty() {
            self.event = None;
            return;
        }
        frames.push(Frame {
            event: self.event.take(),
            data: std::mem::take(&mut self.data).join("\n"),
        });
    }
}

/// A failed request or stream, before classification.
#[derive(Clone, Debug, Default)]
pub struct Failure {
    pub message: String,
    pub status: Option<u16>,
    /// Structured error code from an HTTP error body (`rate_limit_error`, …).
    pub code: Option<String>,
    /// The failure came from an HTTP error response.
    pub http: bool,
    /// The caller cancelled; the turn ends `aborted`.
    pub aborted: bool,
    /// Classification bits known before text rules run (e.g. a repetition stop).
    pub flags: u32,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Failure {
            message: message.into(),
            ..Failure::default()
        }
    }

    pub fn http(status: u16, message: String, code: Option<String>) -> Self {
        Failure {
            message,
            status: Some(status),
            code,
            http: true,
            ..Failure::default()
        }
    }

    /// Classification bits for this failure.
    pub fn classify(&self, api: &str, provider: &str, model: &str) -> u32 {
        let facts = retry::ErrorFacts {
            api: Some(api),
            provider: Some(provider),
            model: Some(model),
            message: Some(&self.message),
            status: self.status,
        };
        let existing = (self.flags != 0).then(|| retry::create(self.flags));
        match (self.http, self.status) {
            (true, Some(status)) => retry::classify_http(status, self.code.as_deref(), &facts),
            _ => retry::classify_message(&facts, existing),
        }
    }
}

/// The parts of an error body omp folds into its messages: the provider
/// message and a `(type=… param=… code=…)` suffix.
pub struct ErrorBody {
    pub core: String,
    pub suffix: String,
    pub code: Option<String>,
}

impl ErrorBody {
    pub fn text(&self) -> String {
        format!("{}{}", self.core, self.suffix)
    }
}

/// omp `formatCapturedHttpErrorParts`. The suffix labels follow position in
/// the list of fields present, exactly as omp writes them.
pub fn parse_error_body(body: &str) -> Option<ErrorBody> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(Value::Object(payload)) = serde_json::from_str::<Value>(trimmed) else {
        return Some(ErrorBody {
            core: trimmed.to_owned(),
            suffix: String::new(),
            code: None,
        });
    };
    let nested = payload.get("error").and_then(Value::as_object);
    let error = nested.unwrap_or(&payload);
    let string = |object: &serde_json::Map<String, Value>, key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let string_error = nested
        .is_none()
        .then(|| string(&payload, "error"))
        .flatten();
    let core = string(error, "message")
        .or_else(|| string(&payload, "message"))
        .or(string_error)
        .unwrap_or_else(|| trimmed.to_owned());
    let fields: Vec<String> = ["type", "param", "code"]
        .iter()
        .filter_map(|key| string(error, key).or_else(|| string(&payload, key)))
        .collect();
    let labels = ["type", "param", "code"];
    let suffix = if fields.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = fields
            .iter()
            .enumerate()
            .map(|(index, value)| format!("{}={value}", labels[index]))
            .collect();
        format!(" ({})", parts.join(" "))
    };
    let code = string(error, "code").or_else(|| string(error, "type"));
    Some(ErrorBody { core, suffix, code })
}

/// OpenAI-family HTTP failure text: `"<status> <message> (type=…)"` plus the
/// retry hint the headers give.
pub fn openai_http_failure(status: u16, headers: &HeaderMap, body: &str) -> Failure {
    let (text, code) = match parse_error_body(body) {
        Some(parsed) => (format!("{status} {}", parsed.text()), parsed.code),
        None => (format!("{status} status code (no body)"), None),
    };
    let mut message = retry::append_retry_after_hint(&text, headers);
    if status == 429
        && let Some(header) = retry::zero_rate_limit_header(headers)
    {
        message = format!("{message} {}", retry::format_zero_allowance_notice(&header));
    }
    Failure::http(status, message, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_frames_split_across_chunks() {
        let mut reader = FrameReader::new(Framing::Sse);
        let mut frames = Vec::new();
        reader.push(b"event: ping\r\ndata: {\"a\":", &mut frames);
        assert!(frames.is_empty());
        reader.push(b"1}\r\n\r\n: comment\n\ndata: x\ndata: y\n\n", &mut frames);
        reader.push(b"data: tail", &mut frames);
        reader.finish(&mut frames);
        assert_eq!(
            frames,
            vec![
                Frame {
                    event: Some("ping".into()),
                    data: "{\"a\":1}".into()
                },
                Frame {
                    event: None,
                    data: "x\ny".into()
                },
                Frame {
                    event: None,
                    data: "tail".into()
                },
            ]
        );
    }

    #[test]
    fn error_body_suffix_matches_omp_labels() {
        let parsed = parse_error_body(
            r#"{"error":{"message":"slow down","type":"tokens","code":"rate_limit_exceeded"}}"#,
        )
        .unwrap();
        assert_eq!(
            parsed.text(),
            "slow down (type=tokens param=rate_limit_exceeded)"
        );
    }
}
