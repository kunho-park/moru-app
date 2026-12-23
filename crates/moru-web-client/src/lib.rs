//! Native desktop calls to the public moru.gg API. This crate does not
//! discover credentials, open a browser, or publish anything implicitly.

mod artifact;
mod community;
mod curseforge;
mod login;
mod maps;
mod privacy;
mod stats;
mod stored;
mod upload;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use reqwest::{Client, RequestBuilder, Response, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub use artifact::ArtifactKind;
pub use community::*;
pub use curseforge::FingerprintMatch;
pub use login::{DesktopAccount, DesktopLogin};
pub use maps::*;
pub use privacy::PublicModel;
pub use stats::*;
pub use stored::PackArchive;
pub use tokio_util::sync::CancellationToken;
pub use upload::*;

const API_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_API_RESPONSE: usize = 2 * 1024 * 1024;
const DESKTOP_HEADER: &str = "x-moru-client";
const MAX_REFUSED_NAME: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    UploadSlots,
    ReadArtifact,
    PutArtifact,
    RegisterPack,
    RegisterMods,
    RegisterMap,
    Compatible,
    MapLookup,
    ReadLock,
    ReadArchive,
    ReadMapPatch,
    SendReport,
    SubmitTerms,
    ReadProfile,
    DesktopLogin,
    GlossaryCandidates,
    Fingerprints,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UploadSlots => "request upload slots",
            Self::ReadArtifact => "read the upload artifact",
            Self::PutArtifact => "upload the artifact",
            Self::RegisterPack => "register the pack",
            Self::RegisterMods => "register the mod batch",
            Self::RegisterMap => "register the map translation",
            Self::Compatible => "look up published packs",
            Self::MapLookup => "look up published map translations",
            Self::ReadLock => "read the pack's moru.lock",
            Self::ReadArchive => "download the translation",
            Self::ReadMapPatch => "download the map translation",
            Self::SendReport => "send the report",
            Self::SubmitTerms => "submit glossary terms",
            Self::ReadProfile => "read the moru profile",
            Self::DesktopLogin => "receive desktop sign-in",
            Self::GlossaryCandidates => "look up glossary candidates",
            Self::Fingerprints => "identify mod files on CurseForge",
        })
    }
}

/// Errors do not include a local file path, presigned URL, token or response
/// body. Callers can distinguish HTTP status, rate limiting and timeouts.
#[derive(Debug, PartialEq, Eq)]
pub enum WebError {
    InvalidInput(&'static str),
    NoArtifacts,
    AuthenticationRequired,
    Cancelled,
    Timeout(Operation),
    Io {
        operation: Operation,
        kind: io::ErrorKind,
    },
    Network(Operation),
    Http {
        operation: Operation,
        status: u16,
        retry_after: Option<Duration>,
    },
    Protocol {
        operation: Operation,
        reason: &'static str,
    },
    ArtifactChanged,
    /// The site is older than what was asked of it.
    NotOffered(Operation),
    /// The site looked into what went up and does not take it.
    Refused(Refusal),
}

/// A file moru.gg does not take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: RefusalReason,
    /// The file in the archive, or the archive itself.
    pub file: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// A program or a mod.
    Program,
    /// It would unpack outside its folder.
    Path,
    Encrypted,
    /// It unpacks to too much.
    Bomb,
    Format,
    Size,
    /// It never got there.
    Missing,
    #[serde(other)]
    Other,
}

impl RefusalReason {
    /// The code the app words it by.
    fn code(self) -> &'static str {
        match self {
            Self::Program => "refused-program",
            Self::Path => "refused-path",
            Self::Encrypted => "refused-encrypted",
            Self::Bomb => "refused-bomb",
            Self::Format => "refused-format",
            Self::Size => "refused-size",
            Self::Missing => "refused-missing",
            Self::Other => "refused-other",
        }
    }
}

/// What a 400 for a registration says.
#[derive(Deserialize)]
struct Rejection {
    refused: Option<RefusedFile>,
}

