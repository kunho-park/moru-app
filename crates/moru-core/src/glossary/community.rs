//! Pull moru.gg's published glossary and shared-TM snapshots (web-api v8).
//!
//! `GET {web}/api/{glossary|tm}/manifest?lang={target}&source={source}`
//! returns a few-KB manifest `{version, hash, size, url, entry_count}`; the
//! gzip JSON body is fetched straight from R2. A 404 manifest means nothing
//! is published for the pair: a clean no-op. An unchanged version costs the
//! manifest request only.
//!
//! Glossary entries land in the pair's [`GlossaryStore`] document: `scope ==
//! "vanilla"` rows as vanilla, everything else as community. Each sync
//! replaces both wholesale and leaves manual/extracted rows untouched. TM
//! snapshots exist for English sources only; their rows go into the
//! [`Tm`] as `community` rows under the shared version.

use std::fmt;
use std::io::Read;

use serde::Deserialize;
use serde_json::Value;

use super::store::{StoreError, is_locale};
use super::{GlossaryStore, LangPair, TermOrigin, TermRule, normalize_key_scope};
use crate::tm::{self, COMMUNITY_ORIGIN, SHARED_VERSION, Tm, TmError};

/// Snapshot bodies are a few MB; a hard cap against a bad URL.
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

/// The source locale every pre-v8 snapshot meant.
pub const DEFAULT_SOURCE: &str = "en_us";

/// One HTTP response, body fully read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The GETs the sync needs; the CLI backs it with a real client, tests with
/// a fake server.
pub trait SnapshotHttp {
    /// GET `url`; `Err` only for transport failures, any status is a reply.
    /// Implementations should stop reading past [`MAX_SNAPSHOT_BYTES`].
    fn get(&self, url: &str) -> Result<HttpReply, String>;
}

