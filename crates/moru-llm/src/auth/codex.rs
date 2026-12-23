//! ChatGPT (Codex) sign-in, ported from omp `registry/oauth/openai-codex.ts`,
//! and reuse of the Codex CLI's own login.
//!
//! OpenAI registered exactly `http://localhost:1455/auth/callback` for this
//! client, so the browser login cannot move to another port. When 1455 is
//! taken (often by a running Codex CLI login) the login switches to OpenAI's
//! device-code flow, which needs no callback at all.
//!
//! The Codex CLI keeps its login in `$CODEX_HOME/auth.json` (default
//! `~/.codex/auth.json`). moru uses it in place and writes rotated tokens
//! back in the CLI's own layout, so one grant keeps serving both: a refresh
//! token is single-use, and refreshing a private copy would sign the CLI out.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::device::{PollOutcome, poll_device_code};
use super::engine::{self, Ctx, Exchange, Phase, Vars, jwt_claims};
use super::rules::{AuthRule, Login, OAuthCodeLogin};
use super::state::private_file;
use super::{AuthError, AuthPrompt, EnvLookup, LoginOptions, OAuthCredentials, now_ms};

pub const PROVIDER: &str = "openai-codex";
const JWT_AUTH_CLAIM: &str = "https://api.openai.com/auth";
const JWT_PROFILE_CLAIM: &str = "https://api.openai.com/profile";
/// Device-flow paths on the token endpoint's origin (`auth.openai.com`).
const DEVICE_USERCODE_PATH: &str = "/api/accounts/deviceauth/usercode";
const DEVICE_TOKEN_PATH: &str = "/api/accounts/deviceauth/token";
const DEVICE_REDIRECT_PATH: &str = "/deviceauth/callback";
const DEVICE_VERIFICATION_PATH: &str = "/codex/device";
const DEVICE_SAFETY_MARGIN_SECONDS: f64 = 3.0;
const DEVICE_FIRST_POLL_MAX_SECONDS: f64 = 5.0;
/// How long OpenAI keeps a user code.
const DEVICE_CODE_SECONDS: f64 = 15.0 * 60.0;
const REVOKE_PATH: &str = "/oauth/revoke";
/// The person watches a sign-out; it is asked for twice at most.
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Identity in a Codex access token (and its id token).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub account_id: Option<String>,
    pub email: Option<String>,
    pub plan: Option<String>,
}