#[derive(Deserialize)]
struct RefusedFile {
    kind: String,
    reason: RefusalReason,
    path: Option<String>,
}

impl From<RefusedFile> for WebError {
    fn from(refused: RefusedFile) -> Self {
        let file = refused.path.unwrap_or(refused.kind);
        Self::Refused(Refusal {
            reason: refused.reason,
            file: file
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_REFUSED_NAME)
                .collect(),
        })
    }
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(reason) => f.write_str(reason),
            Self::NoArtifacts => f.write_str("no non-empty translation archives to upload"),
            Self::AuthenticationRequired => f.write_str("a moru desktop token is required"),
            Self::Cancelled => f.write_str("moru web request cancelled"),
            Self::Timeout(op) => write!(f, "timed out trying to {op}"),
            Self::Io { operation, kind } => write!(f, "could not {operation}: {kind}"),
            Self::Network(op) => write!(f, "network error trying to {op}"),
            Self::Http {
                operation,
                status,
                retry_after,
            } => {
                write!(f, "could not {operation}: HTTP {status}")?;
                if let Some(delay) = retry_after {
                    write!(f, " (retry after {}s)", delay.as_secs())?;
                }
                Ok(())
            }
            Self::Protocol { operation, reason } => write!(f, "could not {operation}: {reason}"),
            Self::ArtifactChanged => f.write_str("an upload artifact changed while being sent"),
            Self::NotOffered(op) => write!(f, "the site cannot {op} yet"),
            Self::Refused(Refusal { reason, file }) => write!(f, "{}: {file}", reason.code()),
        }
    }
}

impl std::error::Error for WebError {}

/// A caller-supplied moru desktop API bearer. Debug output is redacted.
#[derive(Clone)]
pub struct DesktopToken(HeaderValue);

impl DesktopToken {
    pub fn new(value: &str) -> Result<Self, WebError> {
        let unpadded = value.trim_end_matches('=');
        if value.len() > 1024
            || unpadded.is_empty()
            || !unpadded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
        {
            return Err(WebError::InvalidInput("invalid moru desktop token"));
        }
        let mut header = HeaderValue::from_str(&format!("Bearer {value}"))
            .map_err(|_| WebError::InvalidInput("invalid moru desktop token"))?;
        header.set_sensitive(true);
        Ok(Self(header))
    }

    /// The raw token, for explicitly persisting it in the app's local secret
    /// store, not for display or logging.
    pub fn expose_secret(&self) -> &str {
        &self.0.to_str().expect("validated ASCII bearer header")["Bearer ".len()..]
    }
}

impl fmt::Debug for DesktopToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DesktopToken([redacted])")
    }
}

#[derive(Clone)]
pub struct WebClient {
    http: Client,
    origin: Url,
    local: bool,
    engine_version: String,
    marker: HeaderValue,
    token: Option<DesktopToken>,
}

