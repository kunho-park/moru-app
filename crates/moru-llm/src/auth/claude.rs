//! Claude Pro/Max: the Claude Code request fingerprint, the identity hook of
//! the login, and reuse of Claude Code's own login.
//!
//! Anthropic serves subscription tokens to Claude Code, so a request on one
//! has to look like Claude Code's: its User-Agent and Stainless headers, its
//! beta list, a billing line and the "You are Claude Code" line at the top of
//! the system prompt, and its `_`-prefixed tool names. Ported from omp
//! `providers/claude-code-fingerprint.ts`, `anthropic-headers.ts`,
//! `anthropic-identity.ts` and the OAuth branches of `anthropic.ts`.
//!
//! **Everything that drifts with Claude Code releases is in the block of
//! constants below.** omp bumps the same values with its
//! `check-spoofed-versions` script; when Anthropic starts refusing requests
//! with `claude_code_version_too_old`, these are the lines to update (or set
//! `MORU_CLAUDE_CODE_VERSION` until a release does).
//!
//! The `context-1m` beta is never sent: subscription tokens have no
//! long-context credit, and Anthropic answers 429 to any request carrying it
//! (omp #7238).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::engine::{Ctx, Exchange, Phase, origin};
use super::{AuthError, EnvLookup, OAuthCredentials};
use crate::wire::WireRequest;

// --- Claude Code fingerprint: bump these together with Claude Code releases.
/// The Claude Code version on the wire (User-Agent, billing line).
pub const CLI_VERSION: &str = "2.1.326";
/// The `@anthropic-ai/sdk` version that Claude Code release bundles.
pub const SDK_VERSION: &str = "0.128.0";
/// The Node.js version Claude Code reports.
pub const NODE_VERSION: &str = "v26.12.1";
/// Overrides [`CLI_VERSION`] without a rebuild.
pub const VERSION_ENV: &str = "MORU_CLAUDE_CODE_VERSION";
/// The first line of every Claude Code system prompt.
pub const SYSTEM_INSTRUCTION: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
/// Claude Code's wire-only prefix for its own tools.
pub const TOOL_PREFIX: &str = "_";
pub const OAUTH_BETA: &str = "oauth-2025-04-20";
const CONTEXT_MANAGEMENT_BETA: &str = "context-management-2025-06-27";
/// Claude Code's beta list for agent requests, in its order.
const AGENT_BETAS: [&str; 6] = [
    "claude-code-20250219",
    OAUTH_BETA,
    "interleaved-thinking-2025-05-14",
    "thinking-token-count-2026-05-13",
    CONTEXT_MANAGEMENT_BETA,
    "prompt-caching-scope-2026-01-05",
];
const EFFORT_BETA: &str = "effort-2025-11-24";
const FALLBACK_CREDIT_BETA: &str = "fallback-credit-2026-06-01";
const BILLING_PREFIX: &str = "x-anthropic-billing-header:";
const BILLING_SALT: &str = "59cf53e54c78";
const CCH_SEED: u64 = 0x4d65_9218_e32a_3268;
const CCH_PLACEHOLDER: &str = "cch=00000";
/// The bootstrap model Claude Code names when it asks who is signed in.
const BOOTSTRAP_MODEL: &str = "claude-opus-4-8";
// --- end of the fingerprint.

/// Anthropic's own server tools keep their names.
const BUILTIN_TOOLS: [&str; 4] = ["web_search", "code_execution", "text_editor", "computer"];
/// How far after the billing marker the placeholder may sit.
const CCH_WINDOW: usize = 150;
/// The skew the `anthropic` rule takes off a token's expiry; Claude Code's
/// file records the real expiry.
const EXPIRY_SKEW_MS: u64 = 300_000;
const DEVICE_ID_DOMAIN: &str = "moru-claude-device-id-v1";

/// Subscription tokens are `sk-ant-oat…`.
pub fn is_oauth_token(token: &str) -> bool {
    token.contains("sk-ant-oat")
}

pub fn version() -> String {
    std::env::var(VERSION_ENV)
        .ok()
        .filter(|version| !version.trim().is_empty())
        .unwrap_or_else(|| CLI_VERSION.to_owned())
}

pub fn user_agent() -> String {
    format!("claude-cli/{} (external, cli)", version())
}

