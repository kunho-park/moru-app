//! Runs the logins and refreshes `rules.json` describes, ported from omp
//! `registry/engine/{common,oauth-code,device-code,refresh}.ts`: resolving
//! rule values, `{placeholder}` templates, token requests, and projecting a
//! token response onto [`OAuthCredentials`].
//!
//! Hooks are omp's escape hatch for provider code. The ones moru needs for the
//! logins it ships are ported here or in the provider modules;
//! [`missing_hooks`] names the rest so a login that needs one is refused up
//! front instead of half-working.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine;
use reqwest::Url;
use serde_json::{Map, Value};

use super::callback::{CallbackServer, wait_for_code};
use super::device::{PollOutcome, poll_device_code};
use super::rules::{
    AuthRule, BodyEncoding, CredentialField, CredentialMap, DeviceCodeLogin, Expiry, Login,
    OAuthCodeLogin, Refresh, RefreshRequest, RuleValue, StateKind, TokenRequest, Userinfo,
};
use super::{
    AuthError, AuthPrompt, EnvLookup, LoginOptions, NEVER_EXPIRES, OAuthCredentials, codex, now_ms,
    pkce,
};

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a device code is waited for when the provider does not say.
const DEVICE_CODE_SECONDS: f64 = 15.0 * 60.0;
const XAI_DISCOVERY_URL: &str = "https://auth.x.ai/.well-known/openid-configuration";

/// What every engine call needs.
pub(crate) struct Ctx<'a> {
    pub http: &'a reqwest::Client,
    pub env: &'a EnvLookup,
    pub provider: &'a str,
}

/// Whether credentials came from a login or a refresh (hooks behave
/// differently: identity is captured at login and kept on refresh).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Login,
    Refresh,
}

/// Why a refresh happens, sent to OpenAI as `refresh_reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshReason {
    /// The access token is about to expire.
    Expiry,
    /// The provider answered 401 with the current token.
    Unauthorized,
}

const AFTER_EXCHANGE_HOOKS: [&str; 1] = ["openai-codex-profile"];
const VALUE_HOOKS: [&str; 1] = ["xai-token-endpoint"];

/// The omp hooks a rule needs that moru has not ported.
pub fn missing_hooks(rule: &AuthRule) -> Vec<String> {
    let mut missing = Vec::new();
    let mut value = |value: Option<&RuleValue>| {
        if let Some(hook) = value.and_then(|value| value.hook.as_deref())
            && !VALUE_HOOKS.contains(&hook)
        {
            missing.push(hook.to_owned());
        }
    };
    match &rule.login {
        Some(Login::OAuthCode(login)) => {
            for field in [
                login.client_id.as_ref(),
                login.client_secret.as_ref(),
                login.base_url.as_ref(),
                login.auth_url.as_ref(),
                Some(&login.authorize_url),
                Some(&login.token.url),
                login.callback.redirect_uri.as_ref(),
            ] {
                value(field);
            }
        }
        Some(Login::DeviceCode(login)) => {
            for field in [
                Some(&login.client_id),
                login.base_url.as_ref(),
                Some(&login.device.url),
                Some(&login.token.url),
            ] {
                value(field);
            }
        }
        _ => {}
    }
    if let Some(Refresh::Request(request)) = &rule.refresh {
        let token = &request.token;
        value(Some(&token.url));
    }
    let after = match &rule.login {
        Some(Login::OAuthCode(login)) => login.after_exchange.as_deref(),
        Some(Login::DeviceCode(login)) => login.after_exchange.as_deref(),
        _ => None,
    };
    let headers = match &rule.login {
        Some(Login::DeviceCode(login)) => login.headers_hook.as_deref(),
        _ => None,
    };
    for hook in [after, headers].into_iter().flatten() {
        if !AFTER_EXCHANGE_HOOKS.contains(&hook) {
            missing.push(hook.to_owned());
        }
    }
    match &rule.refresh {
        Some(Refresh::Request(request)) => {
            for hook in [
                request.after_refresh.as_deref(),
                request.headers_hook.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if !AFTER_EXCHANGE_HOOKS.contains(&hook) {
                    missing.push(hook.to_owned());
                }
            }
        }
        Some(Refresh::Hook { hook }) => missing.push(hook.clone()),
        _ => {}
    }
    if let Some(Login::Custom { hook }) = &rule.login {
        missing.push(hook.clone());
    }
    missing.sort();
    missing.dedup();
    missing
}

