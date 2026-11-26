use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PublicModel, WebError, privacy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Bug,
    Untranslatable,
}

/// Only explicitly supplied data. The client never reads logs, environment
/// variables or files in order to complete or attach a report.
#[derive(Clone, Serialize)]
pub struct AppReport {
    pub kind: ReportKind,
    pub fingerprint: String,
    pub installation_id: Uuid,
    #[serde(serialize_with = "privacy::text")]
    pub app_version: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub os: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub phase: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub error_code: Option<String>,
    #[serde(serialize_with = "privacy::text")]
    pub summary: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub stack: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modpack: Option<ReportModpack>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#mod: Option<ReportMod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_lang: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<PublicModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub untranslatable: Option<Untranslatable>,
}

impl AppReport {
    pub fn new(
        kind: ReportKind,
        fingerprint: String,
        installation_id: Uuid,
        app_version: String,
        summary: String,
    ) -> Self {
        Self {
            kind,
            fingerprint,
            installation_id,
            app_version,
            os: None,
            phase: None,
            error_code: None,
            summary,
            stack: None,
            file: None,
            modpack: None,
            r#mod: None,
            source_lang: None,
            target_lang: None,
            model: None,
            untranslatable: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), WebError> {
        if !(8..=128).contains(&self.fingerprint.len())
            || !self
                .fingerprint
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":_.-".contains(&b))
        {
            return Err(WebError::InvalidInput("invalid report fingerprint"));
        }
        let fits = |value: Option<&str>, cap| {
            value.is_none_or(|value| value.encode_utf16().count() <= cap)
        };
        if self.summary.trim().is_empty()
            || self.app_version.trim().is_empty()
            || !fits(Some(&self.summary), 2000)
            || !fits(Some(&self.app_version), 50)
            || !fits(self.os.as_deref(), 100)
            || !fits(self.phase.as_deref(), 50)
            || !fits(self.error_code.as_deref(), 100)
            || !fits(self.stack.as_deref(), 8000)
            || !fits(self.file.as_deref(), 500)
            || self.modpack.as_ref().is_some_and(|pack| {
                !fits(pack.name.as_deref(), 200)
                    || !fits(pack.version.as_deref(), 100)
                    || pack
                        .curseforge_id
                        .is_some_and(|id| !crate::valid_curseforge_id(id))
            })
            || self.r#mod.as_ref().is_some_and(|module| {
                !fits(module.id.as_deref(), 100)
                    || !fits(module.version.as_deref(), 100)
                    || module
                        .curseforge_id
                        .is_some_and(|id| !crate::valid_curseforge_id(id))
            })
        {
            return Err(WebError::InvalidInput("invalid report data or text length"));
        }
        if let Some(details) = &self.untranslatable
            && (self.kind != ReportKind::Untranslatable
                || details.samples.len() > 10
                || details.samples.iter().any(|line| !fits(Some(line), 300)))
        {
            return Err(WebError::InvalidInput("invalid untranslatable details"));
        }
        crate::validate_languages(self.source_lang.as_deref(), None)?;
        crate::validate_languages(None, self.target_lang.as_deref())
    }
}

#[derive(Clone, Default, Serialize)]
pub struct ReportModpack {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_id: Option<u32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub version: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub name: Option<String>,
}

#[derive(Clone, Default, Serialize)]
pub struct ReportMod {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub id: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub version: Option<String>,
    /// Contract v10: the mod's CurseForge project, when the app identified
    /// the jar. A server before v10 ignores it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_id: Option<u32>,
}

#[derive(Clone, Default, Serialize)]
pub struct Untranslatable {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardcoded: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpatchable_books: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken_lang_files: Option<u64>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "privacy::text_list"
    )]
    pub samples: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReportReceipt {
    pub report_id: String,
    pub count: u64,
    pub status: ReportStatus,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    New,
    Seen,
    Fixed,
}

#[derive(Clone, Serialize)]
pub struct GlossaryProposalBatch {
    pub installation_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<String>,
    pub target_lang: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<PublicModel>,
    pub terms: Vec<GlossaryTerm>,
}

#[derive(Clone, Serialize)]
pub struct GlossaryTerm {
    #[serde(serialize_with = "privacy::text")]
    pub source: String,
    #[serde(serialize_with = "privacy::text")]
    pub target: String,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "privacy::text_list"
    )]
    pub key_scope: Vec<String>,
    pub origin: TermOrigin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<TermEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermOrigin {
    Model,
    Review,
}

#[derive(Clone, Default, Serialize)]
pub struct TermEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modpack_curseforge_id: Option<u32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub modpack_version: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub mod_id: Option<String>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "privacy::text_list"
    )]
    pub keys: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct GlossaryProposalReceipt {
    pub accepted: usize,
    pub results: Vec<GlossaryProposalResult>,
}

#[derive(Debug, Deserialize)]
pub struct GlossaryProposalResult {
    pub status: ProposalStatus,
    pub term_id: Option<String>,
    pub settled: Option<bool>,
    pub error: Option<ProposalRejection>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Created,
    Voted,
    Unchanged,
    Rejected,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProposalRejection {
    Empty,
    TooLong,
    SameAsSource,
    WrongScript,
    Url,
    Placeholder,
    FormatCode,
    ControlChars,
    InvalidKeyScope,
    InvalidOrigin,
    Profanity,
    VanillaTermExists,
    TermHidden,
    Conflict,
    #[serde(other)]
    Unknown,
}

/// The community glossary's candidates for some source terms (contract v10).
#[derive(Clone, Debug, Default, Serialize)]
pub struct CandidateLookup {
    /// Absent means `en_us`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<String>,
    pub target_lang: String,
    /// 1-200 terms of at most 64 UTF-16 units once trimmed.
    #[serde(serialize_with = "privacy::text_list")]
    pub sources: Vec<String>,
}

impl CandidateLookup {
    pub(crate) fn validate(&self) -> Result<(), WebError> {
        crate::validate_languages(
            Some(self.source_lang.as_deref().unwrap_or("en_us")),
            Some(&self.target_lang),
        )?;
        if !(1..=200).contains(&self.sources.len())
            || self.sources.iter().any(|source| {
                let source = source.trim();
                source.is_empty() || source.encode_utf16().count() > 64
            })
        {
            return Err(WebError::InvalidInput(
                "a candidate lookup needs 1-200 terms of 1-64 characters",
            ));
        }
        Ok(())
    }
}

/// Every candidate for one source term under one key scope, decided by the
/// same rule as the glossary snapshot. Sources without candidates are absent.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CandidateGroup {
    /// The request's spelling; the server matches case-insensitively.
    pub source: String,
    /// Empty means every key.
    #[serde(default)]
    pub key_scope: Vec<String>,
    pub state: CandidateState,
    /// At most 5: the decided or leading candidate first, then by weight.
    pub candidates: Vec<CandidateText>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CandidateState {
    /// The weighted majority decided; the leader ships in the snapshot.
    Settled,
    /// No candidate has won yet; nothing ships.
    Contested,
    /// An admin fixed the translation.
    Locked,
    /// Minecraft's own translation.
    Vanilla,
    /// A state from a newer server.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CandidateText {
    pub target: String,
    /// Distinct contributors backing it: accounts, or anonymous networks.
    pub contributors: u32,
    /// The group's decided candidate, or the one ahead in a contested group.
    pub leading: bool,
}

#[derive(Deserialize)]
pub(crate) struct CandidateReply {
    pub groups: Vec<CandidateGroup>,
}
