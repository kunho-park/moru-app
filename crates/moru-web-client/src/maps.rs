//! Map translations (contract v11). What goes up is a patch: the translated
//! rows and digests of their source text, never the text or the map.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::header::ACCEPT;
use serde::{Deserialize, Serialize};

use crate::artifact::{self, ArtifactKind, RegisteredFile, SlotGrants};
use crate::stored::{public_id, receive};
use crate::{
    CancellationToken, Operation, PublicModel, WebClient, WebError, encode, privacy, read_json,
    run, validate_languages,
};

/// What the upload accepts for a patch.
pub const MAX_PATCH_BYTES: u64 = 5 * 1024 * 1024;
const PATCH_TIMEOUT: Duration = Duration::from_secs(120);

/// A map's translation as moru.gg lists it.
#[derive(Clone, Default, Serialize)]
pub struct MapMetadata {
    /// The name players know, not a folder.
    #[serde(serialize_with = "privacy::text")]
    pub map_name: String,
    /// The map's own release, only when the map names one.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minecraft_version: Option<String>,
    pub source_lang: String,
    pub target_lang: String,
    /// The digest of the map's text: equal for equal text.
    pub fingerprint: String,
    /// Translated rows in the patch.
    pub rows: usize,
    /// Pictures with translated words, when there are any. The patch has them
    /// by map item, several to a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<NonZeroUsize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<PublicModel>,
    /// What the run cost at API list prices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

pub struct MapUpload {
    pub metadata: MapMetadata,
    pub patch: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MapReceipt {
    pub translation_id: String,
    pub map_slug: String,
    pub url: String,
}

/// Which map a lookup asks for: its fingerprint, its name or both.
#[derive(Clone, Default)]
pub struct MapQuery {
    pub target_lang: String,
    pub source_lang: Option<String>,
    pub fingerprint: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MapMatch {
    /// Made from the same text.
    Fingerprint,
    /// Another release of a map of that name.
    Name,
}

/// A published patch. Which of its rows fit the map on disk is for the
/// digests in it to say.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MapCandidate {
    pub translation_id: String,
    pub map_name: String,
    pub url: String,
    #[serde(rename = "match")]
    pub matched: MapMatch,
    pub version: Option<String>,
    pub minecraft_version: Option<String>,
    pub fingerprint: String,
    pub source_lang: String,
    pub target_lang: String,
    pub model: Option<String>,
    pub rows: Option<u64>,
    pub author: Option<String>,
    pub download_count: u64,
}

#[derive(Deserialize)]
struct LookupReply {
    candidates: Vec<MapCandidate>,
}

#[derive(Serialize)]
struct MapRegistration<'a> {
    #[serde(flatten)]
    metadata: &'a MapMetadata,
    files: Vec<RegisteredFile<'a>>,
}

impl MapMetadata {
    fn validate(&self) -> Result<(), WebError> {
        let fits = |value: Option<&str>, cap: usize| {
            value.is_none_or(|value| value.encode_utf16().count() <= cap)
        };
        validate_languages(Some(&self.source_lang), Some(&self.target_lang))?;
        if self.map_name.trim().is_empty()
            || !fits(Some(&self.map_name), 200)
            || !fits(self.version.as_deref(), 100)
            || !fits(self.minecraft_version.as_deref(), 50)
            || !valid_fingerprint(&self.fingerprint)
            || self.rows == 0
            || self
                .cost_usd
                .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
        {
            return Err(WebError::InvalidInput("invalid map registration metadata"));
        }
        Ok(())
    }
}

fn valid_fingerprint(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":_.-".contains(&byte))
}

impl WebClient {
    /// Upload a patch and register it. The same uploader's patch for the
    /// same map text and languages is updated in place, so a call whose
    /// answer was lost may be sent again. [`WebError::NotOffered`] from a
    /// site that takes no maps yet.
    pub async fn upload_map(
        &self,
        map: &MapUpload,
        cancel: &CancellationToken,
    ) -> Result<MapReceipt, WebError> {
        run(cancel, async {
            map.metadata.validate()?;
            let mut scratch = vec![0; artifact::FILE_CHUNK];
            let Some(patch) =
                artifact::prepare(ArtifactKind::MapPatch, None, Some(&map.patch), &mut scratch)
                    .await?
            else {
                return Err(WebError::NoArtifacts);
            };
            drop(scratch);
            let artifacts = vec![patch];
            let SlotGrants::Ready(grants) = self.slots(&artifacts).await? else {
                return Err(WebError::NotOffered(Operation::RegisterMap));
            };
            let body = encode(
                &MapRegistration {
                    metadata: &map.metadata,
                    files: grants
                        .iter()
                        .map(|grant| grant.registered_file(false))
                        .collect(),
                },
                32 * 1024,
            )?;
            self.put_all(artifacts, grants).await?;
            self.register("/api/maps", body, Operation::RegisterMap)
                .await
        })
        .await
    }

    /// Published patches for a map, the ones made from the same text first.
    /// Read-only and without an account.
    pub async fn map_patches(
        &self,
        query: &MapQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<MapCandidate>, WebError> {
        run(cancel, async {
            validate_languages(query.source_lang.as_deref(), Some(&query.target_lang))?;
            let name = query.name.as_deref().filter(|name| !name.trim().is_empty());
            let fingerprint = query.fingerprint.as_deref();
            if fingerprint.is_some_and(|value| !valid_fingerprint(value))
                || (fingerprint.is_none() && name.is_none())
            {
                return Err(WebError::InvalidInput(
                    "a map fingerprint or name is required",
                ));
            }
            let mut url = self.endpoint("/api/maps/lookup");
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("target_lang", &query.target_lang);
                for (key, value) in [
                    ("source_lang", query.source_lang.as_deref()),
                    ("fingerprint", fingerprint),
                    ("name", name),
                ] {
                    if let Some(value) = value {
                        pairs.append_pair(key, value);
                    }
                }
            }
            let reply: LookupReply = read_json(
                self.http.get(url).header(ACCEPT, "application/json"),
                Operation::MapLookup,
                &[200],
            )
            .await?;
            Ok(reply.candidates)
        })
        .await
    }

    /// A published patch; `None` when the site has it no more.
    pub async fn map_patch(
        &self,
        translation_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, WebError> {
        run(cancel, async {
            let operation = Operation::ReadMapPatch;
            let path = format!("/api/maps/{}/download", public_id(translation_id)?);
            let Some(response) = self
                .stored(&path, Some(("type", "patch")), operation, PATCH_TIMEOUT)
                .await?
            else {
                return Ok(None);
            };
            let mut data = Vec::new();
            receive(response, operation, MAX_PATCH_BYTES, &mut data).await?;
            Ok(Some(data))
        })
        .await
    }
}
