//! The login and refresh descriptions in `rules.json` (omp's compiled
//! `rules/auth/*.kdl`, `CompiledAuthProvider` in `compat/types.ts`).
//!
//! Most subscription logins are data: an authorization-code or device-code
//! grant against declared endpoints, a declared token request and a map from
//! the token response onto credentials. [`super::engine`] runs them. A rule
//! that names a hook moru has not ported is reported, not guessed at.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;

/// One `auth.providers[]` row.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRule {
    pub id: String,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub login: Option<Login>,
    #[serde(default, deserialize_with = "lenient")]
    pub refresh: Option<Refresh>,
    /// Environment variables holding a ready OAuth token.
    #[serde(default)]
    pub oauth_token_env: Vec<String>,
}

/// Deserializes or yields `None`, so one rule shape moru does not model
/// never hides the rest of the catalog.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum Login {
    #[serde(rename = "oauth-code")]
    OAuthCode(Box<OAuthCodeLogin>),
    #[serde(rename = "device-code")]
    DeviceCode(Box<DeviceCodeLogin>),
    #[serde(rename = "api-key")]
    ApiKey(ApiKeyLogin),
    /// A provider-specific TypeScript login in omp.
    #[serde(rename = "custom")]
    Custom { hook: String },
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyLogin {
    pub auth_url: Option<String>,
    pub instructions: Option<String>,
    pub prompt: Option<String>,
    pub placeholder: Option<String>,
}

/// A value in a rule: an environment override, then a literal (maybe base64)
/// or a hook.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct RuleValue {
    pub value: Option<String>,
    #[serde(default)]
    pub env: Vec<String>,
    pub hook: Option<String>,
    pub encoding: Option<String>,
}