/// Resolves a rule value: environment override, hook, then the literal.
pub(crate) async fn resolve_value(ctx: &Ctx<'_>, value: &RuleValue) -> Result<String, AuthError> {
    for name in &value.env {
        if let Some(found) = (ctx.env)(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            return Ok(found);
        }
    }
    if let Some(hook) = &value.hook {
        return match hook.as_str() {
            "xai-token-endpoint" => xai_token_endpoint(ctx).await,
            other => Err(AuthError::Unsupported {
                provider: ctx.provider.to_owned(),
                reason: format!("it needs omp's `{other}` hook, which moru has not ported"),
            }),
        };
    }
    let literal = value.value.clone().unwrap_or_default();
    if value.encoding.as_deref() == Some("base64") {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(literal.trim())
            .map_err(|_| {
                AuthError::Invalid("a base64 value in rules.json does not decode".into())
            })?;
        return String::from_utf8(bytes)
            .map_err(|_| AuthError::Invalid("a base64 value in rules.json is not text".into()));
    }
    Ok(literal)
}

async fn optional_value(
    ctx: &Ctx<'_>,
    value: Option<&RuleValue>,
) -> Result<Option<String>, AuthError> {
    match value {
        Some(value) => Ok(Some(resolve_value(ctx, value).await?)),
        None => Ok(None),
    }
}

/// xAI publishes its token endpoint through OIDC discovery; only an HTTPS
/// endpoint on x.ai is accepted, since every refresh token goes there.
async fn xai_token_endpoint(ctx: &Ctx<'_>) -> Result<String, AuthError> {
    let what = "xAI OIDC discovery";
    let response = ctx
        .http
        .get(XAI_DISCOVERY_URL)
        .header("accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| http_error(what, None, error.to_string()))?;
    let status = response.status().as_u16();
    let body = json_body(response)
        .await
        .map_err(|error| http_error(what, Some(status), error))?;
    let endpoint = body["token_endpoint"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_owned();
    let valid = Url::parse(&endpoint).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "x.ai" || host.ends_with(".x.ai"))
    });
    if !valid {
        return Err(AuthError::Invalid(format!(
            "invalid xAI token_endpoint: {endpoint}"
        )));
    }
    Ok(endpoint)
}