fn stainless_os() -> String {
    match std::env::consts::OS {
        "macos" => "MacOS".into(),
        "windows" => "Windows".into(),
        "linux" => "Linux".into(),
        "freebsd" => "FreeBSD".into(),
        other => format!("Other::{other}"),
    }
}

fn stainless_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64".into(),
        "aarch64" => "arm64".into(),
        "x86" => "x86".into(),
        other => format!("other::{other}"),
    }
}

/// omp `buildClaudeCodeBetas` for an agent request.
pub fn betas(thinking: bool, context_management: bool) -> Vec<&'static str> {
    let mut betas: Vec<&str> = AGENT_BETAS
        .into_iter()
        .filter(|beta| context_management || *beta != CONTEXT_MANAGEMENT_BETA)
        .collect();
    if thinking {
        betas.push(EFFORT_BETA);
    }
    betas.push(FALLBACK_CREDIT_BETA);
    betas
}

/// Replaces the request's headers with Claude Code's, in its order, and
/// moves it to the `?beta=true` endpoint.
pub(crate) fn apply_headers(
    wire: &mut WireRequest,
    token: &str,
    session_id: &str,
    api_version: &str,
    betas: &[&str],
) {
    if !wire.url.contains("?beta=true") {
        wire.url.push_str("?beta=true");
    }
    wire.headers = vec![
        ("Accept".into(), "application/json".into()),
        ("Content-Type".into(), "application/json".into()),
        ("User-Agent".into(), user_agent()),
        ("X-Claude-Code-Session-Id".into(), session_id.to_owned()),
        ("X-Stainless-Arch".into(), stainless_arch()),
        ("X-Stainless-Lang".into(), "js".into()),
        ("X-Stainless-OS".into(), stainless_os()),
        ("X-Stainless-Package-Version".into(), SDK_VERSION.into()),
        ("X-Stainless-Retry-Count".into(), "0".into()),
        ("X-Stainless-Runtime".into(), "node".into()),
        ("X-Stainless-Runtime-Version".into(), NODE_VERSION.into()),
        ("X-Stainless-Timeout".into(), "600".into()),
        ("anthropic-beta".into(), betas.join(",")),
        (
            "anthropic-dangerous-direct-browser-access".into(),
            "true".into(),
        ),
        ("anthropic-version".into(), api_version.to_owned()),
        ("Authorization".into(), format!("Bearer {token}")),
        ("x-app".into(), "cli".into()),
        ("Connection".into(), "keep-alive".into()),
        ("Accept-Encoding".into(), "gzip, deflate, br, zstd".into()),
    ];
}

/// The billing line: Claude Code's version plus a three-hex fingerprint of
/// the first user message (characters 4, 7 and 20, counted in UTF-16 units as
/// JavaScript does), with the `cch` placeholder [`attest`] fills in.
pub fn billing_line(first_user_text: &str) -> String {
    let units: Vec<u16> = first_user_text.encode_utf16().collect();
    let sample: String = [4usize, 7, 20]
        .into_iter()
        .map(|index| match units.get(index) {
            Some(&unit) => char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}'),
            None => '0',
        })
        .collect();
    let version = version();
    let digest = Sha256::digest(format!("{BILLING_SALT}{sample}{version}").as_bytes());
    let suffix: String = digest
        .iter()
        .take(2)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()[..3]
        .to_owned();
    format!("{BILLING_PREFIX} cc_version={version}.{suffix}; cc_entrypoint=cli; {CCH_PLACEHOLDER};")
}

/// The system blocks of a subscription request: the billing line, the Claude
/// Code line (carrying the cache breakpoint), then the caller's prompts.
pub(crate) fn system_blocks(
    prompts: Vec<Value>,
    first_user_text: &str,
    cache: Option<&Value>,
) -> Vec<Value> {
    let already = prompts.iter().any(|block| {
        block["text"]
            .as_str()
            .is_some_and(|text| text.starts_with(BILLING_PREFIX))
    });
    if already {
        return prompts;
    }
    let mut identity = json!({"type": "text", "text": SYSTEM_INSTRUCTION});
    identity["cache_control"] = cache
        .cloned()
        .unwrap_or_else(|| json!({"type": "ephemeral"}));
    let mut blocks = Vec::with_capacity(prompts.len() + 2);
    blocks.push(json!({"type": "text", "text": billing_line(first_user_text)}));
    blocks.push(identity);
    blocks.extend(prompts);
    blocks
}