impl WebClient {
    /// `base_url` is an HTTPS origin, or a loopback HTTP(S) origin for local
    /// development. API and PUT requests do not follow redirects or proxies.
    pub fn new(
        base_url: &str,
        engine_version: &str,
        token: Option<DesktopToken>,
    ) -> Result<Self, WebError> {
        let invalid_origin = || WebError::InvalidInput("expected an HTTPS or loopback API origin");
        let origin = Url::parse(base_url).map_err(|_| invalid_origin())?;
        let local = is_loopback(&origin);
        if !safe_url(&origin) || origin.path() != "/" || origin.query().is_some() {
            return Err(invalid_origin());
        }
        if engine_version.is_empty()
            || engine_version.len() > 50
            || !engine_version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
        {
            return Err(WebError::InvalidInput("invalid desktop engine version"));
        }
        let marker = HeaderValue::from_str(&format!("moru-engine/{engine_version}"))
            .map_err(|_| WebError::InvalidInput("invalid desktop engine version"))?;
        let http = Client::builder()
            .no_proxy()
            .resolve("localhost", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(API_TIMEOUT)
            .build()
            .map_err(|_| WebError::InvalidInput("could not initialize the HTTP client"))?;
        Ok(Self {
            http,
            origin,
            local,
            engine_version: engine_version.to_owned(),
            marker,
            token,
        })
    }

    pub fn with_token(mut self, token: Option<DesktopToken>) -> Self {
        self.token = token;
        self
    }

    /// Registrations without a token are anonymous desktop uploads; the
    /// site attributes them to no account.
    pub fn signed_in(&self) -> bool {
        self.token.is_some()
    }

    pub async fn compatible(
        &self,
        query: &CompatibleQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<CompatibleTranslation>, WebError> {
        run(cancel, async {
            validate_languages(None, Some(&query.target_lang))?;
            if query
                .curseforge_id
                .is_some_and(|id| !valid_curseforge_id(id))
                || (query.curseforge_id.is_none()
                    && query
                        .modpack_name
                        .as_deref()
                        .is_none_or(|name| name.trim().is_empty()))
            {
                return Err(WebError::InvalidInput(
                    "a CurseForge id or modpack name is required",
                ));
            }
            let mut url = self.endpoint("/api/translations/compatible");
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("target_lang", &query.target_lang);
                if let Some(id) = query.curseforge_id {
                    pairs.append_pair("curseforge_id", &id.to_string());
                }
                for (key, value) in [
                    ("modpack_name", &query.modpack_name),
                    ("modpack_version", &query.modpack_version),
                    ("mc_version", &query.mc_version),
                ] {
                    if let Some(value) = value {
                        pairs.append_pair(key, value);
                    }
                }
            }
            let reply: CompatibleReply = read_json(
                self.http.get(url).header(ACCEPT, "application/json"),
                Operation::Compatible,
                &[200],
            )
            .await?;
            Ok(reply.candidates)
        })
        .await
    }

    pub async fn send_report(
        &self,
        report: &AppReport,
        cancel: &CancellationToken,
    ) -> Result<ReportReceipt, WebError> {
        run(cancel, async {
            report.validate()?;
            let body = encode(report, 32 * 1024)?;
            self.post("/api/reports", body, Operation::SendReport, &[200, 201])
                .await
        })
        .await
    }

    pub async fn submit_terms(
        &self,
        batch: &GlossaryProposalBatch,
        cancel: &CancellationToken,
    ) -> Result<GlossaryProposalReceipt, WebError> {
        run(cancel, async {
            validate_languages(
                Some(batch.source_lang.as_deref().unwrap_or("en_us")),
                Some(&batch.target_lang),
            )?;
            if !(1..=200).contains(&batch.terms.len()) {
                return Err(WebError::InvalidInput(
                    "a glossary batch must have 1-200 terms",
                ));
            }
            let body = encode(batch, 256 * 1024)?;
            let result: GlossaryProposalReceipt = self
                .post(
                    "/api/glossary/proposals",
                    body,
                    Operation::SubmitTerms,
                    &[200],
                )
                .await?;
            if result.results.len() != batch.terms.len()
                || result
                    .results
                    .iter()
                    .filter(|term| term.status != ProposalStatus::Rejected)
                    .count()
                    != result.accepted
            {
                return Err(protocol(
                    Operation::SubmitTerms,
                    "inconsistent glossary results",
                ));
            }
            Ok(result)
        })
        .await
    }

    /// Read-only: the community's candidates and each group's decision.
    pub async fn glossary_candidates(
        &self,
        lookup: &CandidateLookup,
        cancel: &CancellationToken,
    ) -> Result<Vec<CandidateGroup>, WebError> {
        run(cancel, async {
            lookup.validate()?;
            let body = encode(lookup, 128 * 1024)?;
            let reply: community::CandidateReply = self
                .post(
                    "/api/glossary/candidates",
                    body,
                    Operation::GlossaryCandidates,
                    &[200],
                )
                .await?;
            Ok(reply.groups)
        })
        .await
    }

    /// Exact CurseForge matches for jar fingerprints; unknown files are absent.
    pub async fn curseforge_fingerprints(
        &self,
        fingerprints: &[u32],
        cancel: &CancellationToken,
    ) -> Result<Vec<FingerprintMatch>, WebError> {
        run(cancel, async {
            if !(1..=1000).contains(&fingerprints.len()) {
                return Err(WebError::InvalidInput(
                    "a fingerprint lookup needs 1-1000 fingerprints",
                ));
            }
            let body = encode(&curseforge::FingerprintRequest { fingerprints }, 32 * 1024)?;
            let reply: curseforge::FingerprintReply = self
                .post(
                    "/api/curseforge/fingerprints",
                    body,
                    Operation::Fingerprints,
                    &[200],
                )
                .await?;
            // A match for a file the caller never sent would name the wrong mod.
            let asked: HashSet<u32> = fingerprints.iter().copied().collect();
            if reply
                .matches
                .iter()
                .any(|found| !asked.contains(&found.fingerprint))
            {
                return Err(protocol(
                    Operation::Fingerprints,
                    "a match for a fingerprint that was not requested",
                ));
            }
            Ok(reply.matches)
        })
        .await
    }

    pub async fn me(&self, cancel: &CancellationToken) -> Result<Profile, WebError> {
        run(cancel, self.read_profile(self.token.as_ref())).await
    }

    async fn read_profile(&self, token: Option<&DesktopToken>) -> Result<Profile, WebError> {
        let mut request = self
            .http
            .get(self.endpoint("/api/me"))
            .header(ACCEPT, "application/json");
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, token.0.clone());
        }
        read_json(request, Operation::ReadProfile, &[200]).await
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Vec<u8>,
        op: Operation,
        statuses: &[u16],
    ) -> Result<T, WebError> {
        read_json(self.post_request(path, body), op, statuses).await
    }

    /// [`WebClient::post`] for what points at uploaded files: the site looks
    /// into them before it takes them.
    async fn register<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Vec<u8>,
        operation: Operation,
    ) -> Result<T, WebError> {
        let response = self
            .post_request(path, body)
            .send()
            .await
            .map_err(|err| network_failure(operation, &err))?;
        if response.status().as_u16() != 400 {
            return read_response(response, operation, &[201]).await;
        }
        let failure = status_failure(operation, &response);
        let rejection = read_response::<Rejection>(response, operation, &[400]).await;
        Err(match rejection {
            Ok(Rejection {
                refused: Some(file),
            }) => file.into(),
            _ => failure,
        })
    }

    fn post_request(&self, path: &str, body: Vec<u8>) -> RequestBuilder {
        let request = self
            .http
            .post(self.endpoint(path))
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        // Never downgrade an authenticated operation to anonymous if the
        // desktop token expired or was revoked between requests.
        match &self.token {
            Some(token) => request.header(AUTHORIZATION, token.0.clone()),
            None => request.header(DESKTOP_HEADER, self.marker.clone()),
        }
    }

    fn endpoint(&self, path: &str) -> Url {
        let mut url = self.origin.clone();
        url.set_path(path);
        url
    }
}

