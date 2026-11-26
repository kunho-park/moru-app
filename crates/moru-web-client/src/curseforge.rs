use serde::{Deserialize, Serialize};

/// An exact CurseForge file match for a jar's fingerprint (contract v10). The
/// same bytes uploaded to two projects match twice; the caller decides.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FingerprintMatch {
    /// CurseForge's MurmurHash2 of the file without whitespace bytes.
    pub fingerprint: u32,
    pub project_id: u32,
    pub file_id: u32,
    pub file_name: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct FingerprintRequest<'a> {
    pub fingerprints: &'a [u32],
}

#[derive(Deserialize)]
pub(crate) struct FingerprintReply {
    pub matches: Vec<FingerprintMatch>,
}
