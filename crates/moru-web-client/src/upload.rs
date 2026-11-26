use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};

use crate::artifact::{self, ArtifactKind, RegisteredFile, SlotGrants};
use crate::{
    CancellationToken, Operation, PackStats, StatsV2, WebClient, WebError, encode, privacy,
    protocol, run, valid_curseforge_id, validate_languages,
};

const MAX_STATS_V2: usize = 64 * 1024;
const MAX_MODS: usize = 100;
/// The site registers a batch's mods one after another, up to 40 a call
/// from the app, each a few database round trips, after a CurseForge lookup.
const REGISTER_MODS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    #[default]
    Modpack,
    Mod,
}

/// The caller promises these paths are generated translation exports, not
/// mod archives or user documents. Missing paths and empty files are skipped.
#[derive(Clone, Default)]
pub struct PackFiles {
    pub resource_pack: Option<PathBuf>,
    pub overrides: Option<PathBuf>,
    pub resource_pack_bilingual: Option<PathBuf>,
    pub overrides_bilingual: Option<PathBuf>,
    pub moru_lock: Option<PathBuf>,
}

impl PackFiles {
    fn archives(&self) -> [(ArtifactKind, Option<&Path>); 4] {
        [
            (ArtifactKind::ResourcePack, self.resource_pack.as_deref()),
            (ArtifactKind::Overrides, self.overrides.as_deref()),
            (
                ArtifactKind::ResourcePackBilingual,
                self.resource_pack_bilingual.as_deref(),
            ),
            (
                ArtifactKind::OverridesBilingual,
                self.overrides_bilingual.as_deref(),
            ),
        ]
    }
}

pub struct PackUpload {
    pub metadata: PackMetadata,
    pub files: PackFiles,
}

#[derive(Clone, Serialize)]
pub struct PackMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_id: Option<String>,
    pub project_kind: ProjectKind,
    #[serde(serialize_with = "privacy::text")]
    pub modpack_name: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub modpack_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_file_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_versions: Option<Vec<String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub loader: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mod_pack_count: Option<u32>,
    pub source_lang: String,
    pub target_lang: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub description: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub changelog: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_manual_translation: Option<bool>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub artifact_id: Option<String>,
    pub stats: PackStats,
    #[serde(skip)]
    pub stats_v2: Option<StatsV2>,
}

impl Default for PackMetadata {
    fn default() -> Self {
        Self {
            pack_id: None,
            project_kind: ProjectKind::Modpack,
            modpack_name: String::new(),
            modpack_version: None,
            curseforge_id: None,
            curseforge_file_id: None,
            game_versions: None,
            loader: None,
            mod_pack_count: None,
            source_lang: "en_us".to_owned(),
            target_lang: String::new(),
            description: None,
            changelog: None,
            is_manual_translation: None,
            artifact_id: None,
            stats: PackStats::default(),
            stats_v2: None,
        }
    }
}

impl PackMetadata {
    fn validate(&self, authenticated: bool) -> Result<(), WebError> {
        validate_languages(Some(&self.source_lang), Some(&self.target_lang))?;
        if self.modpack_name.trim().is_empty()
            || !fits(Some(&self.modpack_name), 200)
            || !fits(self.modpack_version.as_deref(), 100)
            || !fits(self.pack_id.as_deref(), 100)
            || self.pack_id.as_ref().is_some_and(|id| id.trim().is_empty())
            || !fits(self.description.as_deref(), 5000)
            || !fits(self.changelog.as_deref(), 5000)
            || !fits(self.artifact_id.as_deref(), 100)
            || !fits(self.loader.as_deref(), 30)
            || !optional_curseforge_id(self.curseforge_id)
            || !optional_curseforge_id(self.curseforge_file_id)
        {
            return Err(WebError::InvalidInput("invalid pack registration metadata"));
        }
        if (self.pack_id.is_some() || self.project_kind == ProjectKind::Mod) && !authenticated {
            return Err(WebError::AuthenticationRequired);
        }
        if self.project_kind == ProjectKind::Mod
            && (self.curseforge_id.is_none()
                || self.game_versions.is_none()
                || self.mod_pack_count.is_some())
        {
            return Err(WebError::InvalidInput(
                "a mod requires a CurseForge id and Minecraft versions",
            ));
        }
        if self
            .game_versions
            .as_deref()
            .is_some_and(|versions| !valid_versions(versions))
        {
            return Err(WebError::InvalidInput("expected 1-20 Minecraft versions"));
        }
        if self
            .stats_v2
            .as_ref()
            .and_then(|stats| stats.terms.as_ref())
            .is_some_and(|terms| terms.top_terms.len() > 50)
        {
            return Err(WebError::InvalidInput(
                "stats_v2 can contain at most 50 top terms",
            ));
        }
        Ok(())
    }