#[derive(Clone, Default)]
pub struct CompatibleQuery {
    pub target_lang: String,
    pub modpack_name: Option<String>,
    pub curseforge_id: Option<u32>,
    pub modpack_version: Option<String>,
    /// The server currently accepts this but does not use it to decide fit.
    pub mc_version: Option<String>,
}

/// Published metadata only; the client does not infer compatibility from it.
#[derive(Debug, Deserialize, Serialize)]
pub struct CompatibleTranslation {
    pub pack_id: String,
    pub modpack_version: String,
    pub total_entries: Option<u64>,
    pub categories: Option<BTreeMap<String, u64>>,
    pub url: String,
    pub download_url: String,
    /// Contract v9; a server before it sends none of the three.
    pub download_count: Option<u64>,
    /// Plain archives published: a resource pack, an overrides archive or both.
    pub files: Option<u32>,
    /// Whether `/api/packs/{id}/lock` serves a moru.lock.
    pub has_lock: Option<bool>,
}

#[derive(Deserialize)]
struct CompatibleReply {
    candidates: Vec<CompatibleTranslation>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub bio: Option<String>,
    pub avatar: Option<String>,
    pub is_admin: bool,
    pub contribution_score: u64,
    pub discord_dm_opt_in: bool,
}

fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}

