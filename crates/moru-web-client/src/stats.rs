use std::collections::BTreeMap;

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};

use crate::privacy::{self, PublicModel};

#[derive(Clone, Default, Serialize)]
pub struct PackStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_entries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_entries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_entries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tm_hits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<BTreeMap<String, u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<PublicModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

/// The public v8 summary, not the job record. The client adds the engine
/// version and language pair from the enclosing registration.
#[derive(Clone, Default, Serialize)]
pub struct StatsV2 {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub harness_version: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub prompt_artifact: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strings: Option<StringStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<FileStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terms: Option<TermStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<CostStats>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsRole {
    Lead,
    Terms,
    Translate,
    Review,
    ReviewMerge,
    Summarize,
}

#[derive(Clone, Default, Serialize)]
pub struct RoleStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<StatsRole>,
    #[serde(flatten, serialize_with = "role_model")]
    pub model: Option<PublicModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// Public API list price equivalent, or null if there is no public price.
    pub cost_usd: Option<f64>,
}

fn role_model<S: Serializer>(
    model: &Option<PublicModel>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(if model.is_some() { 2 } else { 0 }))?;
    if let Some(model) = model {
        map.serialize_entry("maker", model.maker())?;
        map.serialize_entry("model", model)?;
    }
    map.end()
}

#[derive(Clone, Default, Serialize)]
pub struct StringStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tm_hits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mod_harvest: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manual_edits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage_percent: Option<f64>,
}

#[derive(Clone, Default, Serialize)]
pub struct FileStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// True only when an unreadable or un-installable source was excluded.
    /// Describes this version only; never includes the count, filenames or paths.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_files_only: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub by_category: Vec<FileCategoryStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_mod_packs: Option<u64>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "privacy::text_list"
    )]
    pub overrides_folders: Vec<String>,
}

#[derive(Clone, Default, Serialize)]
pub struct FileCategoryStats {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
}

#[derive(Clone, Default, Serialize)]
pub struct TermStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ledger_versions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_user: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_community: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_vanilla: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_harvest: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub questions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub questions_merged: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top_terms: Vec<TermUsage>,
}

#[derive(Clone, Default, Serialize)]
pub struct TermUsage {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub source: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uses: Option<u64>,
}

#[derive(Clone, Default, Serialize)]
pub struct ReviewStats {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<String, ReviewCheckStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_review: Option<AiReviewStats>,
}

#[derive(Clone, Default, Serialize)]
pub struct ReviewCheckStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<u64>,
}

#[derive(Clone, Default, Serialize)]
pub struct AiReviewStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected: Option<u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub by_kind: BTreeMap<String, u64>,
}

#[derive(Clone, Default, Serialize)]
pub struct RunStats {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub started_at: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "privacy::optional_text"
    )]
    pub finished_at: Option<String>,
    /// Seconds spent in each phase.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub phases: BTreeMap<String, f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lanes_max: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pauses: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_stops: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_switches: Option<u64>,
}

/// All money fields represent the public API list price, not actual charges.
#[derive(Clone, Default, Serialize)]
pub struct CostStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate_expected_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate_conservative_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_ratio: Option<f64>,
}
