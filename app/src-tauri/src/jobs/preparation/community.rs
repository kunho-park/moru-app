//! moru.gg's settled community terms, taken in by the run that builds a job's
//! glossary. A pair is read at most once every six hours and only for a few
//! seconds; whatever goes wrong is logged and the job goes on with the terms
//! it already has. The store keeps the person's manual rows above these.

use std::fs;
use std::io;
use std::time::Duration;

use moru_cli::desktop::snapshot_url_allowed;
use moru_core::glossary::community::{self, HttpReply, MAX_SNAPSHOT_BYTES, SnapshotHttp};
use moru_core::glossary::{GlossaryStore, LangPair};
use moru_translate::JobControl;
use moru_translate::job::now_ms;
use serde::de::IgnoredAny;
use tokio::runtime::Handle;
use tokio::time::Instant;
use url::Url;

use crate::toolbox::{sync_origin, tool_data_scope};
use crate::{VERSION, Workbench, detail};

#[cfg(test)]
mod tests;

/// A pair read within this long is not read again.
const INTERVAL_MS: u64 = 6 * 60 * 60 * 1000;
/// Every request of one sync together.
const BUDGET: Duration = Duration::from_secs(10);

/// Take in the pair's community terms when they are due. Never fails the job.
pub(super) fn refresh(wb: &Workbench, pair: &LangPair, control: &JobControl, runtime: &Handle) {
    if let Err(error) = sync_due(wb, pair, control, runtime, BUDGET) {
        eprintln!("warning: community terms for {pair} were not updated: {error}");
    }
}

fn sync_due(
    wb: &Workbench,
    pair: &LangPair,
    control: &JobControl,
    runtime: &Handle,
    budget: Duration,
) -> Result<(), String> {
    // A QA host without a web service has nothing to read.
    let Ok(origin) = sync_origin(wb, None) else {
        return Ok(());
    };
    if control.is_stopping() {
        return Ok(());
    }
    // The glossary and memory tools write the same files.
    let _writer = tool_data_scope(wb, &wb.0.data)?;
    let memory = moru_runtime::open_memory(&wb.0.data)?;
    let key = synced_meta(pair);
    let now = now_ms();
    let last = memory.get_meta(&key).map_err(detail)?;
    if last
        .and_then(|at| at.parse::<u64>().ok())
        .is_some_and(|at| at <= now && now - at < INTERVAL_MS)
    {
        return Ok(());
    }
    let store = GlossaryStore::new(wb.0.data.join("glossaries"));
    readable(&store, pair)?;
    let http = Snapshots::new(&origin, control, runtime, budget)?;
    let synced = community::sync(&http, &origin, pair, &store, &memory);
    // A stop is no attempt: the next run reads the pair again.
    if synced.is_err() && control.is_stopping() {
        return Ok(());
    }
    memory.set_meta(&key, &now.to_string()).map_err(detail)?;
    synced.map(drop).map_err(detail)
}

/// `tm_meta` key of a pair's last read in Unix milliseconds, beside the
/// snapshot versions the sync keeps there.
fn synced_meta(pair: &LangPair) -> String {
    format!("community_synced_ms:{}:{}", pair.source, pair.target)
}

/// The store reads a document it cannot parse as empty, and a sync would then
/// save the community rows alone over the person's. Leave it for them to fix.
fn readable(store: &GlossaryStore, pair: &LangPair) -> Result<(), String> {
    let path = store.path(pair).map_err(detail)?;
    match fs::read(&path) {
        Ok(text) if serde_json::from_slice::<IgnoredAny>(&text).is_err() => Err(format!(
            "{} could not be read, so it was left as it is",
            path.display()
        )),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(detail(error)),
        _ => Ok(()),
    }
}

/// Count `pair` as just read, for runs that are about something else.
#[cfg(test)]
pub(in crate::jobs) fn mark_synced(wb: &Workbench, pair: &LangPair) {
    moru_runtime::open_memory(&wb.0.data)
        .unwrap()
        .set_meta(&synced_meta(pair), &now_ms().to_string())
        .unwrap();
}

/// One sync's GETs: only the hosts a desktop sync trusts, cut short by the
/// job's stop or the sync's deadline.
struct Snapshots<'a> {
    client: reqwest::Client,
    origin: Url,
    control: &'a JobControl,
    runtime: &'a Handle,
    deadline: Instant,
}

impl<'a> Snapshots<'a> {
    fn new(
        origin: &str,
        control: &'a JobControl,
        runtime: &'a Handle,
        budget: Duration,
    ) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(format!("moru/{VERSION}"))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(detail)?;
        Ok(Self {
            client,
            origin: Url::parse(origin).map_err(detail)?,
            control,
            runtime,
            deadline: Instant::now() + budget,
        })
    }
}

impl SnapshotHttp for Snapshots<'_> {
    fn get(&self, url: &str) -> Result<HttpReply, String> {
        let url = Url::parse(url).map_err(detail)?;
        if !snapshot_url_allowed(&self.origin, &url) {
            return Err("The manifest pointed outside the approved snapshot origins.".into());
        }
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                () = self.control.stopped() => Err("stopped".into()),
                () = tokio::time::sleep_until(self.deadline) => Err("out of time".into()),
                reply = read(&self.client, url) => reply,
            }
        })
    }
}

async fn read(client: &reqwest::Client, url: Url) -> Result<HttpReply, String> {
    let mut response = client.get(url).send().await.map_err(detail)?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(detail)? {
        if body.len() + chunk.len() > MAX_SNAPSHOT_BYTES {
            return Err("The snapshot is larger than its size cap.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HttpReply { status, body })
}