/// The text of the first user message that has any (omp
/// `extractClaudeCodeFirstWireUserMessageText`).
pub(crate) fn first_user_text(messages: &[Value]) -> String {
    for message in messages {
        if message["role"] != "user" {
            continue;
        }
        match &message["content"] {
            Value::String(text) if !text.trim().is_empty() => return text.clone(),
            Value::Array(blocks) => {
                for block in blocks {
                    if block["type"] == "text"
                        && let Some(text) = block["text"]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                    {
                        return text.to_owned();
                    }
                }
                if blocks.iter().any(|block| block["type"] == "image") {
                    return String::new();
                }
            }
            _ => {}
        }
    }
    String::new()
}

pub fn prefix_tool_name(name: &str) -> String {
    if BUILTIN_TOOLS.contains(&name.to_lowercase().as_str()) {
        name.to_owned()
    } else {
        format!("{TOOL_PREFIX}{name}")
    }
}

pub fn strip_tool_name(name: &str) -> &str {
    name.strip_prefix(TOOL_PREFIX).unwrap_or(name)
}

/// Prefixes tool names in the tool list, the tool choice and earlier tool
/// calls.
pub(crate) fn prefix_tools(params: &mut Map<String, Value>) {
    if let Some(Value::Array(tools)) = params.get_mut("tools") {
        for tool in tools {
            if let Some(name) = tool["name"].as_str() {
                tool["name"] = json!(prefix_tool_name(name));
            }
        }
    }
    if let Some(choice) = params.get_mut("tool_choice")
        && let Some(name) = choice["name"].as_str()
    {
        choice["name"] = json!(prefix_tool_name(name));
    }
    if let Some(Value::Array(messages)) = params.get_mut("messages") {
        for message in messages {
            if let Some(Value::Array(blocks)) = message.get_mut("content") {
                for block in blocks {
                    if block["type"] == "tool_use"
                        && let Some(name) = block["name"].as_str()
                    {
                        block["name"] = json!(prefix_tool_name(name));
                    }
                }
            }
        }
    }
}

/// Claude Code's metadata `user_id`: a JSON string with the device, the
/// session and (when known) the account.
pub(crate) fn metadata_user_id(
    session_id: &str,
    account_id: Option<&str>,
    device_id: Option<&str>,
) -> String {
    let device = device_id
        .map(str::to_owned)
        .unwrap_or_else(|| device_id_for(&PROCESS_INSTALL_ID, account_id));
    let mut user = Map::new();
    user.insert("device_id".into(), json!(device));
    user.insert("session_id".into(), json!(session_id));
    if let Some(account) = account_id.filter(|account| !account.is_empty()) {
        user.insert("account_uuid".into(), json!(account));
    }
    Value::Object(user).to_string()
}

/// Used when no store supplied a persistent install id.
static PROCESS_INSTALL_ID: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

