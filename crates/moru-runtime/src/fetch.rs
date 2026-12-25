//! Files from the net: no larger than they may be and with the content they
//! are said to have, or none at all.

#[cfg(test)]
pub(crate) mod server;
#[cfg(test)]
mod tests;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use reqwest::{Client, StatusCode, redirect::Policy};
use sha1_smol::Sha1;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::runtime::Runtime;

/// A file as whoever publishes it describes it.
pub(super) struct Remote<'a> {
    /// The same file at each. The next one counts when one fails.
    pub(super) addresses: Vec<String>,
    /// The most it may have where its size isn't known.
    pub(super) limit: usize,
    pub(super) size: Option<u64>,
    pub(super) hash: Option<Hash<'a>>,
}

/// In hexadecimal digits.
#[derive(Clone, Copy)]
pub(super) enum Hash<'a> {
    Sha1(&'a str),
    Sha256(&'a str),
}

impl Hash<'_> {
    pub(super) fn is_of(self, bytes: &[u8]) -> bool {
        match self {
            Self::Sha1(hash) => Sha1::from(bytes)
                .digest()
                .to_string()
                .eq_ignore_ascii_case(hash),
            Self::Sha256(hash) => {
                let digest = Sha256::digest(bytes);
                let digits: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
                digits.eq_ignore_ascii_case(hash)
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Sha1(_) => "SHA-1",
            Self::Sha256(_) => "SHA-256",
        }
    }
}

pub(super) struct Fetcher<'a> {
    client: Client,
    runtime: Runtime,
    stop: &'a dyn Fn() -> bool,
}

impl<'a> Fetcher<'a> {
    /// `patience` is how long one file may take.
    pub(super) fn new(patience: Duration, stop: &'a dyn Fn() -> bool) -> Result<Self, String> {
        let client = Client::builder()
            .user_agent(concat!("moru/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(15))
            .timeout(patience)
            .redirect(Policy::none());
        #[cfg(test)]
        let client = client.no_proxy();
        Ok(Self {
            client: client.build().map_err(|error| error.to_string())?,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?,
            stop,
        })
    }

    /// Do `work`, or `None` when it has to stop before that is done. The work
    /// is dropped with its connections then, so a server that never answers
    /// holds up nothing and nothing is written behind a stopped job.
    pub(super) fn run<T>(&self, work: impl AsyncFnOnce(&Client) -> T) -> Option<T> {
        self.runtime.block_on(async {
            let stopped = async {
                while !(self.stop)() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            tokio::select! {
                biased;
                () = stopped => None,
                done = work(&self.client) => Some(done),
            }
        })
    }
}

impl Remote<'_> {
    pub(super) async fn get(&self, client: &Client) -> Result<Vec<u8>, String> {
        let mut problem = String::new();
        for address in &self.addresses {
            match self.get_from(address, client).await {
                Ok(bytes) => return Ok(bytes),
                Err(reason) => problem = reason,
            }
        }
        Err(problem)
    }

    async fn get_from(&self, address: &str, client: &Client) -> Result<Vec<u8>, String> {
        let limit = self.size.unwrap_or(self.limit as u64);
        if limit > self.limit as u64 {
            return Err("its size exceeds the download limit".to_owned());
        }
        let mut response = client.get(address).send().await.map_err(broken)?;
        if response.status() != StatusCode::OK {
            return Err(format!("HTTP {}", response.status()));
        }
        // Unknown for an answer that came packed; what counts is what is in it.
        let length = response.content_length();
        if let (Some(length), Some(size)) = (length, self.size)
            && length != size
        {
            return Err("response length does not match the expected size".to_owned());
        }
        let too_long = || "response exceeds the download limit".to_owned();
        if length.is_some_and(|length| length > limit) {
            return Err(too_long());
        }
        let mut bytes = Vec::with_capacity(length.or(self.size).unwrap_or(0) as usize);
        while let Some(chunk) = response.chunk().await.map_err(broken)? {
            if (bytes.len() + chunk.len()) as u64 > limit {
                return Err(too_long());
            }
            bytes.extend_from_slice(&chunk);
        }
        if self.size.is_some_and(|size| size != bytes.len() as u64) {
            return Err("download does not have the expected size".to_owned());
        }
        if let Some(hash) = self.hash
            && !hash.is_of(&bytes)
        {
            return Err(format!("{} does not match", hash.name()));
        }
        Ok(bytes)
    }
}

/// Why a request got nowhere. What a person can do something about has fixed
/// words the app translates, like the causes in [`moru_core::cause`].
fn broken(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "no answer in time".to_owned();
    }
    let mut cause: &dyn std::error::Error = &error;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    match error.is_connect() {
        true => format!("no connection ({cause})"),
        false => cause.to_string(),
    }
}

pub(super) fn read_bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds the size limit",
        ));
    }
    Ok(bytes)
}

/// Keep a file for the next time, whole or not at all. When it can't be kept,
/// it is only fetched again.
pub(super) fn remember(path: &Path, bytes: &[u8], stop: &dyn Fn() -> bool) {
    if stop() {
        return;
    }
    let write = || -> io::Result<()> {
        let dir = path.parent().expect("cache files have a parent directory");
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(bytes)?;
        if stop() {
            return Ok(());
        }
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    if let Err(error) = write() {
        moru_core::warn!("could not cache {}: {error}", path.display());
    }
}
