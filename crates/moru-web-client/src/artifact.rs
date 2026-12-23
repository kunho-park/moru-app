use std::collections::HashMap;
use std::io::{self, SeekFrom};
use std::path::Path;
use std::time::Duration;

use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Response, Url};
use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::{
    Operation, WebClient, WebError, encode, io_failure, is_loopback, network_failure, protocol,
    read_response, safe_url, status_failure,
};

pub(crate) const FILE_CHUNK: usize = 64 * 1024;
const FILE_TIMEOUT: Duration = Duration::from_secs(600);
const IN_FLIGHT_PUTS: usize = 6;
const MAX_ARCHIVE_BYTES: u64 = 500 * 1024 * 1024;
const MAX_LOCK_BYTES: u64 = 64 * 1024 * 1024;
const GZIP: [u8; 2] = [0x1f, 0x8b];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    ResourcePack,
    Overrides,
    ResourcePackBilingual,
    OverridesBilingual,
    MoruLock,
    MapPatch,
}

impl ArtifactKind {
    fn is_archive(self) -> bool {
        !matches!(self, Self::MoruLock | Self::MapPatch)
    }

    /// How a site that does not know the kind refuses its slot.
    fn refusal(self) -> Option<&'static str> {
        match self {
            Self::MoruLock => Some("unknown file kind: moru_lock"),
            Self::MapPatch => Some("unknown file kind: map_patch"),
            _ => None,
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::ResourcePack => "resource_pack.zip",
            Self::Overrides => "overrides.zip",
            Self::ResourcePackBilingual => "resource_pack_bilingual.zip",
            Self::OverridesBilingual => "overrides_bilingual.zip",
            Self::MoruLock => "moru.lock",
            Self::MapPatch => "map_patch.moru-map",
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::MoruLock => "application/json",
            Self::MapPatch => "application/gzip",
            _ => "application/zip",
        }
    }

    fn byte_limit(self) -> u64 {
        match self {
            Self::MoruLock => MAX_LOCK_BYTES,
            Self::MapPatch => crate::maps::MAX_PATCH_BYTES,
            _ => MAX_ARCHIVE_BYTES,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SlotId {
    kind: ArtifactKind,
    group: Option<usize>,
}

pub(crate) struct Artifact {
    id: SlotId,
    file: File,
    size: u64,
    sha256: [u8; 32],
}

pub(crate) async fn prepare(
    kind: ArtifactKind,
    group: Option<usize>,
    path: Option<&Path>,
    scratch: &mut [u8],
) -> Result<Option<Artifact>, WebError> {
    let Some(path) = path else { return Ok(None) };
    timeout(FILE_TIMEOUT, read_artifact(kind, group, path, scratch))
        .await
        .map_err(|_| WebError::Timeout(Operation::ReadArtifact))?
}

async fn read_artifact(
    kind: ArtifactKind,
    group: Option<usize>,
    path: &Path,
    scratch: &mut [u8],
) -> Result<Option<Artifact>, WebError> {
    let error = |err| io_failure(Operation::ReadArtifact, &err);
    let info = match fs::symlink_metadata(path).await {
        Ok(info) => info,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(error(err)),
    };
    if !info.is_file() {
        return Err(WebError::InvalidInput(
            "an upload artifact is not a regular file",
        ));
    }
    if info.len() == 0 {
        return Ok(None);
    }
    if kind.is_archive()
        && !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err(WebError::InvalidInput(
            "translation archives must be ZIP exports, not mod JARs",
        ));
    }
    let cap = kind.byte_limit();
    let mut file = match File::open(path).await {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(error(err)),
    };
    let opened = file.metadata().await.map_err(error)?;
    if !opened.is_file() || opened.len() != info.len() {
        return Err(WebError::ArtifactChanged);
    }
    if opened.len() > cap {
        return Err(WebError::InvalidInput(
            "an upload artifact exceeds the slot size limit",
        ));
    }
    let mut size = 0;
    let mut hash = Sha256::new();
    if kind == ArtifactKind::MapPatch {
        let mut signature = [0; GZIP.len()];
        file.read_exact(&mut signature).await.map_err(error)?;
        if signature != GZIP {
            return Err(WebError::InvalidInput("a map patch is not gzip data"));
        }
        size = signature.len() as u64;
        hash.update(signature);
    } else if kind.is_archive() {
        let mut signature = [0; 4];
        if opened.len() < signature.len() as u64 {
            return Err(WebError::InvalidInput(
                "an upload artifact is not a ZIP export",
            ));
        }
        file.read_exact(&mut signature).await.map_err(error)?;
        // moru's exporter emits only ordinary ZIPs, with either a first
        // local member or the end-of-directory record for an empty ZIP.
        if signature == *b"PK\x05\x06" && (22..=65_557).contains(&opened.len()) {
            return Ok(None);
        }
        if signature != *b"PK\x03\x04" {
            return Err(WebError::InvalidInput(
                "an upload artifact is not a ZIP export",
            ));
        }
        size = signature.len() as u64;
        hash.update(signature);
    }
    loop {
        let count = file.read(scratch).await.map_err(error)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        if size > opened.len() {
            return Err(WebError::ArtifactChanged);
        }
        hash.update(&scratch[..count]);
    }
    if size != opened.len() {
        return Err(WebError::ArtifactChanged);
    }
    file.seek(SeekFrom::Start(0)).await.map_err(error)?;
    Ok(Some(Artifact {
        id: SlotId { kind, group },
        file,
        size,
        sha256: hash.finalize().into(),
    }))
}

#[derive(Serialize)]
struct SlotsRequest<'a> {
    files: Vec<SlotSpec<'a>>,
}