pub fn profile(access: &str, id_token: Option<&str>) -> Profile {
    let access = jwt_claims(access);
    let id = id_token.and_then(jwt_claims);
    let claim = |claim: &str, field: &str| {
        [access.as_ref(), id.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|claims| claims.get(claim)?.get(field)?.as_str().map(str::to_owned))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    Profile {
        account_id: claim(JWT_AUTH_CLAIM, "chatgpt_account_id"),
        email: claim(JWT_PROFILE_CLAIM, "email").map(|email| email.to_lowercase()),
        plan: claim(JWT_AUTH_CLAIM, "chatgpt_plan_type").map(|plan| plan.to_lowercase()),
    }
}

/// omp `openAICodexProfileHook`: account, e-mail and plan from the tokens.
pub(crate) fn profile_hook(
    provider: &str,
    mut credentials: OAuthCredentials,
    exchange: &Exchange<'_>,
) -> Result<OAuthCredentials, AuthError> {
    let id_token = exchange.raw.get("id_token").and_then(Value::as_str);
    let found = profile(&credentials.access, id_token);
    if exchange.phase == Phase::Login && found.account_id.is_none() && found.email.is_none() {
        return Err(AuthError::Invalid(format!(
            "{provider}: the token carries no account identity"
        )));
    }
    let stored = exchange.stored;
    credentials.account_id = found
        .account_id
        .clone()
        .or_else(|| stored.and_then(|stored| stored.account_id.clone()));
    credentials.email = found
        .email
        .or_else(|| stored.and_then(|stored| stored.email.clone()));
    match exchange.phase {
        Phase::Login => {
            credentials.org_id = credentials.account_id.clone();
            credentials.org_name = found.plan;
        }
        Phase::Refresh => {
            credentials.org_id = stored.and_then(|stored| stored.org_id.clone());
            credentials.org_name = stored.and_then(|stored| stored.org_name.clone());
        }
    }
    credentials.id_token = id_token.map(str::to_owned);
    Ok(credentials)
}

/// The browser login, or the device-code login when port 1455 is taken (or
/// the caller asks for it).
pub(crate) async fn login(
    ctx: &Ctx<'_>,
    rule: &AuthRule,
    options: &mut LoginOptions,
) -> Result<OAuthCredentials, AuthError> {
    let Some(Login::OAuthCode(login)) = &rule.login else {
        return Err(AuthError::Invalid(
            "the Codex rule has no browser login".into(),
        ));
    };
    let mut login: OAuthCodeLogin = (**login).clone();
    // The originator names the client; moru sends its own, as the wire does.
    login.authorize_params.insert(
        "originator".into(),
        crate::wire::openai_codex::ORIGINATOR.into(),
    );
    if !options.prefer_device {
        match engine::login_oauth_code(ctx, &login, options).await {
            Err(AuthError::PortInUse { port }) => {
                (options.on_progress)(&format!(
                    "port {port} is in use, so the sign-in continues with a device code"
                ));
            }
            other => return other,
        }
    }
    device_login(ctx, &login, options).await
}

/// OpenAI's device flow: a user code, polling until the browser approves,
/// then an ordinary code exchange with the verifier OpenAI hands back.
async fn device_login(
    ctx: &Ctx<'_>,
    login: &OAuthCodeLogin,
    options: &mut LoginOptions,
) -> Result<OAuthCredentials, AuthError> {
    let client_id = match &login.client_id {
        Some(value) => engine::resolve_value(ctx, value).await?,
        None => return Err(AuthError::Invalid("the Codex rule has no client id".into())),
    };
    let origin = issuer(ctx, login).await?;
    (options.on_progress)("requesting a device code");
    let response = ctx
        .http
        .post(format!("{origin}{DEVICE_USERCODE_PATH}"))
        .header("content-type", "application/json")
        .body(json!({"client_id": client_id}).to_string())
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| http("Codex device authorization", None, error.to_string()))?;
    let status = response.status().as_u16();
    let body = engine::json_body(response).await.unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err(http(
            "Codex device authorization",
            Some(status),
            body.to_string(),
        ));
    }
    let (Some(device_auth_id), Some(user_code)) = (
        body["device_auth_id"].as_str().map(str::to_owned),
        body["user_code"].as_str().map(str::to_owned),
    ) else {
        return Err(AuthError::Invalid(
            "the Codex device authorization response is missing fields".into(),
        ));
    };
    let interval = match &body["interval"] {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .unwrap_or(5.0)
        + DEVICE_SAFETY_MARGIN_SECONDS;
    (options.on_auth)(&AuthPrompt {
        url: format!("{origin}{DEVICE_VERIFICATION_PATH}"),
        instructions: Some(format!("Enter code: {user_code}")),
        user_code: Some(user_code.clone()),
    });
    (options.on_progress)("waiting for the device sign-in");

    let first = interval.min(DEVICE_FIRST_POLL_MAX_SECONDS);
    tokio::time::sleep(options.pacing.seconds(first)).await;
    let approved = poll_device_code(
        options.pacing,
        Some(interval),
        Some(DEVICE_CODE_SECONDS),
        || poll_device(ctx, &origin, &device_auth_id, &user_code),
    )
    .await?;
    let (Some(code), Some(verifier)) = (
        approved["authorization_code"].as_str(),
        approved["code_verifier"].as_str(),
    ) else {
        return Err(AuthError::Invalid(
            "the Codex device token response is missing the authorization code".into(),
        ));
    };
    (options.on_progress)("exchanging the authorization code");
    let redirect_uri = format!("{origin}{DEVICE_REDIRECT_PATH}");
    let vars: Vars = BTreeMap::from([
        ("code", Some(code.to_owned())),
        ("redirect_uri", Some(redirect_uri.clone())),
        ("code_verifier", Some(verifier.to_owned())),
        ("client_id", Some(client_id.clone())),
    ]);
    let response = engine::post_token_request(
        ctx,
        &login.token,
        &[
            ("grant_type", Some("authorization_code".into())),
            ("client_id", Some(client_id)),
            ("code", Some(code.to_owned())),
            ("redirect_uri", Some(redirect_uri)),
            ("code_verifier", Some(verifier.to_owned())),
        ],
        &vars,
        &[],
        "token exchange",
        false,
    )
    .await?;
    let credentials =
        engine::map_credentials(ctx.provider, &login.credential, &response.body, None)?;
    profile_hook(
        ctx.provider,
        credentials,
        &Exchange {
            phase: Phase::Login,
            raw: &response.body,
            stored: None,
        },
    )
}

