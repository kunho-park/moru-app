//! The `moru.lock` a published pack was uploaded with (contract v8), so an
//! update of the pack can start from it. Reading it is not a download: no
//! counter on the site moves.

use std::time::Duration;

use reqwest::header::LOCATION;

use crate::{
    CancellationToken, Operation, WebClient, WebError, is_loopback, network_failure, protocol, run,
    safe_url, status_failure,
};

/// What the upload accepts for a lock.
const MAX_LOCK_BYTES: usize = 64 * 1024 * 1024;
const LOCK_TIMEOUT: Duration = Duration::from_secs(120);

impl WebClient {
    /// The lock of `pack_id`'s latest version; `None` when the site has no
    /// lock for it or no such published pack. Unauthenticated: the request
    /// names the pack and nothing else.
    pub async fn pack_lock(
        &self,
        pack_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, WebError> {
        run(cancel, async {
            if pack_id.is_empty()
                || pack_id.len() > 64
                || !pack_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            {
                return Err(WebError::InvalidInput("invalid pack id"));
            }
            let operation = Operation::ReadLock;
            let response = self
                .http
                .get(self.endpoint(&format!("/api/packs/{pack_id}/lock")))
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
                .ok_or_else(|| protocol(operation, "the lock redirect has no location"))?;
            let url = self
                .origin
                .join(location)
                .map_err(|_| protocol(operation, "invalid lock location"))?;
            if !safe_url(&url) || is_loopback(&url) != self.local {
                return Err(protocol(operation, "invalid lock location"));
            }
            // A presigned query is the URL's only authorization; nothing of
            // ours goes with it.
            let mut response = self
                .http
                .get(url)
                .timeout(LOCK_TIMEOUT)
                .send()
                .await
                .map_err(|error| network_failure(operation, &error))?;
            if !response.status().is_success() {
                return Err(status_failure(operation, &response));
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAX_LOCK_BYTES as u64)
            {
                return Err(protocol(operation, "the lock exceeded the size limit"));
            }
            let mut data = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| network_failure(operation, &error))?
            {
                if data.len() + chunk.len() > MAX_LOCK_BYTES {
                    return Err(protocol(operation, "the lock exceeded the size limit"));
                }
                data.extend_from_slice(&chunk);
            }
            String::from_utf8(data)
                .map(Some)
                .map_err(|_| protocol(operation, "the lock is not UTF-8 text"))
        })
        .await
    }
}