    fn validate_v7_languages(&self) -> Result<(), WebError> {
        if !matches!(
            self.target_lang.as_str(),
            "ko_kr" | "ja_jp" | "zh_cn" | "zh_tw"
        ) || !matches!(
            self.source_lang.as_bytes(),
            [b'a'..=b'z', b'a'..=b'z', b'_', b'a'..=b'z', b'a'..=b'z']
        ) {
            return Err(WebError::InvalidInput(
                "the site does not yet support publishing this language pair",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PackReceipt {
    pub pack_id: String,
    pub url: String,
    pub modpack_slug: Option<String>,
    pub project_kind: Option<ProjectKind>,
}

#[derive(Serialize)]
struct PackRegistration<'a> {
    #[serde(flatten)]
    metadata: &'a PackMetadata,
    engine_version: &'a str,
    files: Vec<RegisteredFile<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stats_v2: Option<&'a RawValue>,
}

#[derive(Serialize)]
struct PublicStats<'a> {
    engine_version: &'a str,
    source_lang: &'a str,
    target_lang: &'a str,
    #[serde(flatten)]
    summary: &'a StatsV2,
}

/// One grouped upload and registration call (maximum 100 nonempty mods).
pub struct ModBatchUpload {
    pub metadata: ModBatchMetadata,
    pub mods: Vec<ModUpload>,
}

#[derive(Clone, Serialize)]
pub struct ModBatchMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modpack_curseforge_id: Option<u32>,
    #[serde(serialize_with = "privacy::text")]
    pub modpack_name: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub modpack_version: Option<String>,
    pub source_lang: String,
    pub target_lang: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_manual_translation: Option<bool>,
}

impl Default for ModBatchMetadata {
    fn default() -> Self {
        Self {
            modpack_curseforge_id: None,
            modpack_name: String::new(),
            modpack_version: None,
            source_lang: "en_us".to_owned(),
            target_lang: String::new(),
            is_manual_translation: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct ModFiles {
    pub resource_pack: Option<PathBuf>,
    pub resource_pack_bilingual: Option<PathBuf>,
}

#[derive(Clone, Serialize)]
pub struct ModUpload {
    pub curseforge_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_file_id: Option<u32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub name: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub version: Option<String>,
    pub game_versions: Vec<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub loader: Option<String>,
    pub stats: PackStats,
    #[serde(skip)]
    pub files: ModFiles,
}

impl ModUpload {
    fn validate(&self) -> Result<(), WebError> {
        if !valid_curseforge_id(self.curseforge_id)
            || !optional_curseforge_id(self.curseforge_file_id)
            || !fits(self.name.as_deref(), 200)
            || self
                .name
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
            || !fits(self.version.as_deref(), 100)
            || !fits(self.loader.as_deref(), 30)
            || !valid_versions(&self.game_versions)
        {
            return Err(WebError::InvalidInput(
                "invalid per-mod registration metadata",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
pub struct ModBatchReceipt {
    pub packs: Vec<ModPackReceipt>,
    pub failed: Vec<ModBatchFailure>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ModPackReceipt {
    pub curseforge_id: u32,
    pub pack_id: String,
    pub url: String,
}

#[derive(Deserialize, Serialize)]
pub struct ModBatchFailure {
    pub curseforge_id: u32,
    pub error: String,
}

#[derive(Serialize)]
struct BatchRegistration<'a> {
    #[serde(flatten)]
    metadata: &'a ModBatchMetadata,
    engine_version: &'a str,
    mods: Vec<ModRegistration<'a>>,
}

#[derive(Serialize)]
struct ModRegistration<'a> {
    #[serde(flatten)]
    input: &'a ModUpload,
    files: Vec<RegisteredFile<'a>>,
}

impl WebClient {
    /// Request slots for the real outputs, PUT every artifact, and register
    /// only after all PUTs succeeded. Uploaded objects are not public packs
    /// until registration. Cancellation cannot undo a submitted registration.
    pub async fn upload_pack(
        &self,
        pack: &PackUpload,
        cancel: &CancellationToken,
    ) -> Result<PackReceipt, WebError> {
        run(cancel, self.publish_pack(pack)).await
    }

    async fn publish_pack(&self, pack: &PackUpload) -> Result<PackReceipt, WebError> {
        let metadata = &pack.metadata;
        metadata.validate(self.token.is_some())?;
        let mut scratch = vec![0; artifact::FILE_CHUNK];
        let mut artifacts = Vec::with_capacity(5);
        for (kind, path) in pack.files.archives() {
            if let Some(file) = artifact::prepare(kind, None, path, &mut scratch).await? {
                if metadata.project_kind == ProjectKind::Mod
                    && !matches!(
                        kind,
                        ArtifactKind::ResourcePack | ArtifactKind::ResourcePackBilingual
                    )
                {
                    return Err(WebError::InvalidInput(
                        "mod translations only accept resource-pack archives",
                    ));
                }
                artifacts.push(file);
            }
        }
        if artifacts.is_empty() {
            return Err(WebError::NoArtifacts);
        }
        if let Some(lock) = artifact::prepare(
            ArtifactKind::MoruLock,
            None,
            pack.files.moru_lock.as_deref(),
            &mut scratch,
        )
        .await?
        {
            artifacts.push(lock);
        }
        drop(scratch);
        let (grants, legacy) = match self.slots(&artifacts).await? {
            SlotGrants::Ready(grants) => (grants, false),
            SlotGrants::Legacy => {
                // v7 rejects the lock kind before signing any URL. Request
                // archive slots only, before PUT or a single registration.
                metadata.validate_v7_languages()?;
                drop(artifacts.pop());
                let SlotGrants::Ready(grants) = self.slots(&artifacts).await? else {
                    return Err(protocol(
                        Operation::UploadSlots,
                        "unexpected lock rejection",
                    ));
                };
                (grants, true)
            }
        };
        let stats_v2 = metadata
            .stats_v2
            .as_ref()
            .filter(|_| !legacy)
            .map(|summary| {
                to_raw_value(&PublicStats {
                    engine_version: &self.engine_version,
                    source_lang: &metadata.source_lang,
                    target_lang: &metadata.target_lang,
                    summary,
                })
            })
            .transpose()
            .map_err(|_| WebError::InvalidInput("could not encode stats_v2"))?;
        if stats_v2
            .as_ref()
            .is_some_and(|stats| stats.get().len() > MAX_STATS_V2)
        {
            return Err(WebError::InvalidInput("stats_v2 exceeds the 64 KiB limit"));
        }
        let body = encode(
            &PackRegistration {
                metadata,
                engine_version: &self.engine_version,
                files: grants
                    .iter()
                    .map(|grant| grant.registered_file(!legacy))
                    .collect(),
                stats_v2: stats_v2.as_deref(),
            },
            256 * 1024,
        )?;
        self.put_all(artifacts, grants).await?;
        self.post("/api/translations", body, Operation::RegisterPack, &[201])
            .await
    }

    /// Authenticate, upload all grouped resources, then call the registration
    /// route once. A failed PUT blocks the whole registration; the server's
    /// per-mod registration failures are returned separately once PUTs pass.
    pub async fn upload_mod_batch(
        &self,
        batch: &ModBatchUpload,
        cancel: &CancellationToken,
    ) -> Result<ModBatchReceipt, WebError> {
        run(cancel, self.publish_mod_batch(batch)).await
    }

    async fn publish_mod_batch(&self, batch: &ModBatchUpload) -> Result<ModBatchReceipt, WebError> {
        if self.token.is_none() {
            return Err(WebError::AuthenticationRequired);
        }
        let metadata = &batch.metadata;
        validate_languages(Some(&metadata.source_lang), Some(&metadata.target_lang))?;
        if metadata.modpack_name.trim().is_empty()
            || !fits(Some(&metadata.modpack_name), 200)
            || !fits(metadata.modpack_version.as_deref(), 100)
            || !optional_curseforge_id(metadata.modpack_curseforge_id)
        {
            return Err(WebError::InvalidInput("invalid mod batch metadata"));
        }
        let mut scratch = vec![0; artifact::FILE_CHUNK];
        let mut artifacts = Vec::with_capacity(batch.mods.len().min(MAX_MODS) * 2);
        let mut mods = Vec::with_capacity(batch.mods.len().min(MAX_MODS));
        for input in &batch.mods {
            let start = artifacts.len();
            // The group is merely a wire correlation key, not a jar name,
            // path or unique local identifier that would leave the machine.
            let group = Some(mods.len() + 1);
            for (kind, path) in [
                (
                    ArtifactKind::ResourcePack,
                    input.files.resource_pack.as_deref(),
                ),
                (
                    ArtifactKind::ResourcePackBilingual,
                    input.files.resource_pack_bilingual.as_deref(),
                ),
            ] {
                if let Some(file) = artifact::prepare(kind, group, path, &mut scratch).await? {
                    artifacts.push(file);
                }
            }
            if start != artifacts.len() {
                input.validate()?;
                if mods.len() == MAX_MODS {
                    return Err(WebError::InvalidInput(
                        "a mod batch can include at most 100 nonempty mods",
                    ));
                }
                mods.push((input, start..artifacts.len()));
            }
        }
        drop(scratch);
        if mods.is_empty() {
            return Err(WebError::NoArtifacts);
        }
        let SlotGrants::Ready(grants) = self.slots(&artifacts).await? else {
            return Err(protocol(
                Operation::UploadSlots,
                "unexpected lock rejection",
            ));
        };
        let body = encode(
            &BatchRegistration {
                metadata,
                engine_version: &self.engine_version,
                mods: mods
                    .into_iter()
                    .map(|(input, slots)| ModRegistration {
                        input,
                        // The v8 size field is defined for TranslationPackCreate,
                        // not for the batch's ModResourceFile schema.
                        files: grants[slots]
                            .iter()
                            .map(|grant| grant.registered_file(false))
                            .collect(),
                    })
                    .collect(),
            },
            256 * 1024,
        )?;
        self.put_all(artifacts, grants).await?;
        let request = self
            .post_request("/api/translations/batch", body)
            .timeout(REGISTER_MODS_TIMEOUT);
        crate::read_json(request, Operation::RegisterMods, &[201]).await
    }
}

fn fits(value: Option<&str>, cap: usize) -> bool {
    value.is_none_or(|value| value.encode_utf16().count() <= cap)
}

fn optional_curseforge_id(value: Option<u32>) -> bool {
    value.is_none_or(valid_curseforge_id)
}

fn valid_versions(versions: &[String]) -> bool {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]+(?:\.[0-9]+){1,2}(?:-[A-Za-z0-9_.-]+)?$")
            .expect("static Minecraft version regex")
    });
    (1..=20).contains(&versions.len()) && versions.iter().all(|version| VERSION.is_match(version))
}