/// A stable device id for this install and account.
pub fn device_id_for(install_id: &str, account_id: Option<&str>) -> String {
    let mut hash = Sha256::new();
    hash.update(DEVICE_ID_DOMAIN.as_bytes());
    hash.update([0]);
    hash.update(install_id.as_bytes());
    if let Some(account) = account_id.filter(|account| !account.is_empty()) {
        hash.update([0]);
        hash.update(account.as_bytes());
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Fills the billing line's `cch` attestation: XXH64 of the serialized body
/// (placeholder still in place), low 20 bits as five hex digits. Bodies
/// without the billing line are left alone.
pub fn attest(body: &mut String) {
    let marker = format!("\"system\":[{{\"type\":\"text\",\"text\":\"{BILLING_PREFIX}");
    let Some(marker_at) = body.find(&marker) else {
        return;
    };
    let search_from = marker_at + marker.len();
    let Some(offset) = body[search_from..].find(CCH_PLACEHOLDER) else {
        return;
    };
    if offset > CCH_WINDOW {
        return;
    }
    let at = search_from + offset + "cch=".len();
    let hash = xxhash_rust::xxh64::xxh64(body.as_bytes(), CCH_SEED);
    let cch = format!("{:05x}", hash & 0xfffff);
    body.replace_range(at..at + 5, &cch);
}

/// omp `anthropicIdentityHook`: when the token response left out who signed
/// in, ask Claude Code's bootstrap endpoint. The organization is captured at
/// login only. Failures keep the credentials as they are.
pub(crate) async fn identity_hook(
    ctx: &Ctx<'_>,
    mut credentials: OAuthCredentials,
    exchange: &Exchange<'_>,
) -> OAuthCredentials {
    let with_org = exchange.phase == Phase::Login;
    if credentials.account_id.is_some()
        && credentials.email.is_some()
        && (!with_org || credentials.org_id.is_some())
    {
        return credentials;
    }
    let Some(origin) = origin(exchange.token_url) else {
        return credentials;
    };
    let response = ctx
        .http
        .get(format!(
            "{origin}/api/claude_cli/bootstrap?entrypoint=cli&model={BOOTSTRAP_MODEL}"
        ))
        .header("accept", "application/json, text/plain, */*")
        .header("content-type", "application/json")
        .header("user-agent", format!("claude-code/{}", version()))
        .header("anthropic-beta", OAUTH_BETA)
        .bearer_auth(&credentials.access)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await;
    let Ok(response) = response else {
        return credentials;
    };
    if !response.status().is_success() {
        return credentials;
    }
    let Ok(body) = super::engine::json_body(response).await else {
        return credentials;
    };
    let account = &body["oauth_account"];
    let text = |key: &str| {
        account[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    credentials.account_id = credentials.account_id.or_else(|| text("account_uuid"));
    credentials.email = credentials.email.or_else(|| text("account_email"));
    if with_org {
        credentials.org_id = credentials.org_id.or_else(|| text("organization_uuid"));
        credentials.org_name = credentials.org_name.or_else(|| text("organization_name"));
    }
    credentials
}

/// Where Claude Code keeps its login: `$CLAUDE_CONFIG_DIR/.credentials.json`,
/// else `~/.claude/.credentials.json`. (On macOS it may be in the login
/// keychain instead; see [`ClaudeCodeLogin`].)
pub fn cli_credentials_path(env: &EnvLookup, home: Option<&Path>) -> Option<PathBuf> {
    match env("CLAUDE_CONFIG_DIR").filter(|value| !value.trim().is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join(".credentials.json")),
        None => home.map(|home| home.join(".claude").join(".credentials.json")),
    }
}

/// Claude Code's own login document and where it came from.
#[derive(Clone, Debug)]
pub struct ClaudeCodeLogin {
    pub path: PathBuf,
    /// The document lives in the macOS keychain, not at `path`.
    pub in_keychain: bool,
    document: Value,
}

/// The macOS keychain item Claude Code writes.
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

impl ClaudeCodeLogin {
    /// Reads the file, falling back to the macOS keychain when
    /// `use_keychain` and there is no file. `None` when Claude Code has no
    /// subscription login here.
    pub fn read(path: &Path, use_keychain: bool) -> Result<Option<ClaudeCodeLogin>, AuthError> {
        let (document, in_keychain) = match fs::read(path) {
            Ok(bytes) => (
                serde_json::from_slice(&bytes)
                    .map_err(|error| AuthError::Invalid(format!("{}: {error}", path.display())))?,
                false,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match use_keychain.then(read_keychain).flatten() {
                    Some(document) => (document, true),
                    None => return Ok(None),
                }
            }
            Err(error) => return Err(error.into()),
        };
        let login = ClaudeCodeLogin {
            path: path.to_owned(),
            in_keychain,
            document,
        };
        Ok(login.credentials().map(|_| login))
    }

    pub fn credentials(&self) -> Option<OAuthCredentials> {
        let oauth = &self.document["claudeAiOauth"];
        let access = oauth["accessToken"]
            .as_str()
            .filter(|token| !token.is_empty())?;
        let expires_at = oauth["expiresAt"].as_f64().map_or(0, |ms| ms as u64);
        Some(OAuthCredentials {
            access: access.to_owned(),
            refresh: oauth["refreshToken"].as_str().unwrap_or("").to_owned(),
            expires_ms: expires_at.saturating_sub(EXPIRY_SKEW_MS),
            account_id: oauth["accountUuid"].as_str().map(str::to_owned),
            email: oauth["emailAddress"].as_str().map(str::to_owned),
            ..OAuthCredentials::default()
        })
    }

    /// Writes rotated tokens back where Claude Code reads them, keeping every
    /// other key.
    pub fn write(&mut self, credentials: &OAuthCredentials) -> Result<(), AuthError> {
        if !self.document.is_object() {
            self.document = json!({});
        }
        let oauth = self.document["claudeAiOauth"].take();
        let mut oauth = match oauth {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        oauth.insert("accessToken".into(), json!(credentials.access));
        oauth.insert("refreshToken".into(), json!(credentials.refresh));
        if credentials.expires_ms != 0 {
            oauth.insert(
                "expiresAt".into(),
                json!(credentials.expires_ms + EXPIRY_SKEW_MS),
            );
        }
        self.document["claudeAiOauth"] = Value::Object(oauth);
        if self.in_keychain {
            write_keychain(&self.document)
        } else {
            super::codex::write_document(&self.path, &self.document)
        }
    }
}

#[cfg(target_os = "macos")]
fn read_keychain() -> Option<Value> {
    let output = std::process::Command::new("security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

#[cfg(not(target_os = "macos"))]
fn read_keychain() -> Option<Value> {
    None
}

#[cfg(target_os = "macos")]
fn write_keychain(document: &Value) -> Result<(), AuthError> {
    let account = std::env::var("USER").unwrap_or_else(|_| "moru".into());
    let status = std::process::Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            &account,
            "-w",
        ])
        .arg(document.to_string())
        .output()
        .map_err(|error| AuthError::Keychain(format!("keychain: {error}")))?;
    if status.status.success() {
        Ok(())
    } else {
        Err(AuthError::Keychain(
            "could not save the refreshed Claude Code login to the keychain".into(),
        ))
    }
}

#[cfg(not(target_os = "macos"))]
fn write_keychain(_document: &Value) -> Result<(), AuthError> {
    Err(AuthError::Keychain(
        "Claude Code keeps its login in the keychain only on macOS".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn betas_never_include_long_context() {
        let with = betas(true, true);
        assert_eq!(with.first(), Some(&"claude-code-20250219"));
        assert!(with.contains(&EFFORT_BETA));
        assert_eq!(with.last(), Some(&FALLBACK_CREDIT_BETA));
        assert!(!with.iter().any(|beta| beta.starts_with("context-1m")));
        assert!(!betas(false, false).contains(&CONTEXT_MANAGEMENT_BETA));
    }

    #[test]
    fn billing_line_shape() {
        let line = billing_line("Translate: Diamond Sword");
        let suffix = line
            .split("cc_version=")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .expect("version");
        assert!(suffix.starts_with(&format!("{CLI_VERSION}.")));
        assert_eq!(suffix.len(), CLI_VERSION.len() + 4);
        assert!(line.ends_with("cc_entrypoint=cli; cch=00000;"));
        // Short messages pad with zeros instead of failing.
        assert!(billing_line("").contains("cc_version="));
    }

    #[test]
    fn attestation_fills_the_placeholder_only_in_the_billing_block() {
        let line = billing_line("hello world, this is long enough");
        let mut body =
            json!({"model": "m", "messages": [], "system": [{"type": "text", "text": line}]})
                .to_string();
        let original = body.clone();
        attest(&mut body);
        assert_ne!(body, original);
        assert!(!body.contains(CCH_PLACEHOLDER));
        let at = original.find(CCH_PLACEHOLDER).expect("placeholder") + 4;
        let expected = format!(
            "{:05x}",
            xxhash_rust::xxh64::xxh64(original.as_bytes(), CCH_SEED) & 0xfffff
        );
        assert_eq!(&body[at..at + 5], expected);

        let mut plain = json!({"messages": [{"role": "user", "content": "cch=00000"}]}).to_string();
        let untouched = plain.clone();
        attest(&mut plain);
        assert_eq!(plain, untouched);
    }

    #[test]
    fn tool_prefix_round_trip() {
        assert_eq!(prefix_tool_name("translate"), "_translate");
        assert_eq!(prefix_tool_name("web_search"), "web_search");
        assert_eq!(strip_tool_name("_translate"), "translate");
    }
}