#[derive(Debug)]
pub enum SyncError {
    Http { url: String, message: String },
    Status { url: String, status: u16 },
    Body { url: String, message: String },
    InvalidLocale(String),
    Store(StoreError),
    Tm(TmError),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Http { url, message } => write!(f, "GET {url}: {message}"),
            SyncError::Status { url, status } => write!(f, "GET {url}: HTTP {status}"),
            SyncError::Body { url, message } => write!(f, "{url}: {message}"),
            SyncError::InvalidLocale(locale) => {
                write!(f, "not a Minecraft locale code: {locale:?}")
            }
            SyncError::Store(error) => error.fmt(f),
            SyncError::Tm(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<StoreError> for SyncError {
    fn from(error: StoreError) -> Self {
        SyncError::Store(error)
    }
}

impl From<TmError> for SyncError {
    fn from(error: TmError) -> Self {
        SyncError::Tm(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotKind {
    Glossary,
    Tm,
}

impl SnapshotKind {
    fn path(self) -> &'static str {
        match self {
            SnapshotKind::Glossary => "glossary",
            SnapshotKind::Tm => "tm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SnapshotManifest {
    pub version: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub size: u64,
    pub url: String,
    #[serde(default)]
    pub entry_count: Option<u64>,
}

/// What one kind's sync did; `None` in [`SyncReport`] = nothing published.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KindReport {
    pub version: String,
    /// Rows merged this time; 0 when the version was unchanged.
    pub merged: usize,
    /// `entry_count` the manifest announced.
    pub entries: u64,
    pub updated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct SyncReport {
    pub glossary: Option<KindReport>,
    pub tm: Option<KindReport>,
}

/// The manifest URL of `kind` for `pair`.
pub fn manifest_url(base: &str, kind: SnapshotKind, pair: &LangPair) -> String {
    format!(
        "{}/api/{}/manifest?lang={}&source={}",
        base.trim_end_matches('/'),
        kind.path(),
        pair.target,
        pair.source
    )
}

fn fetch_manifest(
    http: &dyn SnapshotHttp,
    base: &str,
    kind: SnapshotKind,
    pair: &LangPair,
) -> Result<Option<SnapshotManifest>, SyncError> {
    let url = manifest_url(base, kind, pair);
    let reply = http.get(&url).map_err(|message| SyncError::Http {
        url: url.clone(),
        message,
    })?;
    match reply.status {
        404 => Ok(None),
        200..=299 => serde_json::from_slice(&reply.body)
            .map(Some)
            .map_err(|error| SyncError::Body {
                url,
                message: format!("manifest: {error}"),
            }),
        status => Err(SyncError::Status { url, status }),
    }
}

/// Download and decode a snapshot body into its entries: a gzip (or plain)
/// JSON array, or the `{"entries": [...]}` object moru.gg publishes.
fn fetch_entries(http: &dyn SnapshotHttp, url: &str) -> Result<Vec<Value>, SyncError> {
    let body_error = |message: String| SyncError::Body {
        url: url.to_owned(),
        message,
    };
    let reply = http.get(url).map_err(|message| SyncError::Http {
        url: url.to_owned(),
        message,
    })?;
    if !(200..=299).contains(&reply.status) {
        return Err(SyncError::Status {
            url: url.to_owned(),
            status: reply.status,
        });
    }
    if reply.body.len() > MAX_SNAPSHOT_BYTES {
        return Err(body_error("snapshot body exceeds size cap".to_owned()));
    }
    let raw = if reply.body.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(reply.body.as_slice())
            .take(MAX_SNAPSHOT_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|error| body_error(format!("gzip: {error}")))?;
        if out.len() > MAX_SNAPSHOT_BYTES {
            return Err(body_error("snapshot body exceeds size cap".to_owned()));
        }
        out
    } else {
        reply.body
    };
    match serde_json::from_slice::<Value>(&raw).map_err(|error| body_error(error.to_string()))? {
        Value::Array(entries) => Ok(entries),
        Value::Object(mut map) => match map.remove("entries") {
            Some(Value::Array(entries)) => Ok(entries),
            _ => Err(body_error("snapshot body has no entries list".to_owned())),
        },
        _ => Err(body_error("snapshot body has no entries list".to_owned())),
    }
}

fn text(entry: &Value, field: &str) -> Option<String> {
    entry
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn key_scope(entry: &Value) -> Vec<String> {
    let patterns = entry
        .get("key_scope")
        .and_then(Value::as_array)
        .map(|patterns| {
            patterns
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    normalize_key_scope(patterns)
}

/// Snapshot glossary entries as store rows for `pair`. An entry for
/// another source language is dropped: before v8 none carried
/// `source_lang` and every one was English.
pub fn glossary_rows(entries: &[Value], pair: &LangPair) -> Vec<TermRule> {
    entries
        .iter()
        .filter(|entry| {
            let source_lang = entry
                .get("source_lang")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_SOURCE);
            source_lang == pair.source
        })
        .filter_map(|entry| {
            let origin = match entry.get("scope").and_then(Value::as_str) {
                Some("vanilla") => TermOrigin::Vanilla,
                _ => TermOrigin::Community,
            };
            Some(
                TermRule::new(text(entry, "source")?, text(entry, "target")?, origin)
                    .with_scope(key_scope(entry)),
            )
        })
        .collect()
}

/// One pull for `pair`: glossary, then (English sources only) shared TM.
pub fn sync(
    http: &dyn SnapshotHttp,
    base: &str,
    pair: &LangPair,
    store: &GlossaryStore,
    memory: &Tm,
) -> Result<SyncReport, SyncError> {
    for locale in [&pair.source, &pair.target] {
        if !is_locale(locale) {
            return Err(SyncError::InvalidLocale(locale.clone()));
        }
    }
    let mut report = SyncReport::default();

    if let Some(manifest) = fetch_manifest(http, base, SnapshotKind::Glossary, pair)? {
        let meta = tm::glossary_version_meta(pair);
        let mut merged = 0;
        let updated = memory.get_meta(&meta)?.as_deref() != Some(manifest.version.as_str());
        if updated {
            let rows = glossary_rows(&fetch_entries(http, &manifest.url)?, pair);
            merged = rows.len();
            store.replace_server_rows(pair, rows)?;
            memory.set_meta(&meta, &manifest.version)?;
        }
        report.glossary = Some(KindReport {
            entries: manifest.entry_count.unwrap_or(0),
            version: manifest.version,
            merged,
            updated,
        });
    }

    if pair.source == DEFAULT_SOURCE
        && let Some(manifest) = fetch_manifest(http, base, SnapshotKind::Tm, pair)?
    {
        let meta = tm::shared_version_meta(pair);
        let mut merged = 0;
        let updated = memory.get_meta(&meta)?.as_deref() != Some(manifest.version.as_str());
        if updated {
            let entries = fetch_entries(http, &manifest.url)?;
            // A scope keeps a reading out of key spaces it was never
            // approved for; store_many takes one scope per call.
            let mut by_scope: indexmap::IndexMap<Vec<String>, Vec<(String, String)>> =
                indexmap::IndexMap::new();
            for entry in &entries {
                if let (Some(source), Some(target)) = (text(entry, "source"), text(entry, "target"))
                {
                    by_scope
                        .entry(key_scope(entry))
                        .or_default()
                        .push((source, target));
                }
            }
            for (scope, items) in by_scope {
                merged +=
                    memory.store_many(pair, items, SHARED_VERSION, COMMUNITY_ORIGIN, &scope)?;
            }
            memory.set_meta(&meta, &manifest.version)?;
        }
        report.tm = Some(KindReport {
            entries: manifest.entry_count.unwrap_or(0),
            version: manifest.version,
            merged,
            updated,
        });
    }

    Ok(report)
}
