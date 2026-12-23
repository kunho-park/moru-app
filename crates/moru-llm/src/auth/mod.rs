//! Credentials: API keys, subscription logins and the logins of the coding
//! CLIs a user already has.
//!
//! Ported from omp's `registry/oauth/*` and `registry/engine/*` (see
//! `THIRD_PARTY_NOTICES`), with one deliberate difference: omp keeps tokens
//! in an unencrypted SQLite file, moru keeps them in the OS keychain
//! ([`secret`]) and only the non-secret half (expiry, identity, refresh
//! leases) in a file ([`state`]).
//!
//! Which credential a client uses, first match wins: a key the caller passes,
//! the provider's environment variable, an API key stored with
//! [`AuthStore::set_api_key`], a subscription login made with
//! [`AuthStore::login`], then the Codex CLI's own login when one is on the
//! machine.
//!
//! A Claude plan is not here: Anthropic lets only its own programs use one,
//! so moru runs the person's Claude Code ([`crate::claude_code`]) and never
//! sees its credentials.
//!
//! Google is supported through a Gemini API key and the official Antigravity
//! CLI only ([`antigravity`]): Google has suspended accounts that signed in
//! through third-party apps, so moru never runs Google's OAuth itself.

pub mod antigravity;
pub mod callback;
pub mod codex;
pub mod device;
pub mod engine;
pub mod pkce;
pub mod rules;
pub mod secret;
pub mod state;
mod store;

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use device::Pacing;
pub(crate) use store::default_data_dir;
pub use store::{
    AuthStore, AuthStoreBuilder, KeySource, LoginSummary, LoginSupport, ProviderStatus,
    SourceStatus,
};

pub(crate) type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Expiry of a credential that never expires (a minted API key).
pub const NEVER_EXPIRES: u64 = 8_640_000_000_000_000;

/// A subscription login's tokens and identity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthCredentials {
    pub access: String,
    #[serde(default)]
    pub refresh: String,
    /// Epoch milliseconds after which the access token should be refreshed
    /// (the provider's skew already taken off).
    #[serde(default)]
    pub expires_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
    /// The OpenID token of the last exchange, kept only to write it back into
    /// the Codex CLI's own file.
    #[serde(skip)]
    pub id_token: Option<String>,
}

/// Refresh this long before the recorded expiry.
const REFRESH_MARGIN_MS: u64 = 60_000;

impl OAuthCredentials {
    pub fn needs_refresh(&self, now_ms: u64) -> bool {
        self.expires_ms != 0 && self.expires_ms <= now_ms + REFRESH_MARGIN_MS
    }
}

/// What a client needs from a credential for one request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedCredential {
    pub token: String,
    pub account_id: Option<String>,
}

type CredentialFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ResolvedCredential, AuthError>> + Send + 'a>>;

/// A credential looked up (and refreshed if need be) right before each
/// request.
pub trait CredentialSource: Send + Sync {
    fn credential(&self) -> CredentialFuture<'_>;
}

/// What a Claude sign-in's token pasted as an API key is told.
pub const CLAUDE_TOKEN: &str = "this is a Claude sign-in's token, not an API key: use the plan through Claude Code (`claude-code`), or an API key from platform.claude.com";

/// Whether `key` is a Claude sign-in's token (`sk-ant-oat…`), which Anthropic
/// takes from Claude Code only.
pub fn is_claude_token(key: &str) -> bool {
    key.contains("sk-ant-oat")
}

/// Why a credential operation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    NotLoggedIn {
        provider: String,
    },
    /// The login ran out and cannot be refreshed: sign in again.
    Expired {
        provider: String,
        detail: String,
    },
    Unsupported {
        provider: String,
        reason: String,
    },
    /// The provider only accepts this exact callback port and it is taken.
    PortInUse {
        port: u16,
    },
    /// The browser came back with a `state` this login did not send.
    StateMismatch,
    Denied(String),
    Timeout(String),
    Cancelled,
    Http {
        what: String,
        status: Option<u16>,
        body: String,
    },
    /// A response without the fields the login needs.
    Invalid(String),
    Keychain(String),
    Io(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthError::NotLoggedIn { provider } => {
                write!(
                    f,
                    "`{provider}` is not signed in: run `moru auth login {provider}`"
                )
            }
            AuthError::Expired { provider, detail } => write!(
                f,
                "the `{provider}` login has expired ({detail}): run `moru auth login {provider}` again"
            ),
            AuthError::Unsupported { provider, reason } => {
                write!(f, "moru cannot sign in to `{provider}`: {reason}")
            }
            AuthError::PortInUse { port } => write!(
                f,
                "port {port} is in use, and the provider only accepts this exact callback port"
            ),
            AuthError::StateMismatch => {
                f.write_str("the sign-in came back with the wrong state; start it again")
            }
            AuthError::Denied(reason) => write!(f, "sign-in refused: {reason}"),
            AuthError::Timeout(what) => write!(f, "timed out: {what}"),
            AuthError::Cancelled => f.write_str("sign-in cancelled"),
            AuthError::Http { what, status, body } => {
                let body: String = body.chars().take(300).collect();
                match status {
                    Some(status) => write!(f, "{what} failed: {status} {body}"),
                    None => write!(f, "{what} failed: {body}"),
                }
            }
            AuthError::Invalid(reason) => f.write_str(reason),
            AuthError::Keychain(reason) => f.write_str(reason),
            AuthError::Io(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<std::io::Error> for AuthError {
    fn from(error: std::io::Error) -> Self {
        AuthError::Io(error.to_string())
    }
}

/// What the user has to do in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthPrompt {
    pub url: String,
    pub instructions: Option<String>,
    /// The code to type in, for device-code logins.
    pub user_code: Option<String>,
}

type Notify<T> = Box<dyn Fn(&T) + Send + Sync>;

/// How a login talks to its caller.
pub struct LoginOptions {
    /// Called once the browser should open.
    pub on_auth: Notify<AuthPrompt>,
    pub on_progress: Notify<str>,
    /// Lines the user pastes: a redirect URL or an authorization code, for
    /// when the browser cannot reach this machine's callback.
    pub manual_input: Option<mpsc::UnboundedReceiver<String>>,
    /// Use the device-code login even if the browser callback would work.
    pub prefer_device: bool,
    /// How long to wait for the browser.
    pub timeout: Duration,
    pub pacing: Pacing,
}

impl Default for LoginOptions {
    fn default() -> Self {
        LoginOptions {
            on_auth: Box::new(|_| {}),
            on_progress: Box::new(|_| {}),
            manual_input: None,
            prefer_device: false,
            timeout: Duration::from_secs(300),
            pacing: Pacing::default(),
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}