/// Asks once whether the code was entered. The person may still be typing it,
/// so nothing short of a real refusal ends the wait: not a dropped
/// connection, a busy server or a proxy's timeout.
async fn poll_device(
    ctx: &Ctx<'_>,
    origin: &str,
    device_auth_id: &str,
    user_code: &str,
) -> PollOutcome<Value> {
    let sent = ctx
        .http
        .post(format!("{origin}{DEVICE_TOKEN_PATH}"))
        .header("content-type", "application/json")
        .body(json!({"device_auth_id": device_auth_id, "user_code": user_code}).to_string())
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await;
    let Ok(response) = sent else {
        return PollOutcome::Pending;
    };
    match response.status().as_u16() {
        200..=299 => match engine::json_body(response).await {
            Ok(body) => PollOutcome::Complete(body),
            Err(_) => PollOutcome::Pending,
        },
        // OpenAI answers 403/404 while the user has not approved yet.
        403 | 404 | 408 | 425 | 500..=599 => PollOutcome::Pending,
        429 => PollOutcome::SlowDown {
            retry_after: crate::retry::retry_after_ms_from_headers(response.headers())
                .map(|ms| ms as f64 / 1_000.0),
        },
        status => {
            let body = engine::json_body(response).await.unwrap_or(Value::Null);
            PollOutcome::Failed(http(
                "Codex device token polling",
                Some(status),
                body.to_string(),
            ))
        }
    }
}

/// The server `login` gets its tokens from.
async fn issuer(ctx: &Ctx<'_>, login: &OAuthCodeLogin) -> Result<String, AuthError> {
    let token_url = engine::template(
        &engine::resolve_value(ctx, &login.token.url).await?,
        &Vars::new(),
    );
    engine::origin(&token_url)
        .ok_or_else(|| AuthError::Invalid(format!("bad Codex token URL {token_url}")))
}

/// Ends the login at OpenAI, as the Codex CLI's own sign-out does: a copy of
/// its refresh token would go on working otherwise.
pub(crate) async fn revoke(
    ctx: &Ctx<'_>,
    rule: &AuthRule,
    credentials: &OAuthCredentials,
) -> Result<(), AuthError> {
    let Some(Login::OAuthCode(login)) = &rule.login else {
        return Err(AuthError::Invalid("the Codex rule has no login".into()));
    };
    let origin = issuer(ctx, login).await?;
    let request = if credentials.refresh.is_empty() {
        json!({"token": credentials.access, "token_type_hint": "access_token"})
    } else {
        let client_id = match &login.client_id {
            Some(value) => engine::resolve_value(ctx, value).await?,
            None => return Err(AuthError::Invalid("the Codex rule has no client id".into())),
        };
        json!({
            "token": credentials.refresh,
            "token_type_hint": "refresh_token",
            "client_id": client_id,
        })
    };
    let mut failure = None;
    for wait in [Duration::ZERO, Duration::from_millis(500)] {
        tokio::time::sleep(wait).await;
        let sent = ctx
            .http
            .post(format!("{origin}{REVOKE_PATH}"))
            .header("content-type", "application/json")
            .body(request.to_string())
            .timeout(REVOKE_TIMEOUT)
            .send()
            .await;
        let status = match sent {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => Some(response.status().as_u16()),
            Err(_) => None,
        };
        failure = Some(http("Codex sign-out", status, String::new()));
        if !matches!(status, None | Some(408 | 429 | 500..=599)) {
            break;
        }
    }
    Err(failure.expect("asked at least once"))
}

