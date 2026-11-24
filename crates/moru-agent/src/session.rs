//! Sessions in omp's JSONL tree format (`coding-agent/src/session/
//! session-entries.ts`, `session-loader.ts`, `session-context.ts`): a header
//! line, then one entry per line, each pointing at its parent. The active
//! leaf is the last entry (or the leaf it recorded), and the conversation is
//! the path from the root to it, so a session can branch and be resumed.
//!
//! Entry types moru does not use are kept verbatim, so a file omp wrote can
//! be read and written back.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use moru_llm::{StopReason, Usage};
use serde_json::{Map, Value};

use crate::message::{AgentMessage, usage_from_json, usage_json};
use crate::time::{iso, now_ms, parse_iso};

pub const CURRENT_SESSION_VERSION: u64 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionHeader {
    pub id: String,
    pub version: u64,
    pub timestamp: String,
    pub cwd: String,
    pub parent_session: Option<String>,
    /// Header fields moru does not read, kept as written.
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionEntry {
    pub id: String,
    pub parent_id: Option<String>,
    /// ISO-8601, as omp writes it.
    pub timestamp: String,
    pub kind: EntryKind,
    /// Fields moru does not read (`runtime`, `activeLeafId`, …).
    pub extra: Map<String, Value>,
}

/// Why a fallback moved the role to another model (omp `ModelFallbackCause`).
#[derive(Clone, Debug, PartialEq)]
pub struct FallbackCause {
    pub from: String,
    /// `request-error`, `usage-preflight`, …
    pub trigger: String,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EntryKind {
    Message(AgentMessage),
    /// History before `first_kept_entry_id` is replaced by `summary`.
    Compaction {
        summary: String,
        first_kept_entry_id: String,
        tokens_before: u64,
    },
    ModelChange {
        /// `provider/model`.
        model: String,
        role: Option<String>,
        /// Set when a retry fallback, not the user, picked the model.
        fallback: Option<FallbackCause>,
    },
    ThinkingLevelChange {
        thinking_level: Option<String>,
    },
    /// A call outside the transcript, such as a compaction summary.
    ModelUsage {
        purpose: String,
        role: Option<String>,
        api: String,
        provider: String,
        model: String,
        usage: Usage,
        stop_reason: StopReason,
    },
    Label {
        target_id: String,
        label: Option<String>,
    },
    /// An entry (or message role) moru does not model.
    Other {
        entry_type: String,
        fields: Map<String, Value>,
    },
}

impl EntryKind {
    pub fn entry_type(&self) -> &str {
        match self {
            EntryKind::Message(_) => "message",
            EntryKind::Compaction { .. } => "compaction",
            EntryKind::ModelChange { .. } => "model_change",
            EntryKind::ThinkingLevelChange { .. } => "thinking_level_change",
            EntryKind::ModelUsage { .. } => "model_usage",
            EntryKind::Label { .. } => "label",
            EntryKind::Other { entry_type, .. } => entry_type,
        }
    }
}

#[derive(Debug)]
pub enum SessionError {
    Io(io::Error),
    /// The file does not start with a session header.
    InvalidHeader,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Io(error) => write!(f, "session file: {error}"),
            SessionError::InvalidHeader => f.write_str("not a session file: no session header"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<io::Error> for SessionError {
    fn from(error: io::Error) -> Self {
        SessionError::Io(error)
    }
}

/// The conversation on the active branch, as the model gets it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionContext {
    pub messages: Vec<AgentMessage>,
    /// Messages before this index predate the last compaction: their usage
    /// figures describe the old, longer context.
    pub usage_floor: usize,
}

pub struct Session {
    header: SessionHeader,
    /// omp's fixed-width title line, when the file has one.
    title_slot: Option<String>,
    entries: Vec<SessionEntry>,
    index: HashMap<String, usize>,
    leaf: Option<String>,
    file: Option<File>,
    path: Option<PathBuf>,
    malformed_records: usize,
}

impl Session {
    /// A session kept only in memory.
    pub fn in_memory(cwd: impl Into<String>) -> Self {
        Session {
            header: SessionHeader {
                id: uuid::Uuid::new_v4().to_string(),
                version: CURRENT_SESSION_VERSION,
                timestamp: iso(now_ms()),
                cwd: cwd.into(),
                parent_session: None,
                extra: Map::new(),
            },
            title_slot: None,
            entries: Vec::new(),
            index: HashMap::new(),
            leaf: None,
            file: None,
            path: None,
            malformed_records: 0,
        }
    }

    /// Starts a new session file (an existing file is replaced).
    pub fn create(path: impl AsRef<Path>, cwd: impl Into<String>) -> io::Result<Self> {
        let mut session = Session::in_memory(cwd);
        let path = path.as_ref();
        let mut file = File::create(path)?;
        file.write_all(format!("{}\n", header_json(&session.header)).as_bytes())?;
        file.flush()?;
        session.file = Some(file);
        session.path = Some(path.to_owned());
        Ok(session)
    }

    /// Opens a session file to resume it; new entries are appended to it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        let path = path.as_ref();
        let content = std::fs::read_to_string(path)?;
        let mut session = Session::parse(&content)?;
        session.file = Some(OpenOptions::new().append(true).open(path)?);
        session.path = Some(path.to_owned());
        Ok(session)
    }

    /// Reads session JSONL. Lines that are not JSON are skipped and counted.
    pub fn parse(content: &str) -> Result<Self, SessionError> {
        let mut records = Vec::new();
        let mut malformed_records = 0;
        let mut title_slot = None;
        for line in content.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<Value>(line) {
                Ok(Value::Object(object)) => {
                    let is_title = object.get("type").and_then(Value::as_str) == Some("title");
                    if is_title && records.is_empty() && title_slot.is_none() {
                        title_slot = Some(line.to_owned());
                    } else {
                        records.push(object);
                    }
                }
                _ => malformed_records += 1,
            }
        }
        let mut records = records.into_iter();
        let header = records
            .next()
            .and_then(header_from_json)
            .ok_or(SessionError::InvalidHeader)?;
        let mut session = Session {
            header,
            title_slot,
            entries: Vec::new(),
            index: HashMap::new(),
            leaf: None,
            file: None,
            path: None,
            malformed_records,
        };
        for record in records {
            match entry_from_json(record) {
                Some(entry) => {
                    session
                        .index
                        .insert(entry.id.clone(), session.entries.len());
                    session.entries.push(entry);
                }
                None => session.malformed_records += 1,
            }
        }
        session.leaf = session.resolve_leaf();
        Ok(session)
    }

    pub fn header(&self) -> &SessionHeader {
        &self.header
    }

    pub fn id(&self) -> &str {
        &self.header.id
    }

    pub fn entries(&self) -> &[SessionEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&SessionEntry> {
        self.index.get(id).map(|&at| &self.entries[at])
    }

    pub fn leaf_id(&self) -> Option<&str> {
        self.leaf.as_deref()
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn malformed_records(&self) -> usize {
        self.malformed_records
    }

    /// Moves the active leaf; the next entry branches from `id`. `None`
    /// starts over from an empty conversation.
    pub fn branch(&mut self, id: Option<&str>) -> bool {
        match id {
            Some(id) if !self.index.contains_key(id) => false,
            _ => {
                self.leaf = id.map(str::to_owned);
                true
            }
        }
    }

    /// Entries from the root to `leaf`.
    pub fn path_to(&self, leaf: Option<&str>) -> Vec<&SessionEntry> {
        let mut path = Vec::new();
        let mut current = leaf.and_then(|id| self.get(id));
        while let Some(entry) = current {
            if path.len() > self.entries.len() {
                break; // a cycle in a damaged file
            }
            path.push(entry);
            current = entry.parent_id.as_deref().and_then(|id| self.get(id));
        }
        path.reverse();
        path
    }

    /// Entries on the active branch.
    pub fn path(&self) -> Vec<&SessionEntry> {
        self.path_to(self.leaf.as_deref())
    }

    /// The conversation on the active branch: the latest compaction's summary,
    /// the history it kept, then everything after it (omp
    /// `buildSessionContext`).
    pub fn context(&self) -> SessionContext {
        let path = self.path();
        let compaction = path
            .iter()
            .rposition(|entry| matches!(entry.kind, EntryKind::Compaction { .. }));
        let mut context = SessionContext::default();
        let push = |context: &mut SessionContext, entry: &SessionEntry| {
            if let EntryKind::Message(message) = &entry.kind {
                context.messages.push(message.clone());
            }
        };
        let Some(at) = compaction else {
            for entry in &path {
                push(&mut context, entry);
            }
            return context;
        };
        let entry = path[at];
        if let EntryKind::Compaction {
            summary,
            first_kept_entry_id,
            tokens_before,
        } = &entry.kind
        {
            context.messages.push(AgentMessage::CompactionSummary {
                summary: summary.clone(),
                tokens_before: *tokens_before,
                timestamp: parse_iso(&entry.timestamp).unwrap_or(0),
            });
            if let Some(first_kept) = path[..at]
                .iter()
                .position(|entry| &entry.id == first_kept_entry_id)
            {
                for kept in &path[first_kept..at] {
                    push(&mut context, kept);
                }
            }
        }
        context.usage_floor = context.messages.len();
        for entry in &path[at + 1..] {
            push(&mut context, entry);
        }
        context
    }

    /// Appends an entry under the active leaf and makes it the leaf.
    pub fn append(&mut self, kind: EntryKind) -> io::Result<String> {
        let id = self.fresh_id();
        let entry = SessionEntry {
            id: id.clone(),
            parent_id: self.leaf.clone(),
            timestamp: iso(now_ms()),
            kind,
            extra: Map::new(),
        };
        if let Some(file) = &mut self.file {
            file.write_all(format!("{}\n", entry_json(&entry)).as_bytes())?;
            file.flush()?;
        }
        self.index.insert(id.clone(), self.entries.len());
        self.entries.push(entry);
        self.leaf = Some(id.clone());
        Ok(id)
    }

    pub fn append_message(&mut self, message: &AgentMessage) -> io::Result<String> {
        self.append(EntryKind::Message(message.clone()))
    }

    /// The whole session as JSONL, exactly as [`Session::create`] and
    /// [`Session::append`] write it.
    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        if let Some(slot) = &self.title_slot {
            out.push_str(slot);
            out.push('\n');
        }
        out.push_str(&header_json(&self.header).to_string());
        out.push('\n');
        for entry in &self.entries {
            out.push_str(&entry_json(entry).to_string());
            out.push('\n');
        }
        out
    }

    /// omp `resolveSessionLeafId`: the last entry selects itself unless it
    /// recorded another active leaf; a recorded leaf that no longer exists
    /// falls back to the newest entry that selects itself.
    fn resolve_leaf(&self) -> Option<String> {
        let last = self.entries.last()?;
        match recorded_leaf(last) {
            None => Some(last.id.clone()),
            Some(None) => None,
            Some(Some(leaf)) if self.index.contains_key(&leaf) => Some(leaf),
            Some(Some(_)) => self
                .entries
                .iter()
                .rev()
                .find(|entry| recorded_leaf(entry).is_none())
                .map(|entry| entry.id.clone()),
        }
    }

    /// omp `generateId`: the last eight hex digits of a UUID, unique here.
    fn fresh_id(&self) -> String {
        loop {
            let uuid = uuid::Uuid::new_v4().simple().to_string();
            let id = uuid[uuid.len() - 8..].to_owned();
            if !self.index.contains_key(&id) {
                return id;
            }
        }
    }
}

/// `Some(leaf)` when the entry recorded the leaf active when it was written.
fn recorded_leaf(entry: &SessionEntry) -> Option<Option<String>> {
    match entry.extra.get("activeLeafId")? {
        Value::String(id) if *id == entry.id => None,
        Value::String(id) => Some(Some(id.clone())),
        _ => Some(None),
    }
}

fn header_json(header: &SessionHeader) -> Value {
    let mut object = Map::new();
    object.insert("type".into(), "session".into());
    object.insert("version".into(), header.version.into());
    object.insert("id".into(), header.id.clone().into());
    object.insert("timestamp".into(), header.timestamp.clone().into());
    object.insert("cwd".into(), header.cwd.clone().into());
    if let Some(parent) = &header.parent_session {
        object.insert("parentSession".into(), parent.clone().into());
    }
    for (key, value) in &header.extra {
        object.insert(key.clone(), value.clone());
    }
    Value::Object(object)
}

fn header_from_json(mut object: Map<String, Value>) -> Option<SessionHeader> {
    if object.get("type").and_then(Value::as_str) != Some("session") {
        return None;
    }
    object.remove("type");
    let id = take_string(&mut object, "id")?;
    Some(SessionHeader {
        id,
        version: object
            .remove("version")
            .and_then(|v| v.as_u64())
            .unwrap_or(1),
        timestamp: take_string(&mut object, "timestamp").unwrap_or_default(),
        cwd: take_string(&mut object, "cwd").unwrap_or_default(),
        parent_session: take_string(&mut object, "parentSession"),
        extra: object,
    })
}

fn take_string(object: &mut Map<String, Value>, key: &str) -> Option<String> {
    match object.remove(key) {
        Some(Value::String(text)) => Some(text),
        Some(other) => {
            object.insert(key.to_owned(), other);
            None
        }
        None => None,
    }
}

fn entry_json(entry: &SessionEntry) -> Value {
    let mut object = Map::new();
    object.insert("type".into(), entry.kind.entry_type().into());
    object.insert("id".into(), entry.id.clone().into());
    object.insert(
        "parentId".into(),
        entry.parent_id.clone().map_or(Value::Null, Value::String),
    );
    object.insert("timestamp".into(), entry.timestamp.clone().into());
    match &entry.kind {
        EntryKind::Message(message) => {
            object.insert("message".into(), message.to_json());
        }
        EntryKind::Compaction {
            summary,
            first_kept_entry_id,
            tokens_before,
        } => {
            object.insert("summary".into(), summary.clone().into());
            object.insert(
                "firstKeptEntryId".into(),
                first_kept_entry_id.clone().into(),
            );
            object.insert("tokensBefore".into(), (*tokens_before).into());
        }
        EntryKind::ModelChange {
            model,
            role,
            fallback,
        } => {
            object.insert("model".into(), model.clone().into());
            if let Some(role) = role {
                object.insert("role".into(), role.clone().into());
            }
            if let Some(cause) = fallback {
                object.insert("resolvedModelIsFallback".into(), true.into());
                let mut cause_json = Map::new();
                cause_json.insert("from".into(), cause.from.clone().into());
                cause_json.insert("trigger".into(), cause.trigger.clone().into());
                if let Some(reason) = &cause.reason {
                    cause_json.insert("reason".into(), reason.clone().into());
                }
                object.insert("fallback".into(), Value::Object(cause_json));
            }
        }
        EntryKind::ThinkingLevelChange { thinking_level } => {
            object.insert(
                "thinkingLevel".into(),
                thinking_level.clone().map_or(Value::Null, Value::String),
            );
        }
        EntryKind::ModelUsage {
            purpose,
            role,
            api,
            provider,
            model,
            usage,
            stop_reason,
        } => {
            object.insert("purpose".into(), purpose.clone().into());
            if let Some(role) = role {
                object.insert("role".into(), role.clone().into());
            }
            object.insert("api".into(), api.clone().into());
            object.insert("provider".into(), provider.clone().into());
            object.insert("model".into(), model.clone().into());
            object.insert("usage".into(), usage_json(usage));
            object.insert("stopReason".into(), stop_reason.as_str().into());
        }
        EntryKind::Label { target_id, label } => {
            object.insert("targetId".into(), target_id.clone().into());
            if let Some(label) = label {
                object.insert("label".into(), label.clone().into());
            }
        }
        EntryKind::Other { fields, .. } => {
            for (key, value) in fields {
                object.insert(key.clone(), value.clone());
            }
        }
    }
    for (key, value) in &entry.extra {
        object.insert(key.clone(), value.clone());
    }
    Value::Object(object)
}

fn entry_from_json(mut object: Map<String, Value>) -> Option<SessionEntry> {
    let entry_type = take_string(&mut object, "type")?;
    let id = take_string(&mut object, "id")?;
    let parent_id = match object.remove("parentId") {
        Some(Value::String(parent)) => Some(parent),
        _ => None,
    };
    let timestamp = take_string(&mut object, "timestamp").unwrap_or_default();
    let fields = object.clone();
    let kind =
        parse_kind(&entry_type, &mut object).unwrap_or(EntryKind::Other { entry_type, fields });
    let extra = match kind {
        EntryKind::Other { .. } => Map::new(),
        _ => object,
    };
    Some(SessionEntry {
        id,
        parent_id,
        timestamp,
        kind,
        extra,
    })
}

/// The typed form of a known entry; consumed fields leave `object`, which
/// keeps the rest. `None` keeps the entry verbatim.
fn parse_kind(entry_type: &str, object: &mut Map<String, Value>) -> Option<EntryKind> {
    match entry_type {
        "message" => {
            let message = AgentMessage::from_json(object.get("message")?).ok()?;
            object.remove("message");
            Some(EntryKind::Message(message))
        }
        "compaction" => {
            let tokens_before = object.get("tokensBefore").and_then(Value::as_u64)?;
            let summary = object.get("summary")?.as_str()?.to_owned();
            let first_kept_entry_id = object.get("firstKeptEntryId")?.as_str()?.to_owned();
            for key in ["summary", "firstKeptEntryId", "tokensBefore"] {
                object.remove(key);
            }
            Some(EntryKind::Compaction {
                summary,
                first_kept_entry_id,
                tokens_before,
            })
        }
        "model_change" => {
            let model = take_string(object, "model")?;
            let role = take_string(object, "role");
            let fallback = match object.get("resolvedModelIsFallback") {
                Some(Value::Bool(true)) => {
                    let cause = object.get("fallback").and_then(Value::as_object);
                    let field = |key: &str| {
                        cause
                            .and_then(|cause| cause.get(key))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    };
                    let parsed = FallbackCause {
                        from: field("from").unwrap_or_default(),
                        trigger: field("trigger").unwrap_or_default(),
                        reason: field("reason"),
                    };
                    object.remove("resolvedModelIsFallback");
                    object.remove("fallback");
                    Some(parsed)
                }
                _ => None,
            };
            Some(EntryKind::ModelChange {
                model,
                role,
                fallback,
            })
        }
        "thinking_level_change" => {
            let thinking_level = match object.remove("thinkingLevel") {
                Some(Value::String(level)) => Some(level),
                _ => None,
            };
            Some(EntryKind::ThinkingLevelChange { thinking_level })
        }
        "model_usage" => {
            let usage = usage_from_json(object.get("usage")).ok()?;
            let stop_reason = serde_json::from_value(object.get("stopReason")?.clone()).ok()?;
            let kind = EntryKind::ModelUsage {
                purpose: object.get("purpose")?.as_str()?.to_owned(),
                role: object
                    .get("role")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                api: object.get("api")?.as_str()?.to_owned(),
                provider: object.get("provider")?.as_str()?.to_owned(),
                model: object.get("model")?.as_str()?.to_owned(),
                usage,
                stop_reason,
            };
            for key in [
                "purpose",
                "role",
                "api",
                "provider",
                "model",
                "usage",
                "stopReason",
            ] {
                object.remove(key);
            }
            Some(kind)
        }
        "label" => {
            let target_id = take_string(object, "targetId")?;
            let label = take_string(object, "label");
            Some(EntryKind::Label { target_id, label })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_entries_and_fields_survive_a_round_trip() {
        let content = concat!(
            r#"{"type":"session","version":3,"id":"s1","timestamp":"2026-11-25T00:00:00.000Z","cwd":"/pack","origin":"chrome"}"#,
            "\n",
            r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-11-25T00:00:01.000Z","message":{"role":"user","content":"hi","timestamp":1},"runtime":{"v":"1"}}"#,
            "\n",
            r#"{"type":"ttsr_injection","id":"a2","parentId":"a1","timestamp":"2026-11-25T00:00:02.000Z","injectedRules":["x"]}"#,
            "\n",
            r#"{"type":"message","id":"a3","parentId":"a2","timestamp":"2026-11-25T00:00:03.000Z","message":{"role":"bashExecution","command":"ls"}}"#,
            "\n",
            "not json\n",
        );
        let session = Session::parse(content).unwrap();
        assert_eq!(session.malformed_records(), 1);
        assert_eq!(session.leaf_id(), Some("a3"));
        assert_eq!(session.header().extra["origin"], "chrome");
        assert_eq!(session.entries()[0].extra["runtime"]["v"], "1");
        assert_eq!(session.context().messages.len(), 1);
        let rewritten = Session::parse(&session.to_jsonl()).unwrap();
        assert_eq!(rewritten.entries(), session.entries());
        assert_eq!(rewritten.header(), session.header());
    }

    #[test]
    fn a_recorded_leaf_wins_over_the_last_entry() {
        let mut session = Session::in_memory("/");
        let first = session.append_message(&AgentMessage::user("one")).unwrap();
        session.append_message(&AgentMessage::user("two")).unwrap();
        assert!(session.branch(Some(&first)));
        session
            .append_message(&AgentMessage::user("three"))
            .unwrap();
        let texts: Vec<String> = session
            .context()
            .messages
            .iter()
            .map(|message| message.to_json()["content"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(texts, ["one", "three"]);
        let mut late = session.entries().last().unwrap().clone();
        late.id = "late".into();
        late.extra
            .insert("activeLeafId".into(), first.clone().into());
        let mut reread = Session::parse(&session.to_jsonl()).unwrap();
        reread.index.insert(late.id.clone(), reread.entries.len());
        reread.entries.push(late);
        assert_eq!(reread.resolve_leaf().as_deref(), Some(first.as_str()));
    }
}