/// A response body parsed as JSON.
pub(crate) async fn json_body(response: reqwest::Response) -> Result<Value, String> {
    let text = response.text().await.map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

fn http_error(what: &str, status: Option<u16>, body: String) -> AuthError {
    AuthError::Http {
        what: what.to_owned(),
        status,
        body,
    }
}

/// Template variables; a missing or `None` variable renders empty.
pub(crate) type Vars = BTreeMap<&'static str, Option<String>>;

/// Replaces `{name}` placeholders (lowercase letters and `_`).
pub(crate) fn template(text: &str, vars: &Vars) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if close > 0
                    && after[..close]
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_') =>
            {
                let name = &after[..close];
                if let Some(Some(value)) = vars.get(name) {
                    out.push_str(value);
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A token-style response: the status and the parsed body (a JSON string
/// value when the body is not JSON).
pub(crate) struct TokenResponse {
    pub status: u16,
    pub body: Value,
}

impl TokenResponse {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// One declared POST. `standard` holds the grant's baseline parameters (sent
/// when the rule keeps them), the rule's own `params` are templated over
/// them. A non-2xx answer is an error unless `accept_errors`.
pub(crate) async fn post_token_request(
    ctx: &Ctx<'_>,
    request: &TokenRequest,
    standard: &[(&str, Option<String>)],
    vars: &Vars,
    extra_headers: &[(String, String)],
    what: &str,
    accept_errors: bool,
) -> Result<TokenResponse, AuthError> {
    let url = template(&resolve_value(ctx, &request.url).await?, vars);
    let mut params: Vec<(String, String)> = Vec::new();
    let mut put = |key: &str, value: String| match params.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => params.push((key.to_owned(), value)),
    };
    if request.standard {
        for (key, value) in standard {
            if let Some(value) = value {
                put(key, value.clone());
            }
        }
    }
    for (key, value) in &request.params {
        put(key, template(value, vars));
    }
    let mut builder = ctx.http.post(&url).timeout(
        request
            .timeout_ms
            .map_or(DEFAULT_REQUEST_TIMEOUT, Duration::from_millis),
    );
    for (key, value) in extra_headers {
        builder = builder.header(key.as_str(), value.as_str());
    }
    for (key, value) in &request.headers {
        builder = builder.header(key.as_str(), template(value, vars));
    }
    builder = match request.body {
        BodyEncoding::Json => {
            let object: Map<String, Value> = params
                .into_iter()
                .map(|(key, value)| (key, Value::String(value)))
                .collect();
            builder
                .header("content-type", "application/json")
                .body(Value::Object(object).to_string())
        }
        BodyEncoding::Form => builder
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form_body(&params)),
    };
    let response = builder.send().await.map_err(|error| {
        http_error(&format!("{} {what}", ctx.provider), None, error.to_string())
    })?;
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    let response = TokenResponse { status, body };
    if !response.ok() && !accept_errors {
        return Err(http_error(
            &format!("{} {what}", ctx.provider),
            Some(status),
            body_text(&response.body),
        ));
    }
    Ok(response)
}

pub(crate) fn form_body(params: &[(String, String)]) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

pub(crate) fn body_text(body: &Value) -> String {
    match body {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Reads a dot path (`account.email_address`).
pub(crate) fn json_path<'v>(body: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.')
        .try_fold(body, |current, segment| current.get(segment))
}

fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The payload of a JWT, unverified; `None` for anything that is not one.
pub fn jwt_claims(token: &str) -> Option<Map<String, Value>> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || payload.is_empty() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    match serde_json::from_slice(&decoded).ok()? {
        Value::Object(claims) => Some(claims),
        _ => None,
    }
}

fn read_field(
    field: Option<&CredentialField>,
    body: &Value,
    claims: Option<&Map<String, Value>>,
) -> Option<String> {
    let field = field?;
    if let Some(path) = &field.path
        && let Some(value) = scalar(json_path(body, path))
    {
        return Some(value);
    }
    for claim in &field.claim {
        if let Some(value) = scalar(claims.and_then(|claims| claims.get(claim))) {
            return Some(value);
        }
    }
    field.literal.clone()
}

/// omp `mapCredentials`: a missing refresh token keeps `previous`'s (grants
/// that do not rotate).
pub(crate) fn map_credentials(
    provider: &str,
    map: &CredentialMap,
    body: &Value,
    previous: Option<&OAuthCredentials>,
) -> Result<OAuthCredentials, AuthError> {
    let direct = read_field(Some(&map.access), body, None);
    let claims = direct.as_deref().and_then(jwt_claims);
    let Some(access) = direct.or_else(|| read_field(Some(&map.access), body, claims.as_ref()))
    else {
        let excerpt: String = body_text(body).chars().take(500).collect();
        return Err(AuthError::Invalid(format!(
            "{provider} token response has no access token: {excerpt}"
        )));
    };
    let now = now_ms();
    let expires_ms = match &map.expires {
        Expiry::Never => NEVER_EXPIRES,
        Expiry::Jwt {
            skew_ms,
            fallback_ms,
        } => claims
            .as_ref()
            .and_then(|claims| claims.get("exp"))
            .and_then(Value::as_f64)
            .map(|exp| ((exp * 1000.0) as u64).saturating_sub(*skew_ms))
            .unwrap_or(now + fallback_ms.unwrap_or(3_600_000)),
        Expiry::Seconds {
            path,
            skew_ms,
            from_path,
            fallback_ms,
        } => match json_path(body, path).and_then(Value::as_f64) {
            Some(seconds) => {
                let base = from_path
                    .as_deref()
                    .and_then(|from| json_path(body, from))
                    .and_then(Value::as_f64)
                    .map_or(now, |from| (from * 1000.0) as u64);
                (base + (seconds * 1000.0) as u64).saturating_sub(*skew_ms)
            }
            None => match fallback_ms {
                Some(fallback) => now + fallback,
                None => {
                    return Err(AuthError::Invalid(format!(
                        "{provider} token response has no `{path}`"
                    )));
                }
            },
        },
    };
    Ok(OAuthCredentials {
        refresh: read_field(map.refresh.as_ref(), body, claims.as_ref())
            .or_else(|| previous.map(|previous| previous.refresh.clone()))
            .unwrap_or_default(),
        expires_ms,
        account_id: read_field(map.account_id.as_ref(), body, claims.as_ref()),
        email: read_field(map.email.as_ref(), body, claims.as_ref()),
        org_id: read_field(map.org_id.as_ref(), body, claims.as_ref()),
        org_name: read_field(map.org_name.as_ref(), body, claims.as_ref()),
        id_token: None,
        access,
    })
}

/// The declared userinfo GET; a failure leaves identity unset.
async fn apply_userinfo(
    ctx: &Ctx<'_>,
    userinfo: Option<&Userinfo>,
    mut credentials: OAuthCredentials,
    vars: &Vars,
) -> OAuthCredentials {
    let Some(userinfo) = userinfo else {
        return credentials;
    };
    let response = ctx
        .http
        .get(template(&userinfo.url, vars))
        .bearer_auth(&credentials.access)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await;
    let Ok(response) = response else {
        return credentials;
    };
    if !response.status().is_success() {
        return credentials;
    }
    let Ok(body) = json_body(response).await else {
        return credentials;
    };
    if let Some(email) = userinfo
        .email
        .as_deref()
        .and_then(|path| scalar(json_path(&body, path)))
    {
        credentials.email = Some(email);
    }
    if let Some(account) = userinfo
        .account_id
        .as_deref()
        .and_then(|path| scalar(json_path(&body, path)))
    {
        credentials.account_id = Some(account);
    }
    credentials
}

pub(crate) struct Exchange<'a> {
    pub phase: Phase,
    pub raw: &'a Value,
    pub stored: Option<&'a OAuthCredentials>,
}

async fn after_exchange(
    ctx: &Ctx<'_>,
    hook: Option<&str>,
    credentials: OAuthCredentials,
    exchange: Exchange<'_>,
) -> Result<OAuthCredentials, AuthError> {
    match hook {
        None => Ok(credentials),
        Some("openai-codex-profile") => codex::profile_hook(ctx.provider, credentials, &exchange),
        Some(other) => Err(AuthError::Unsupported {
            provider: ctx.provider.to_owned(),
            reason: format!("it needs omp's `{other}` hook, which moru has not ported"),
        }),
    }
}

/// An authorization-code login with a loopback callback (omp
/// `DeclarativeOAuthCodeFlow`).
pub(crate) async fn login_oauth_code(
    ctx: &Ctx<'_>,
    rule: &OAuthCodeLogin,
    options: &mut LoginOptions,
) -> Result<OAuthCredentials, AuthError> {
    let state = match rule.state {
        StateKind::Hex => pkce::hex_state(),
        StateKind::Uuid => uuid::Uuid::new_v4().to_string(),
        StateKind::None => String::new(),
    };
    let callback = &rule.callback;
    let redirect_override = optional_value(ctx, callback.redirect_uri.as_ref()).await?;
    let mut server = if callback.manual_only {
        None
    } else {
        Some(
            CallbackServer::bind(
                &callback.hostname,
                callback.port,
                &callback.path,
                &state,
                callback.port_fallback && redirect_override.is_none(),
            )
            .await?,
        )
    };
    let redirect_uri = redirect_override.unwrap_or_else(|| {
        let port = server.as_ref().map_or(callback.port, CallbackServer::port);
        format!("http://{}:{port}{}", callback.hostname, callback.path)
    });
    if let Some(server) = &server
        && server.port() != callback.port
    {
        (options.on_progress)(&format!(
            "port {} is busy, so the callback uses port {}",
            callback.port,
            server.port()
        ));
    }

    let client_id = optional_value(ctx, rule.client_id.as_ref()).await?;
    let client_secret = optional_value(ctx, rule.client_secret.as_ref()).await?;
    let base = optional_value(ctx, rule.base_url.as_ref())
        .await?
        .map(|base| base.trim_end_matches('/').to_owned());
    let auth = optional_value(ctx, rule.auth_url.as_ref())
        .await?
        .map(|auth| auth.trim_end_matches('/').to_owned());
    let pkce = rule.pkce.then(pkce::Pkce::generate);
    let scope = (!rule.scopes.is_empty()).then(|| rule.scopes.join(&rule.scope_separator));
    let vars: Vars = BTreeMap::from([
        ("client_id", client_id.clone()),
        ("redirect_uri", Some(redirect_uri.clone())),
        ("scope", scope.clone()),
        ("state", Some(state.clone())),
        ("code_challenge", pkce.as_ref().map(|p| p.challenge.clone())),
        ("base", base.clone()),
        ("auth", auth.clone()),
    ]);
    let mut params: Vec<(String, String)> = Vec::new();
    let mut put = |key: &str, value: String| match params.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => params.push((key.to_owned(), value)),
    };
    if rule.standard_authorize_params {
        if let Some(client_id) = &client_id {
            put("client_id", client_id.clone());
        }
        put("response_type", "code".into());
        put("redirect_uri", redirect_uri.clone());
        if let Some(scope) = &scope {
            put("scope", scope.clone());
        }
        if let Some(pkce) = &pkce {
            put("code_challenge", pkce.challenge.clone());
            put("code_challenge_method", "S256".into());
        }
        if !state.is_empty() {
            put("state", state.clone());
        }
    }
    for (key, value) in &rule.authorize_params {
        put(key, template(value, &vars));
    }
    let authorize_url = template(&resolve_value(ctx, &rule.authorize_url).await?, &vars);
    let url = format!("{authorize_url}?{}", form_body(&params));
    (options.on_auth)(&AuthPrompt {
        url,
        instructions: rule.instructions.clone(),
        user_code: None,
    });
    (options.on_progress)("waiting for the browser sign-in");

    let manual = options.manual_input.as_mut();
    let result = match server.as_mut() {
        Some(server) => server.wait(&state, manual, options.timeout).await?,
        None => wait_for_code(None, &state, manual, options.timeout).await?,
    };
    drop(server);
    (options.on_progress)("exchanging the authorization code");

    if let Some(paste) = &rule.paste_key
        && result.code.starts_with(&paste.prefix)
    {
        return Ok(OAuthCredentials {
            access: result.code,
            expires_ms: NEVER_EXPIRES,
            ..OAuthCredentials::default()
        });
    }
    // Some providers echo `code#state`; the fragment wins.
    let (code, exchange_state) = match result.code.split_once('#') {
        Some((code, fragment)) if !fragment.is_empty() => (code.to_owned(), fragment.to_owned()),
        Some((code, _)) => (code.to_owned(), result.state.clone()),
        None => (result.code.clone(), result.state.clone()),
    };
    if !state.is_empty() && !exchange_state.is_empty() && exchange_state != state {
        return Err(AuthError::StateMismatch);
    }
    let verifier = pkce.map(|pkce| pkce.verifier);
    let token_vars: Vars = BTreeMap::from([
        ("code", Some(code.clone())),
        ("state", Some(state.clone())),
        ("redirect_uri", Some(redirect_uri.clone())),
        ("code_verifier", verifier.clone()),
        ("client_id", client_id.clone()),
        ("client_secret", client_secret.clone()),
        ("base", base),
        ("auth", auth),
    ]);
    let response = post_token_request(
        ctx,
        &rule.token,
        &[
            ("grant_type", Some("authorization_code".into())),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code", Some(code)),
            ("redirect_uri", Some(redirect_uri)),
            ("code_verifier", verifier),
        ],
        &token_vars,
        &[],
        "token exchange",
        false,
    )
    .await?;
    let credentials = map_credentials(ctx.provider, &rule.credential, &response.body, None)?;
    let credentials = apply_userinfo(ctx, rule.userinfo.as_ref(), credentials, &token_vars).await;
    after_exchange(
        ctx,
        rule.after_exchange.as_deref(),
        credentials,
        Exchange {
            phase: Phase::Login,
            raw: &response.body,
            stored: None,
        },
    )
    .await
}