#[derive(Serialize)]
struct SlotSpec<'a> {
    kind: ArtifactKind,
    size: u64,
    #[serde(serialize_with = "hex_digest")]
    sha256: &'a [u8; 32],
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "group_string"
    )]
    group: Option<usize>,
}

fn hex_digest<S: Serializer>(digest: &&[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = [0u8; 64];
    for (pair, &byte) in encoded.as_chunks_mut::<2>().0.iter_mut().zip(digest.iter()) {
        pair[0] = HEX[(byte >> 4) as usize];
        pair[1] = HEX[(byte & 15) as usize];
    }
    serializer.serialize_str(str::from_utf8(&encoded).expect("ASCII hex"))
}

fn group_string<S: Serializer>(group: &Option<usize>, serializer: S) -> Result<S::Ok, S::Error> {
    match group {
        Some(group) => serializer.collect_str(group),
        None => serializer.serialize_none(),
    }
}

#[derive(Deserialize)]
struct SlotsReply {
    uploads: Vec<SlotReply>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotRejection {
    error: String,
}

pub(crate) enum SlotGrants {
    Ready(Vec<Grant>),
    /// The site is older than one of the kinds asked for.
    Legacy,
}

#[derive(Deserialize)]
struct SlotReply {
    kind: ArtifactKind,
    group: Option<String>,
    object_key: String,
    url: String,
}

pub(crate) struct Grant {
    kind: ArtifactKind,
    object_key: String,
    size: u64,
    url: Url,
}

impl Grant {
    pub(crate) fn registered_file(&self, include_size: bool) -> RegisteredFile<'_> {
        RegisteredFile {
            kind: self.kind,
            object_key: &self.object_key,
            size: include_size.then_some(self.size),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct RegisteredFile<'a> {
    kind: ArtifactKind,
    object_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

impl WebClient {
    pub(crate) async fn slots(&self, artifacts: &[Artifact]) -> Result<SlotGrants, WebError> {
        let files = artifacts
            .iter()
            .map(|file| SlotSpec {
                kind: file.id.kind,
                size: file.size,
                sha256: &file.sha256,
                group: file.id.group,
            })
            .collect();
        let body = encode(&SlotsRequest { files }, 256 * 1024)?;
        let operation = Operation::UploadSlots;
        let response = self
            .post_request("/api/upload-url", body)
            .send()
            .await
            .map_err(|error| network_failure(operation, &error))?;
        let newer = || artifacts.iter().filter_map(|file| file.id.kind.refusal());
        if response.status().as_u16() == 400 && newer().next().is_some() {
            let failure = status_failure(operation, &response);
            if read_response::<SlotRejection>(response, operation, &[400])
                .await
                .is_ok_and(|rejection| newer().any(|refusal| refusal == rejection.error))
            {
                return Ok(SlotGrants::Legacy);
            }
            return Err(failure);
        }
        let reply: SlotsReply = read_response(response, operation, &[200]).await?;
        if reply.uploads.len() != artifacts.len() {
            return Err(protocol(
                Operation::UploadSlots,
                "wrong number of upload slots",
            ));
        }
        let indices: HashMap<_, _> = artifacts
            .iter()
            .enumerate()
            .map(|(index, file)| (file.id, index))
            .collect();
        let mut grants: Vec<Option<Grant>> = std::iter::repeat_with(|| None)
            .take(artifacts.len())
            .collect();
        let mut prefixes = HashMap::new();
        let mut groups = HashMap::new();
        for slot in reply.uploads {
            let group = match slot.group {
                None => None,
                Some(group)
                    if !group.starts_with('0') && group.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    Some(
                        group.parse().map_err(|_| {
                            protocol(Operation::UploadSlots, "invalid upload group")
                        })?,
                    )
                }
                Some(_) => return Err(protocol(Operation::UploadSlots, "invalid upload group")),
            };
            let id = SlotId {
                kind: slot.kind,
                group,
            };
            let Some(&index) = indices.get(&id) else {
                return Err(protocol(Operation::UploadSlots, "unexpected upload slot"));
            };
            if grants[index].is_some() {
                return Err(protocol(Operation::UploadSlots, "duplicate upload slot"));
            }
            let bad_key = || protocol(Operation::UploadSlots, "invalid upload object key");
            let (prefix, file_name) = slot
                .object_key
                .strip_prefix("translations/")
                .and_then(|key| key.split_once('/'))
                .ok_or_else(bad_key)?;
            if prefix.len() != 36
                || !prefix
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
                || file_name != slot.kind.file_name()
            {
                return Err(bad_key());
            }
            let prefix = Uuid::parse_str(prefix).map_err(|_| bad_key())?;
            if prefixes
                .insert(prefix, group)
                .is_some_and(|seen| seen != group)
                || groups
                    .insert(group, prefix)
                    .is_some_and(|seen| seen != prefix)
            {
                return Err(protocol(
                    Operation::UploadSlots,
                    "upload prefixes do not match the groups",
                ));
            }
            let url = Url::parse(&slot.url)
                .map_err(|_| protocol(Operation::UploadSlots, "invalid upload URL"))?;
            if !safe_url(&url)
                || is_loopback(&url) != self.local
                || !url
                    .path()
                    .strip_suffix(&slot.object_key)
                    .is_some_and(|prefix| prefix.ends_with('/'))
            {
                return Err(protocol(Operation::UploadSlots, "invalid upload URL"));
            }
            grants[index] = Some(Grant {
                kind: slot.kind,
                object_key: slot.object_key,
                size: artifacts[index].size,
                url,
            });
        }
        grants
            .into_iter()
            .map(|grant| {
                grant.ok_or_else(|| protocol(Operation::UploadSlots, "missing upload slot"))
            })
            .collect::<Result<_, _>>()
            .map(SlotGrants::Ready)
    }

    pub(crate) async fn put_all(
        &self,
        artifacts: Vec<Artifact>,
        grants: Vec<Grant>,
    ) -> Result<(), WebError> {
        stream::iter(artifacts.into_iter().zip(grants))
            .map(|(file, grant)| self.put(file, grant.url))
            .buffer_unordered(IN_FLIGHT_PUTS)
            .try_for_each(|()| async { Ok(()) })
            .await
    }

    async fn put(&self, artifact: Artifact, url: Url) -> Result<(), WebError> {
        let size = artifact.size;
        let expected_hash = artifact.sha256;
        if artifact
            .file
            .metadata()
            .await
            .map_err(|err| io_failure(Operation::ReadArtifact, &err))?
            .len()
            != size
        {
            return Err(WebError::ArtifactChanged);
        }
        let content_type = artifact.id.kind.content_type();
        let (send_checked, mut checked) = oneshot::channel();
        let mut send_checked = Some(send_checked);
        let mut remaining = size;
        let mut digest = Sha256::new();
        let stream =
            ReaderStream::with_capacity(artifact.file.take(size), FILE_CHUNK).map(move |chunk| {
                let bytes = chunk?;
                digest.update(&bytes);
                remaining -= bytes.len() as u64;
                if remaining == 0 {
                    let actual: [u8; 32] = std::mem::take(&mut digest).finalize().into();
                    let matched = actual == expected_hash;
                    if let Some(sender) = send_checked.take() {
                        let _ = sender.send(matched);
                    }
                    if !matched {
                        return Err(io::Error::other("artifact changed"));
                    }
                }
                Ok(bytes)
            });
        // A slot's query is its only authorization. Never share the API's
        // Authorization or desktop marker (even for a same-origin slot).
        let result = self
            .http
            .put(url)
            .timeout(FILE_TIMEOUT)
            .header(CONTENT_LENGTH, size)
            .header(CONTENT_TYPE, content_type)
            .body(reqwest::Body::wrap_stream(stream))
            .send()
            .await;
        let transmitted = checked.try_recv().ok();
        if transmitted == Some(false) {
            return Err(WebError::ArtifactChanged);
        }
        let response: Response =
            result.map_err(|err| network_failure(Operation::PutArtifact, &err))?;
        if !response.status().is_success() {
            return Err(status_failure(Operation::PutArtifact, &response));
        }
        if transmitted != Some(true) {
            return Err(protocol(
                Operation::PutArtifact,
                "upload ended before the full artifact was sent",
            ));
        }
        Ok(())
    }
}