impl RuleValue {
    pub fn literal(value: impl Into<String>) -> RuleValue {
        RuleValue {
            value: Some(value.into()),
            ..RuleValue::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyEncoding {
    #[default]
    Form,
    Json,
}

/// A declared POST to a token-style endpoint.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRequest {
    pub url: RuleValue,
    #[serde(default)]
    pub body: BodyEncoding,
    /// Send the grant's standard parameters as well as `params`.
    #[serde(default)]
    pub standard: bool,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Callback {
    pub port: u16,
    pub path: String,
    pub hostname: String,
    /// The provider accepts any loopback port, so a busy one may be swapped.
    #[serde(default)]
    pub port_fallback: bool,
    #[serde(default)]
    pub manual_only: bool,
    #[serde(default)]
    pub native_scheme: bool,
    pub redirect_uri: Option<RuleValue>,
}

/// Where one credential field comes from in a token response.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CredentialField {
    /// A dot path into the JSON body.
    pub path: Option<String>,
    /// Claims of the access token (a JWT), tried in order.
    #[serde(default)]
    pub claim: Vec<String>,
    pub literal: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum Expiry {
    #[serde(rename = "seconds", rename_all = "camelCase")]
    Seconds {
        path: String,
        #[serde(default)]
        skew_ms: u64,
        from_path: Option<String>,
        fallback_ms: Option<u64>,
    },
    #[serde(rename = "jwt", rename_all = "camelCase")]
    Jwt {
        #[serde(default)]
        skew_ms: u64,
        fallback_ms: Option<u64>,
    },
    #[serde(rename = "never")]
    Never,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialMap {
    pub access: CredentialField,
    pub refresh: Option<CredentialField>,
    pub expires: Expiry,
    pub email: Option<CredentialField>,
    pub account_id: Option<CredentialField>,
    pub org_id: Option<CredentialField>,
    pub org_name: Option<CredentialField>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Userinfo {
    pub url: String,
    pub email: Option<String>,
    pub account_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteKey {
    pub prefix: String,
    pub validate_url: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StateKind {
    #[default]
    Hex,
    Uuid,
    None,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCodeLogin {
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default = "space")]
    pub scope_separator: String,
    #[serde(default)]
    pub pkce: bool,
    #[serde(default)]
    pub state: StateKind,
    #[serde(default)]
    pub standard_authorize_params: bool,
    #[serde(default)]
    pub authorize_params: BTreeMap<String, String>,
    pub client_id: Option<RuleValue>,
    pub client_secret: Option<RuleValue>,
    pub base_url: Option<RuleValue>,
    pub auth_url: Option<RuleValue>,
    pub authorize_url: RuleValue,
    pub instructions: Option<String>,
    pub callback: Callback,
    pub token: TokenRequest,
    pub userinfo: Option<Userinfo>,
    pub after_exchange: Option<String>,
    pub credential: CredentialMap,
    pub paste_key: Option<PasteKey>,
}

/// Which fields of the device-authorization response hold what.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceResponse {
    pub user_code: String,
    pub device_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub interval: Option<String>,
    pub expires_in: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCodeLogin {
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default = "space")]
    pub scope_separator: String,
    pub client_id: RuleValue,
    pub base_url: Option<RuleValue>,
    pub headers_hook: Option<String>,
    pub device: TokenRequest,
    pub token: TokenRequest,
    pub response: DeviceResponse,
    #[serde(default)]
    pub instructions: String,
    pub userinfo: Option<Userinfo>,
    pub after_exchange: Option<String>,
    pub credential: CredentialMap,
}

fn space() -> String {
    " ".into()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum Refresh {
    #[serde(rename = "request")]
    Request(Box<RefreshRequest>),
    #[serde(rename = "hook")]
    Hook { hook: String },
    #[serde(rename = "none")]
    None,
}

/// A refresh-token grant against a declared endpoint.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    #[serde(default)]
    pub require: Vec<String>,
    pub token: TokenRequest,
    pub credential: CredentialMap,
    pub after_refresh: Option<String>,
    pub userinfo: Option<Userinfo>,
    pub headers_hook: Option<String>,
}

#[derive(Deserialize)]
struct RulesFile {
    auth: AuthSection,
}

#[derive(Deserialize)]
struct AuthSection {
    providers: Vec<AuthRule>,
}

static RULES: LazyLock<BTreeMap<String, AuthRule>> = LazyLock::new(|| {
    let file: RulesFile =
        serde_json::from_str(crate::catalog::RULES_JSON).expect("the vendored rules.json parses");
    file.auth
        .providers
        .into_iter()
        .map(|mut rule| {
            // omp signs in with Claude Code's own client. Only Claude Code may:
            // moru runs that program instead (`crate::claude_code`).
            if rule.id == ANTHROPIC {
                rule.login = None;
                rule.refresh = None;
                rule.oauth_token_env.clear();
            }
            (rule.id.clone(), rule)
        })
        .collect()
});

/// Anthropic's API, which takes an API key and nothing else.
pub(crate) const ANTHROPIC: &str = "anthropic";

/// The vendored auth rule for `provider`.
pub fn auth_rule(provider: &str) -> Option<&'static AuthRule> {
    RULES.get(provider)
}

/// Every vendored auth rule, by provider id.
pub fn auth_rules() -> &'static BTreeMap<String, AuthRule> {
    &RULES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_rules_parse() {
        let codex = auth_rule("openai-codex").expect("codex rule");
        let Some(Login::OAuthCode(login)) = &codex.login else {
            panic!("codex logs in with an authorization code");
        };
        assert_eq!(login.callback.port, 1455);
        assert_eq!(login.callback.path, "/auth/callback");
        assert!(!login.callback.port_fallback);
        assert_eq!(
            login
                .callback
                .redirect_uri
                .as_ref()
                .and_then(|uri| uri.value.as_deref()),
            Some("http://localhost:1455/auth/callback")
        );
        assert!(login.pkce);
        assert!(matches!(codex.refresh, Some(Refresh::Request(_))));

        let router = auth_rule("openrouter").expect("openrouter rule");
        let Some(Login::OAuthCode(login)) = &router.login else {
            panic!("openrouter logs in with an authorization code");
        };
        assert!(matches!(login.token.body, BodyEncoding::Json));

        let xai = auth_rule("xai-oauth").expect("xai rule");
        assert!(matches!(xai.login, Some(Login::DeviceCode(_))));
        assert!(matches!(
            auth_rule("github-copilot").and_then(|rule| rule.login.as_ref()),
            Some(Login::Custom { .. })
        ));
    }
}