fn number_at(body: &Value, path: Option<&str>) -> Option<f64> {
    json_path(body, path?).and_then(Value::as_f64)
}

fn string_at(body: &Value, path: Option<&str>) -> Option<String> {
    json_path(body, path?)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// An RFC 8628 device-code login (omp `createDeviceCodeLogin`).
pub(crate) async fn login_device_code(
    ctx: &Ctx<'_>,
    rule: &DeviceCodeLogin,
    options: &mut LoginOptions,
) -> Result<OAuthCredentials, AuthError> {
    let client_id = resolve_value(ctx, &rule.client_id).await?;
    let base = optional_value(ctx, rule.base_url.as_ref()).await?;
    let scope = (!rule.scopes.is_empty()).then(|| rule.scopes.join(&rule.scope_separator));
    let vars: Vars = BTreeMap::from([
        ("client_id", Some(client_id.clone())),
        ("scope", scope.clone()),
        ("base", base.clone()),
    ]);
    (options.on_progress)("requesting a device code");
    let device = post_token_request(
        ctx,
        &rule.device,
        &[("client_id", Some(client_id.clone())), ("scope", scope)],
        &vars,
        &[],
        "device authorization",
        true,
    )
    .await?;
    if !device.ok() {
        return Err(http_error(
            &format!("{} device authorization", ctx.provider),
            Some(device.status),
            body_text(&device.body),
        ));
    }
    let fields = &rule.response;
    let user_code = string_at(&device.body, Some(&fields.user_code));
    let device_code = string_at(&device.body, Some(&fields.device_code));
    let verification = string_at(&device.body, Some(&fields.verification_uri));
    let (Some(user_code), Some(device_code), Some(verification)) =
        (user_code, device_code, verification)
    else {
        return Err(AuthError::Invalid(format!(
            "{} device authorization response is missing fields",
            ctx.provider
        )));
    };
    let complete = string_at(&device.body, fields.verification_uri_complete.as_deref());
    let instructions = template(
        &rule.instructions,
        &BTreeMap::from([("user_code", Some(user_code.clone()))]),
    );
    (options.on_auth)(&AuthPrompt {
        url: complete.unwrap_or(verification),
        instructions: (!instructions.is_empty()).then_some(instructions),
        user_code: Some(user_code),
    });
    (options.on_progress)("waiting for the device sign-in");

    let mut poll_vars = vars.clone();
    poll_vars.insert("device_code", Some(device_code.clone()));
    // Resolve the endpoint once: it may come from discovery.
    let token_url = template(&resolve_value(ctx, &rule.token.url).await?, &poll_vars);
    let token_request = TokenRequest {
        url: RuleValue::literal(token_url),
        ..rule.token.clone()
    };
    let provider = ctx.provider;
    let body = poll_device_code(
        options.pacing,
        number_at(&device.body, fields.interval.as_deref()),
        number_at(&device.body, fields.expires_in.as_deref()).or(Some(DEVICE_CODE_SECONDS)),
        || {
            let token_request = &token_request;
            let poll_vars = &poll_vars;
            let client_id = client_id.clone();
            let device_code = device_code.clone();
            async move {
                let response = match post_token_request(
                    ctx,
                    token_request,
                    &[
                        (
                            "grant_type",
                            Some("urn:ietf:params:oauth:grant-type:device_code".into()),
                        ),
                        ("client_id", Some(client_id)),
                        ("device_code", Some(device_code)),
                    ],
                    poll_vars,
                    &[],
                    "device token request",
                    true,
                )
                .await
                {
                    Ok(response) => response,
                    // The person may still be typing the code: a connection
                    // that drops does not end the wait.
                    Err(_) => return PollOutcome::Pending,
                };
                let error = response.body.get("error").and_then(Value::as_str);
                if response.ok() && error.is_none() {
                    return PollOutcome::Complete(response.body);
                }
                match error {
                    Some("authorization_pending") => PollOutcome::Pending,
                    Some("slow_down") => PollOutcome::SlowDown { retry_after: None },
                    Some("expired_token") => PollOutcome::Failed(AuthError::Timeout(format!(
                        "the {provider} device code expired; start the sign-in again"
                    ))),
                    Some("access_denied") => PollOutcome::Failed(AuthError::Denied(format!(
                        "{provider} device authorization was denied"
                    ))),
                    _ if response.status == 429 => PollOutcome::SlowDown { retry_after: None },
                    _ if matches!(response.status, 408 | 425 | 500..=599) => PollOutcome::Pending,
                    other => {
                        let description = response
                            .body
                            .get("error_description")
                            .and_then(Value::as_str)
                            .or(other)
                            .unwrap_or("")
                            .to_owned();
                        PollOutcome::Failed(http_error(
                            &format!("{provider} device token request"),
                            Some(response.status),
                            description,
                        ))
                    }
                }
            }
        },
    )
    .await?;
    let credentials = map_credentials(ctx.provider, &rule.credential, &body, None)?;
    let credentials = apply_userinfo(ctx, rule.userinfo.as_ref(), credentials, &vars).await;
    after_exchange(
        ctx,
        rule.after_exchange.as_deref(),
        credentials,
        Exchange {
            phase: Phase::Login,
            raw: &body,
            stored: None,
        },
    )
    .await
}

/// The client a refresh presents, taken from the provider's login rule.
struct LoginClient {
    client_id: Option<String>,
    client_secret: Option<String>,
    redirect_uri: Option<String>,
    base: Option<String>,
    auth: Option<String>,
}

async fn login_client(ctx: &Ctx<'_>, rule: &AuthRule) -> Result<LoginClient, AuthError> {
    Ok(match &rule.login {
        Some(Login::OAuthCode(login)) => LoginClient {
            client_id: optional_value(ctx, login.client_id.as_ref()).await?,
            client_secret: optional_value(ctx, login.client_secret.as_ref()).await?,
            redirect_uri: Some(match &login.callback.redirect_uri {
                Some(value) => resolve_value(ctx, value).await?,
                None => format!(
                    "http://{}:{}{}",
                    login.callback.hostname, login.callback.port, login.callback.path
                ),
            }),
            base: optional_value(ctx, login.base_url.as_ref())
                .await?
                .map(|base| base.trim_end_matches('/').to_owned()),
            auth: optional_value(ctx, login.auth_url.as_ref())
                .await?
                .map(|auth| auth.trim_end_matches('/').to_owned()),
        },
        Some(Login::DeviceCode(login)) => LoginClient {
            client_id: Some(resolve_value(ctx, &login.client_id).await?),
            client_secret: None,
            redirect_uri: None,
            base: optional_value(ctx, login.base_url.as_ref()).await?,
            auth: None,
        },
        _ => LoginClient {
            client_id: None,
            client_secret: None,
            redirect_uri: None,
            base: None,
            auth: None,
        },
    })
}

/// Exchanges the refresh token for new credentials (omp
/// `createRequestRefresh`). [`AuthError::Expired`] means the grant is dead;
/// a throttled or blocked request may go through later.
pub(crate) async fn refresh(
    ctx: &Ctx<'_>,
    rule: &AuthRule,
    credentials: &OAuthCredentials,
    reason: RefreshReason,
) -> Result<OAuthCredentials, AuthError> {
    let (token, map, after, userinfo) = match &rule.refresh {
        Some(Refresh::Request(request)) => {
            let RefreshRequest {
                require,
                token,
                credential,
                after_refresh,
                userinfo,
                ..
            } = request.as_ref();
            for field in require {
                let present = match field.as_str() {
                    "accountId" => credentials.account_id.is_some(),
                    "email" => credentials.email.is_some(),
                    "orgId" => credentials.org_id.is_some(),
                    _ => false,
                };
                if !present {
                    return Err(AuthError::Expired {
                        provider: ctx.provider.to_owned(),
                        detail: format!("the stored login has no {field}"),
                    });
                }
            }
            (
                token,
                credential,
                after_refresh.as_deref(),
                userinfo.as_ref(),
            )
        }
        Some(Refresh::Hook { hook }) => {
            return Err(AuthError::Unsupported {
                provider: ctx.provider.to_owned(),
                reason: format!("refreshing needs omp's `{hook}` hook, which moru has not ported"),
            });
        }
        Some(Refresh::None) | None => {
            return Err(AuthError::Expired {
                provider: ctx.provider.to_owned(),
                detail: "this provider's logins cannot be refreshed".into(),
            });
        }
    };
    if credentials.refresh.is_empty() {
        return Err(AuthError::Expired {
            provider: ctx.provider.to_owned(),
            detail: "there is no refresh token".into(),
        });
    }
    let client = login_client(ctx, rule).await?;
    let vars: Vars = BTreeMap::from([
        ("refresh_token", Some(credentials.refresh.clone())),
        ("client_id", client.client_id.clone()),
        ("client_secret", client.client_secret.clone()),
        ("redirect_uri", client.redirect_uri),
        ("base", client.base),
        ("auth", client.auth),
        (
            "refresh_reason",
            Some(
                match reason {
                    RefreshReason::Expiry => "proactive_expiry",
                    RefreshReason::Unauthorized => "unauthorized_recovery",
                }
                .into(),
            ),
        ),
    ]);
    let response = post_token_request(
        ctx,
        token,
        &[
            ("grant_type", Some("refresh_token".into())),
            ("client_id", client.client_id),
            ("client_secret", client.client_secret),
            ("refresh_token", Some(credentials.refresh.clone())),
        ],
        &vars,
        &[],
        "token refresh",
        true,
    )
    .await?;
    if !response.ok() {
        let answer = format!("{} {}", response.status, body_text(&response.body));
        if response.status < 500 && crate::retry::is_oauth_expiry(&answer) {
            return Err(AuthError::Expired {
                provider: ctx.provider.to_owned(),
                detail: format!(
                    "the refresh was refused: {}",
                    answer.chars().take(200).collect::<String>()
                ),
            });
        }
        return Err(http_error(
            &format!("{} token refresh", ctx.provider),
            Some(response.status),
            body_text(&response.body),
        ));
    }
    let refreshed = map_credentials(ctx.provider, map, &response.body, Some(credentials))?;
    let refreshed = apply_userinfo(ctx, userinfo, refreshed, &vars).await;
    let mut refreshed = after_exchange(
        ctx,
        after,
        refreshed,
        Exchange {
            phase: Phase::Refresh,
            raw: &response.body,
            stored: Some(credentials),
        },
    )
    .await?;
    // Identity the response left out stays what the login recorded.
    refreshed.account_id = refreshed
        .account_id
        .or_else(|| credentials.account_id.clone());
    refreshed.email = refreshed.email.or_else(|| credentials.email.clone());
    refreshed.org_id = refreshed.org_id.or_else(|| credentials.org_id.clone());
    refreshed.org_name = refreshed.org_name.or_else(|| credentials.org_name.clone());
    Ok(refreshed)
}

/// `scheme://host[:port]` of a URL.
pub(crate) fn origin(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn templates_fill_known_names_and_keep_other_braces() {
        let vars: Vars = BTreeMap::from([("base", Some("https://a".into())), ("empty", None)]);
        assert_eq!(template("{base}/token", &vars), "https://a/token");
        assert_eq!(template("{empty}{missing}x", &vars), "x");
        assert_eq!(template("{\"json\": 1}", &vars), "{\"json\": 1}");
    }

    #[test]
    fn credentials_map_from_paths_and_claims() {
        let map: CredentialMap = serde_json::from_value(json!({
            "access": {"path": "access_token"},
            "refresh": {"path": "refresh_token"},
            "expires": {"mode": "seconds", "path": "expires_in", "skewMs": 300_000},
            "accountId": {"path": "account.uuid"},
            "email": {"path": "account.email_address"},
            "orgName": {"path": "organization.name"}
        }))
        .expect("a map");
        let body = json!({
            "access_token": "a",
            "refresh_token": "r",
            "expires_in": 3600,
            "account": {"uuid": "acct", "email_address": "a@b.c"},
            "organization": {"uuid": "org", "name": "Org"}
        });
        let before = now_ms();
        let credentials = map_credentials("example", &map, &body, None).expect("map");
        assert_eq!(credentials.access, "a");
        assert_eq!(credentials.account_id.as_deref(), Some("acct"));
        assert_eq!(credentials.email.as_deref(), Some("a@b.c"));
        assert_eq!(credentials.org_name.as_deref(), Some("Org"));
        // One hour minus the rule's five-minute skew.
        assert!(credentials.expires_ms >= before + 3_300_000);
        assert!(credentials.expires_ms <= now_ms() + 3_300_000);

        // A refresh without a new refresh token keeps the old one.
        let refreshed = map_credentials(
            "example",
            &map,
            &json!({"access_token": "b", "expires_in": 60}),
            Some(&credentials),
        )
        .expect("map");
        assert_eq!(refreshed.refresh, "r");
    }

    #[test]
    fn hooks_moru_lacks_are_named() {
        let rules = super::super::rules::auth_rules();
        assert!(missing_hooks(&rules["openai-codex"]).is_empty());
        assert!(missing_hooks(&rules["xai-oauth"]).is_empty());
        assert_eq!(missing_hooks(&rules["kimi-code"]), vec!["kimi-fingerprint"]);
        assert_eq!(
            missing_hooks(&rules["github-copilot"]),
            vec!["github-copilot"]
        );
    }
}