fn http(what: &str, status: Option<u16>, body: String) -> AuthError {
    AuthError::Http {
        what: what.to_owned(),
        status,
        body,
    }
}

/// Where the Codex CLI keeps its login: `$CODEX_HOME/auth.json`, else
/// `~/.codex/auth.json`.
pub fn cli_auth_path(env: &EnvLookup, home: Option<&Path>) -> Option<PathBuf> {
    match env("CODEX_HOME").filter(|value| !value.trim().is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join("auth.json")),
        None => home.map(|home| home.join(".codex").join("auth.json")),
    }
}

/// The Codex CLI's ChatGPT login, or `None` when it has none (an API-key
/// login or no file).
pub fn read_cli_login(path: &Path) -> Result<Option<OAuthCredentials>, AuthError> {
    let Some(document) = read_document(path)? else {
        return Ok(None);
    };
    let tokens = &document["tokens"];
    let Some(access) = tokens["access_token"]
        .as_str()
        .filter(|token| !token.is_empty())
    else {
        return Ok(None);
    };
    let found = profile(access, tokens["id_token"].as_str());
    let expires_ms = jwt_claims(access)
        .and_then(|claims| claims.get("exp")?.as_f64())
        .map_or(0, |exp| (exp * 1000.0) as u64);
    Ok(Some(OAuthCredentials {
        access: access.to_owned(),
        refresh: tokens["refresh_token"].as_str().unwrap_or("").to_owned(),
        expires_ms,
        account_id: tokens["account_id"]
            .as_str()
            .map(str::to_owned)
            .or(found.account_id),
        email: found.email,
        org_id: None,
        org_name: found.plan,
        id_token: None,
    }))
}

/// Writes rotated tokens back, keeping every key moru does not manage.
pub fn write_cli_login(path: &Path, credentials: &OAuthCredentials) -> Result<(), AuthError> {
    let mut document = read_document(path)?.unwrap_or_else(|| json!({}));
    let Some(root) = document.as_object_mut() else {
        return Err(AuthError::Invalid(format!(
            "{} is not a JSON object",
            path.display()
        )));
    };
    let tokens = root
        .entry("tokens")
        .or_insert_with(|| Value::Object(Map::new()));
    if !tokens.is_object() {
        *tokens = Value::Object(Map::new());
    }
    let tokens = tokens.as_object_mut().expect("tokens is an object");
    tokens.insert("access_token".into(), json!(credentials.access));
    tokens.insert("refresh_token".into(), json!(credentials.refresh));
    if let Some(account) = &credentials.account_id {
        tokens.insert("account_id".into(), json!(account));
    }
    if let Some(id_token) = &credentials.id_token {
        tokens.insert("id_token".into(), json!(id_token));
    }
    root.insert("last_refresh".into(), json!(rfc3339(now_ms())));
    write_document(path, &document)
}

fn read_document(path: &Path) -> Result<Option<Value>, AuthError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| AuthError::Invalid(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Writes JSON through a temporary file in the same directory, readable by
/// the user only.
pub(crate) fn write_document(path: &Path, document: &Value) -> Result<(), AuthError> {
    let temporary = path.with_extension("json.moru-tmp");
    let mut file = private_file(&temporary)?;
    file.write_all(
        serde_json::to_string_pretty(document)
            .map_err(|error| AuthError::Invalid(error.to_string()))?
            .as_bytes(),
    )?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    Ok(())
}

/// `2026-11-25T03:04:05.678Z`.
pub(crate) fn rfc3339(epoch_ms: u64) -> String {
    let seconds = epoch_ms / 1000;
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        epoch_ms % 1000
    )
}

/// Howard Hinnant's days-to-civil conversion.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(1_795_402_445_678), "2026-11-23T02:54:05.678Z");
        assert_eq!(rfc3339(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
