//! Files moru.gg hands out through a redirect to its object storage: a
//! pack's `moru.lock` and archives, a map's patch.

use std::time::Duration;

use reqwest::Response;
use reqwest::header::LOCATION;
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::{
    CancellationToken, Operation, WebClient, WebError, io_failure, is_loopback, network_failure,
    protocol, run, safe_url, status_failure,
};

/// What the upload accepts for a lock and for an archive.
const MAX_LOCK_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 500 * 1024 * 1024;
const LOCK_TIMEOUT: Duration = Duration::from_secs(120);
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(600);

/// An archive of a published pack, as players install it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackArchive {
    ResourcePack,
    Overrides,
}

impl WebClient {
    /// The lock of `pack_id`'s latest version, so an update of the pack can
    /// start from it; `None` when the site has no lock for it or no such
    /// published pack. Reading it is not a download: no counter on the site
    /// moves. Unauthenticated: the request names the pack and nothing else.
    pub async fn pack_lock(
        &self,
        pack_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, WebError> {
        run(cancel, async {
            let operation = Operation::ReadLock;
            let path = format!("/api/packs/{}/lock", public_id(pack_id)?);
            let Some(response) = self.stored(&path, None, operation, LOCK_TIMEOUT).await? else {
                return Ok(None);
            };
            let mut data = Vec::new();
            receive(response, operation, MAX_LOCK_BYTES, &mut data).await?;
            String::from_utf8(data)
                .map(Some)
                .map_err(|_| protocol(operation, "the lock is not UTF-8 text"))
        })
        .await
    }

    /// Write `pack_id`'s `archive` into `out` and return its size; `None`
    /// when the pack has none. The site counts one download per person.
    pub async fn pack_archive(
        &self,
        pack_id: &str,
        archive: PackArchive,
        out: &mut (impl AsyncWrite + Unpin),
        cancel: &CancellationToken,
    ) -> Result<Option<u64>, WebError> {
        run(cancel, async {
            let operation = Operation::ReadArchive;
            let path = format!("/api/packs/{}/download", public_id(pack_id)?);
            let query = match archive {
                PackArchive::ResourcePack => ("kind", "resource_pack"),
                PackArchive::Overrides => ("kind", "overrides"),
            };
            let Some(response) = self
                .stored(&path, Some(query), operation, ARCHIVE_TIMEOUT)
                .await?
            else {
                return Ok(None);
            };
            receive(response, operation, MAX_ARCHIVE_BYTES, out)
                .await
                .map(Some)
        })
        .await
    }

    /// The object a route of the site redirects to; `None` for its 404.
    pub(crate) async fn stored(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
        operation: Operation,
        timeout: Duration,
    ) -> Result<Option<Response>, WebError> {
        let mut url = self.endpoint(path);
        if let Some((name, value)) = query {
            url.query_pairs_mut().append_pair(name, value);
        }
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|error| network_failure(operation, &error))?;
        match response.status().as_u16() {
            404 => return Ok(None),
            301 | 302 | 303 | 307 | 308 => {}
            _ => return Err(status_failure(operation, &response)),
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| protocol(operation, "the redirect has no location"))?;
        let url = self
            .origin
            .join(location)
            .map_err(|_| protocol(operation, "invalid redirect location"))?;
        if !safe_url(&url) || is_loopback(&url) != self.local {
            return Err(protocol(operation, "invalid redirect location"));
        }
        // A presigned query is the URL's only authorization; nothing of
        // ours goes with it.
        let response = self
            .http
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| network_failure(operation, &error))?;
        if response.status().is_success() {
            Ok(Some(response))
        } else {
            Err(status_failure(operation, &response))
        }
    }
}

/// An id as moru.gg makes them, safe inside a path.
pub(crate) fn public_id(id: &str) -> Result<&str, WebError> {
    let valid = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if valid {
        Ok(id)
    } else {
        Err(WebError::InvalidInput("invalid pack id"))
    }
}

/// Copy `response` into `out`, at most `limit` bytes; how many came.
pub(crate) async fn receive(
    mut response: Response,
    operation: Operation,
    limit: u64,
    out: &mut (impl AsyncWrite + Unpin),
) -> Result<u64, WebError> {
    let too_large = || protocol(operation, "the file exceeded the size limit");
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(too_large());
    }
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| network_failure(operation, &error))?
    {
        size += chunk.len() as u64;
        if size > limit {
            return Err(too_large());
        }
        out.write_all(&chunk)
            .await
            .map_err(|error| io_failure(operation, &error))?;
    }
    out.flush()
        .await
        .map_err(|error| io_failure(operation, &error))?;
    Ok(size)
}