fn safe_url(url: &Url) -> bool {
    (url.scheme() == "https" || (url.scheme() == "http" && is_loopback(url)))
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn valid_curseforge_id(id: u32) -> bool {
    id != 0 && i32::try_from(id).is_ok()
}

fn validate_languages(source: Option<&str>, target: Option<&str>) -> Result<(), WebError> {
    // Minecraft locales include regionless codes and script subtags. Check
    // shape here; moru.gg is authoritative for the list of shipped locales.
    let valid = |lang: &str| {
        lang.len() <= 32
            && lang.split('_').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            })
    };
    if source.is_some_and(|lang| !valid(lang)) || target.is_some_and(|lang| !valid(lang)) {
        return Err(WebError::InvalidInput("expected Minecraft locale codes"));
    }
    if source.is_some() && source == target {
        return Err(WebError::InvalidInput(
            "source and target locale must differ",
        ));
    }
    Ok(())
}

async fn run<T>(
    cancel: &CancellationToken,
    future: impl Future<Output = Result<T, WebError>>,
) -> Result<T, WebError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(WebError::Cancelled),
        result = future => result,
    }
}

fn encode(body: &impl Serialize, cap: usize) -> Result<Vec<u8>, WebError> {
    let data = serde_json::to_vec(body)
        .map_err(|_| WebError::InvalidInput("could not encode web API metadata"))?;
    if data.len() > cap {
        return Err(WebError::InvalidInput(
            "web API metadata exceeds the request size limit",
        ));
    }
    Ok(data)
}

fn protocol(operation: Operation, reason: &'static str) -> WebError {
    WebError::Protocol { operation, reason }
}

fn io_failure(operation: Operation, error: &io::Error) -> WebError {
    WebError::Io {
        operation,
        kind: error.kind(),
    }
}

fn network_failure(operation: Operation, error: &reqwest::Error) -> WebError {
    if error.is_timeout() {
        WebError::Timeout(operation)
    } else {
        WebError::Network(operation)
    }
}

fn status_failure(operation: Operation, response: &Response) -> WebError {
    let status = response.status().as_u16();
    let retry_after = if status == 429 {
        response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|header| header.to_str().ok())
            .and_then(|raw| {
                raw.parse::<u64>()
                    .map(Duration::from_secs)
                    .ok()
                    .or_else(|| {
                        httpdate::parse_http_date(raw)
                            .ok()?
                            .duration_since(SystemTime::now())
                            .ok()
                    })
            })
    } else {
        None
    };
    WebError::Http {
        operation,
        status,
        retry_after,
    }
}

async fn read_json<T: DeserializeOwned>(
    request: RequestBuilder,
    operation: Operation,
    statuses: &[u16],
) -> Result<T, WebError> {
    let response = request
        .send()
        .await
        .map_err(|err| network_failure(operation, &err))?;
    read_response(response, operation, statuses).await
}

async fn read_response<T: DeserializeOwned>(
    mut response: Response,
    operation: Operation,
    statuses: &[u16],
) -> Result<T, WebError> {
    if !statuses.contains(&response.status().as_u16()) {
        return Err(status_failure(operation, &response));
    }
    let length = response.content_length().unwrap_or_default();
    if length > MAX_API_RESPONSE as u64 {
        return Err(protocol(operation, "response exceeded the size limit"));
    }
    let mut data = Vec::with_capacity(length as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| network_failure(operation, &err))?
    {
        if data.len() + chunk.len() > MAX_API_RESPONSE {
            return Err(protocol(operation, "response exceeded the size limit"));
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| protocol(operation, "unexpected JSON response"))
}
