//! [`AuthStore`]: API keys, subscription logins and the coding CLIs' logins
//! behind one interface, with refreshes that two processes never run at once.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::antigravity::{self, AgyStatus};
use super::codex;
use super::engine::{self, Ctx, RefreshReason};
use super::rules::{ANTHROPIC, AuthRule, Login, auth_rule};
use super::secret::{KeyringBackend, SecretBackend};
use super::state::{LeaseGrant, LoginMeta, StateFile};
use super::{
    AuthError, CLAUDE_TOKEN, CredentialFuture, CredentialSource, EnvLookup, LoginOptions,
    OAuthCredentials, ResolvedCredential, is_claude_token, now_ms,
};
use crate::catalog::catalog;
use crate::registry::ClientBuilder;

/// How long a refresh may hold the lease. A refresh request times out well
/// before this, so a live holder never loses it; a crashed one blocks the
/// others for this long at most.
const LEASE_TTL_MS: u64 = 60_000;
const LEASE_POLL: Duration = Duration::from_millis(100);
/// The waits before renewed tokens are offered to the keychain again.
const SAVE_RETRIES: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(800)];
/// After those, how often: a locked keychain may ask the person each time.
const UNSAVED_RETRY_MS: u64 = 60_000;
/// Overrides where moru keeps its data.
pub const DATA_DIR_ENV: &str = "MORU_DATA_DIR";
const GOOGLE_OAUTH_REFUSAL: &str = "Google has suspended accounts that signed in through third-party apps, so moru does not run Google's OAuth; use a Gemini API key (`google`) or the official Antigravity CLI (`antigravity-cli`)";

/// Where an API key came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySource {
    Env(String),
    Stored,
}

/// What `moru auth login <provider>` can do for a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginSupport {
    /// A subscription login moru runs itself.
    Subscription {
        flow: &'static str,
    },
    /// The provider takes an API key.
    ApiKey,
    /// Sign in with the provider's own CLI; moru uses that login.
    ViaCli {
        command: &'static str,
    },
    Unavailable {
        reason: String,
    },
}

/// One way a provider could be authenticated right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceStatus {
    Env {
        var: String,
    },
    StoredKey,
    Login {
        email: Option<String>,
        account_id: Option<String>,
        expires_ms: u64,
        /// The provider will not renew it: sign in again.
        refused: bool,
    },
    /// The login of the provider's own CLI, used in place.
    CliLogin {
        cli: &'static str,
        path: PathBuf,
        email: Option<String>,
        expires_ms: u64,
    },
    Agy(AgyStatus),
    Keyless,
}

impl SourceStatus {
    fn usable(&self) -> bool {
        match self {
            SourceStatus::Agy(status) => status.installed() && status.signed_in(),
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderStatus {
    pub provider: String,
    pub label: Option<String>,
    pub support: LoginSupport,
    /// In the order a client would try them.
    pub sources: Vec<SourceStatus>,
}

impl ProviderStatus {
    /// The source a client would use.
    pub fn active(&self) -> Option<&SourceStatus> {
        self.sources.iter().find(|source| source.usable())
    }
}

/// The result of a login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginSummary {
    pub provider: String,
    pub email: Option<String>,
    pub account_id: Option<String>,
    pub expires_ms: u64,
}

/// The tokens of a moru-owned login, as stored in the keychain.
#[derive(Clone, Serialize, Deserialize)]
struct StoredTokens {
    access: String,
    #[serde(default)]
    refresh: String,
}

/// Where a login lives.
enum LoginKind {
    Moru(LoginMeta),
    CodexCli(PathBuf),
}

/// Renewed tokens that could not be saved. The provider dropped the ones they
/// replace, so until they are, this is the only copy of the login.
struct Unsaved {
    /// The saved login they renew.
    renews: LoginMeta,
    credentials: OAuthCredentials,
    why: AuthError,
    retry_ms: u64,
}

/// API keys and logins. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct AuthStore {
    inner: Arc<Inner>,
}

struct Inner {
    secrets: Arc<dyn SecretBackend>,
    state: StateFile,
    data_dir: PathBuf,
    home: Option<PathBuf>,
    env: EnvLookup,
    http: reqwest::Client,
    rules: BTreeMap<String, AuthRule>,
    /// Names this store as a lease holder.
    owner: String,
    cli_logins: bool,
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Each login's tokens with the state they were read for: the keychain,
    /// which may ask the person, is read again only once the login changed.
    tokens: Mutex<HashMap<String, (LoginMeta, StoredTokens)>>,
    unsaved: Mutex<HashMap<String, Unsaved>>,
}

/// Configures an [`AuthStore`]; [`AuthStore::open`] is the product's.
pub struct AuthStoreBuilder {
    secrets: Option<Arc<dyn SecretBackend>>,
    data_dir: Option<PathBuf>,
    home: Option<Option<PathBuf>>,
    env: Option<EnvLookup>,
    http: Option<reqwest::Client>,
    rules: BTreeMap<String, AuthRule>,
    cli_logins: bool,
}

impl AuthStoreBuilder {
    pub fn secrets(mut self, backend: impl SecretBackend + 'static) -> Self {
        self.secrets = Some(Arc::new(backend));
        self
    }

    /// Where the state file goes.
    pub fn data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(dir.into());
        self
    }

    /// The home directory the CLIs' logins are looked up under (`None`: no
    /// home, so no CLI logins unless their environment variables point at
    /// one).
    pub fn home(mut self, home: Option<PathBuf>) -> Self {
        self.home = Some(home);
        self
    }

    pub fn env(mut self, lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        self.env = Some(Arc::new(lookup));
        self
    }

    pub fn http(mut self, client: reqwest::Client) -> Self {
        self.http = Some(client);
        self
    }

    /// Use this rule instead of the vendored one for `rule.id` (a mirror, a
    /// test server).
    pub fn rule(mut self, rule: AuthRule) -> Self {
        self.rules.insert(rule.id.clone(), rule);
        self
    }

    /// Whether the Codex CLI's own login is used (on by default).
    pub fn cli_logins(mut self, enabled: bool) -> Self {
        self.cli_logins = enabled;
        self
    }

    pub fn build(self) -> Result<AuthStore, AuthError> {
        let env = self
            .env
            .unwrap_or_else(|| Arc::new(|name: &str| std::env::var(name).ok()));
        let home = self.home.unwrap_or_else(std::env::home_dir);
        let data_dir = match self.data_dir {
            Some(dir) => dir,
            None => default_data_dir(&env, home.as_deref())
                .ok_or_else(|| AuthError::Io(format!("no data directory: set {DATA_DIR_ENV}")))?,
        };
        let store = AuthStore {
            inner: Arc::new(Inner {
                secrets: self.secrets.unwrap_or_else(|| Arc::new(KeyringBackend)),
                state: StateFile::in_dir(&data_dir),
                data_dir,
                home,
                env,
                http: self.http.unwrap_or_default(),
                rules: self.rules,
                owner: uuid::Uuid::new_v4().to_string(),
                cli_logins: self.cli_logins,
                gates: Mutex::new(HashMap::new()),
                tokens: Mutex::new(HashMap::new()),
                unsaved: Mutex::new(HashMap::new()),
            }),
        };
        store.forget_claude_login();
        Ok(store)
    }
}

/// `$MORU_DATA_DIR`, else the platform's per-user data directory.
pub fn default_data_dir(env: &EnvLookup, home: Option<&Path>) -> Option<PathBuf> {
    let configured = |name: &str| {
        env(name)
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = configured(DATA_DIR_ENV) {
        return Some(dir);
    }
    if cfg!(windows) {
        return configured("APPDATA").map(|dir| dir.join("moru"));
    }
    if cfg!(target_os = "macos") {
        return home.map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("moru")
        });
    }
    configured("XDG_DATA_HOME")
        .or_else(|| home.map(|home| home.join(".local").join("share")))
        .map(|dir| dir.join("moru"))
}

fn api_key_name(provider: &str) -> String {
    format!("api-key/{provider}")
}

fn login_name(provider: &str) -> String {
    format!("login/{provider}")
}

fn keychain(error: String) -> AuthError {
    AuthError::Keychain(error)
}

impl AuthStore {
    pub fn builder() -> AuthStoreBuilder {
        AuthStoreBuilder {
            secrets: None,
            data_dir: None,
            home: None,
            env: None,
            http: None,
            rules: BTreeMap::new(),
            cli_logins: true,
        }
    }

    /// The product's store: the OS keychain, the per-user data directory,
    /// the process environment and the real home directory.
    pub fn open() -> Result<AuthStore, AuthError> {
        AuthStore::builder().build()
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    pub fn state_path(&self) -> &Path {
        self.inner.state.path()
    }

    /// The auth rule in effect for `provider`.
    pub fn rule(&self, provider: &str) -> Option<AuthRule> {
        self.inner
            .rules
            .get(provider)
            .cloned()
            .or_else(|| auth_rule(provider).cloned())
    }

    /// A [`ClientBuilder`] that uses this store's credentials.
    pub fn client(&self, provider: &str, model: &str) -> ClientBuilder {
        let env = self.inner.env.clone();
        crate::registry::client(provider, model)
            .env(move |name| env(name))
            .auth(self)
    }

    fn ctx<'a>(&'a self, provider: &'a str) -> Ctx<'a> {
        Ctx {
            http: &self.inner.http,
            env: &self.inner.env,
            provider,
        }
    }

    /// The provider's API-key environment variables, in lookup order.
    pub fn env_vars(&self, provider: &str) -> Vec<String> {
        let mut vars = catalog()
            .rule(provider)
            .map(|rule| rule.env_vars.clone())
            .unwrap_or_default();
        if let Some(rule) = self.rule(provider) {
            for var in rule.oauth_token_env {
                if !vars.contains(&var) {
                    vars.push(var);
                }
            }
        }
        vars
    }

    fn env_key(&self, provider: &str) -> Option<(String, String)> {
        self.env_vars(provider).into_iter().find_map(|var| {
            (self.inner.env)(&var)
                .filter(|value| !value.trim().is_empty())
                .map(|value| (var, value))
        })
    }

    // --- API keys

    pub fn set_api_key(&self, provider: &str, key: &str) -> Result<(), AuthError> {
        let key = key.trim();
        if key.is_empty() {
            return Err(AuthError::Invalid("the API key is empty".into()));
        }
        if is_claude_token(key) {
            return Err(AuthError::Invalid(CLAUDE_TOKEN.into()));
        }
        self.inner
            .secrets
            .set(&api_key_name(provider), key)
            .map_err(keychain)?;
        self.inner.state.update(|state| {
            state
                .providers
                .entry(provider.to_owned())
                .or_default()
                .api_key = true;
        })?;
        Ok(())
    }

    /// Removes the stored key; `false` when there was none.
    pub fn remove_api_key(&self, provider: &str) -> Result<bool, AuthError> {
        self.inner
            .secrets
            .delete(&api_key_name(provider))
            .map_err(keychain)?;
        Ok(self.inner.state.update(|state| {
            state
                .providers
                .get_mut(provider)
                .is_some_and(|entry| std::mem::take(&mut entry.api_key))
        })?)
    }

    /// Providers with a stored API key.
    pub fn api_key_providers(&self) -> Result<Vec<String>, AuthError> {
        Ok(self
            .inner
            .state
            .read()?
            .providers
            .into_iter()
            .filter(|(_, entry)| entry.api_key)
            .map(|(provider, _)| provider)
            .collect())
    }

    /// The stored key (not the environment's).
    pub fn stored_api_key(&self, provider: &str) -> Result<Option<String>, AuthError> {
        let indexed = self
            .inner
            .state
            .read()?
            .providers
            .get(provider)
            .is_some_and(|entry| entry.api_key);
        if !indexed {
            return Ok(None);
        }
        self.inner
            .secrets
            .get(&api_key_name(provider))
            .map_err(keychain)
    }

    /// The key a client would use: the environment's first, then the stored
    /// one.
    pub fn api_key(&self, provider: &str) -> Result<Option<(String, KeySource)>, AuthError> {
        if let Some((var, value)) = self.env_key(provider) {
            return Ok(Some((value, KeySource::Env(var))));
        }
        Ok(self
            .stored_api_key(provider)?
            .map(|key| (key, KeySource::Stored)))
    }

    // --- logins

    pub fn login_support(&self, provider: &str) -> LoginSupport {
        if provider == "google-antigravity" {
            return LoginSupport::Unavailable {
                reason: GOOGLE_OAUTH_REFUSAL.into(),
            };
        }
        if provider == antigravity::PROVIDER {
            return LoginSupport::ViaCli { command: "agy" };
        }
        if provider == crate::claude_code::PROVIDER {
            return LoginSupport::ViaCli { command: "claude" };
        }
        if provider == "openai-codex-device" {
            return LoginSupport::Unavailable {
                reason: "sign in to `openai-codex`; it switches to a device code by itself when the browser callback cannot work".into(),
            };
        }
        let rule = self.rule(provider);
        match rule.as_ref().and_then(|rule| rule.login.as_ref()) {
            Some(Login::OAuthCode(_) | Login::DeviceCode(_)) => {
                let rule = rule.as_ref().expect("checked");
                let missing = engine::missing_hooks(rule);
                if !missing.is_empty() {
                    return LoginSupport::Unavailable {
                        reason: format!(
                            "its login needs omp's {} hook, which moru has not ported",
                            missing.join(", ")
                        ),
                    };
                }
                if !speaks(provider) {
                    return LoginSupport::Unavailable {
                        reason: "moru does not speak this provider's protocol yet".into(),
                    };
                }
                let flow = match (&rule.login, provider) {
                    (_, codex::PROVIDER) => "browser, or a device code when port 1455 is busy",
                    (Some(Login::DeviceCode(_)), _) => "device code",
                    _ => "browser",
                };
                LoginSupport::Subscription { flow }
            }
            Some(Login::Custom { hook }) => LoginSupport::Unavailable {
                reason: format!("its login is omp's `{hook}` code, which moru has not ported"),
            },
            Some(Login::ApiKey(_)) | None => {
                if catalog().rule(provider).is_some() || rule.is_some() {
                    LoginSupport::ApiKey
                } else {
                    LoginSupport::Unavailable {
                        reason: "unknown provider".into(),
                    }
                }
            }
        }
    }

    /// Runs the provider's subscription login and stores the result.
    pub async fn login(
        &self,
        provider: &str,
        options: LoginOptions,
    ) -> Result<LoginSummary, AuthError> {
        let credentials = self.authorize(provider, options).await?;
        self.store_login(provider, &credentials)?;
        Ok(LoginSummary {
            provider: provider.to_owned(),
            email: credentials.email,
            account_id: credentials.account_id,
            expires_ms: credentials.expires_ms,
        })
    }

    /// Runs the provider's subscription login without storing it, for a
    /// caller that may still turn the result down ([`AuthStore::store_login`]
    /// keeps it).
    pub async fn authorize(
        &self,
        provider: &str,
        mut options: LoginOptions,
    ) -> Result<OAuthCredentials, AuthError> {
        let unsupported = |reason: String| AuthError::Unsupported {
            provider: provider.to_owned(),
            reason,
        };
        match self.login_support(provider) {
            LoginSupport::Subscription { .. } => {}
            LoginSupport::ApiKey if provider == ANTHROPIC => {
                return Err(unsupported(
                    "it takes an API key; a Claude plan signs in through Claude Code (`claude-code`)"
                        .into(),
                ));
            }
            LoginSupport::ApiKey => {
                return Err(unsupported("it takes an API key, not a login".into()));
            }
            LoginSupport::ViaCli { command } => {
                return Err(unsupported(format!(
                    "sign in with the official `{command}` CLI; moru uses that login"
                )));
            }
            LoginSupport::Unavailable { reason } => return Err(unsupported(reason)),
        }
        let rule = self
            .rule(provider)
            .ok_or_else(|| unsupported("no login rule".into()))?;
        let ctx = self.ctx(provider);
        if provider == codex::PROVIDER {
            return codex::login(&ctx, &rule, &mut options).await;
        }
        match &rule.login {
            Some(Login::OAuthCode(login)) => {
                engine::login_oauth_code(&ctx, login, &mut options).await
            }
            Some(Login::DeviceCode(login)) => {
                engine::login_device_code(&ctx, login, &mut options).await
            }
            _ => Err(unsupported("no login rule".into())),
        }
    }

    /// Stores a login [`AuthStore::authorize`] ran, or one made elsewhere.
    pub fn store_login(
        &self,
        provider: &str,
        credentials: &OAuthCredentials,
    ) -> Result<(), AuthError> {
        self.save_moru_login(provider, credentials, None)?;
        Ok(())
    }

    /// Signs out of moru's own login for `provider`: ends it at the provider,
    /// then forgets it here, whatever the provider said. `false` when the
    /// provider did not confirm, so its tokens may still work elsewhere.
    pub async fn sign_out(&self, provider: &str) -> Result<bool, AuthError> {
        // A renewal under way would leave behind tokens nobody ends.
        let gate = self.gate(provider);
        let _held = gate.lock().await;
        let ended = match self.load_login(provider) {
            Ok(Some((LoginKind::Moru(meta), credentials)))
                if provider == codex::PROVIDER && !meta.refused =>
            {
                match self.rule(provider) {
                    Some(rule) => codex::revoke(&self.ctx(provider), &rule, &credentials)
                        .await
                        .is_ok(),
                    None => false,
                }
            }
            Ok(_) => true,
            // Tokens that cannot be read cannot be ended either.
            Err(_) => false,
        };
        self.logout(provider)?;
        Ok(ended)
    }

    /// Earlier versions signed in to Claude themselves, with Claude Code's
    /// client. Those tokens are of no more use, so they do not stay.
    fn forget_claude_login(&self) {
        let stored = self.inner.state.read().is_ok_and(|state| {
            state
                .providers
                .get(ANTHROPIC)
                .is_some_and(|entry| entry.login.is_some())
        });
        if stored {
            // A locked keychain keeps them for now; nothing reads them.
            let _ = self.logout(ANTHROPIC);
        }
    }

    /// Forgets moru's own login for `provider`; `false` when there was none.
    /// The CLIs' logins are theirs to sign out of.
    pub fn logout(&self, provider: &str) -> Result<bool, AuthError> {
        let removed = self
            .inner
            .state
            .update(|state| -> Result<bool, AuthError> {
                self.inner
                    .secrets
                    .delete(&login_name(provider))
                    .map_err(keychain)?;
                Ok(state
                    .providers
                    .get_mut(provider)
                    .and_then(|entry| entry.login.take())
                    .is_some())
            })??;
        self.tokens().remove(provider);
        self.unsaved_renewals().remove(provider);
        Ok(removed)
    }

    fn unsaved_renewals(&self) -> MutexGuard<'_, HashMap<String, Unsaved>> {
        self.inner
            .unsaved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Why the login in use is only in memory: its tokens were renewed, and
    /// neither the keychain nor the disk took them. It works until moru
    /// closes; `None` when it is saved.
    pub fn unsaved(&self, provider: &str) -> Option<AuthError> {
        self.unsaved_renewals()
            .get(provider)
            .map(|unsaved| unsaved.why.clone())
    }

    /// The renewal of `meta` that is still only in memory, offered to the
    /// keychain again when it is time to.
    fn unsaved_renewal(&self, provider: &str, meta: &LoginMeta) -> Option<OAuthCredentials> {
        let (credentials, due) = {
            let mut unsaved = self.unsaved_renewals();
            let renewal = unsaved.get_mut(provider)?;
            if (renewal.renews.authorized_ms, &renewal.renews.tokens)
                != (meta.authorized_ms, &meta.tokens)
            {
                // Somebody signed in again meanwhile.
                unsaved.remove(provider);
                return None;
            }
            let now = now_ms();
            let due = renewal.retry_ms <= now;
            if due {
                renewal.retry_ms = now + UNSAVED_RETRY_MS;
            }
            (renewal.credentials.clone(), due)
        };
        if due
            && matches!(
                self.save_moru_login(provider, &credentials, Some(meta)),
                Ok(true)
            )
        {
            self.unsaved_renewals().remove(provider);
        }
        Some(credentials)
    }

    fn tokens(&self) -> MutexGuard<'_, HashMap<String, (LoginMeta, StoredTokens)>> {
        self.inner
            .tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores a new login, or `renewed`'s with its new tokens; `false` when
    /// that one was signed out or replaced while its answer was on the way.
    /// Tokens and state change under one lock, so neither ever describes
    /// another login's.
    fn save_moru_login(
        &self,
        provider: &str,
        credentials: &OAuthCredentials,
        renewed: Option<&LoginMeta>,
    ) -> Result<bool, AuthError> {
        let tokens = StoredTokens {
            access: credentials.access.clone(),
            refresh: credentials.refresh.clone(),
        };
        let secret = serde_json::to_string(&tokens)
            .map_err(|error| AuthError::Invalid(error.to_string()))?;
        let now = now_ms();
        let saved =
            self.inner
                .state
                .update(|state| -> Result<Option<LoginMeta>, AuthError> {
                    let entry = state.providers.entry(provider.to_owned()).or_default();
                    let authorized_ms = match (&entry.login, renewed) {
                        (_, None) => now,
                        (Some(current), Some(renewed))
                            if current.authorized_ms == renewed.authorized_ms =>
                        {
                            renewed.authorized_ms
                        }
                        (_, Some(_)) => return Ok(None),
                    };
                    self.inner
                        .secrets
                        .set(&login_name(provider), &secret)
                        .map_err(keychain)?;
                    let meta = LoginMeta {
                        expires_ms: credentials.expires_ms,
                        account_id: credentials.account_id.clone(),
                        email: credentials.email.clone(),
                        org_id: credentials.org_id.clone(),
                        org_name: credentials.org_name.clone(),
                        authorized_ms,
                        refreshed_ms: if renewed.is_some() { now } else { 0 },
                        tokens: uuid::Uuid::new_v4().to_string(),
                        refused: false,
                    };
                    entry.login = Some(meta.clone());
                    Ok(Some(meta))
                })??;
        let Some(meta) = saved else {
            return Ok(false);
        };
        self.tokens().insert(provider.to_owned(), (meta, tokens));
        if renewed.is_none() {
            self.unsaved_renewals().remove(provider);
        }
        Ok(true)
    }

    /// Saves the renewal of `meta`; `false` when that login is gone. Tokens
    /// nothing would take stay in memory: the old ones no longer work.
    async fn save_renewal(
        &self,
        provider: &str,
        credentials: &OAuthCredentials,
        meta: &LoginMeta,
    ) -> Result<bool, AuthError> {
        let mut saved = self.save_moru_login(provider, credentials, Some(meta));
        for wait in SAVE_RETRIES {
            if saved.is_ok() {
                break;
            }
            tokio::time::sleep(wait).await;
            saved = self.save_moru_login(provider, credentials, Some(meta));
        }
        match saved {
            Ok(saved) => {
                self.unsaved_renewals().remove(provider);
                Ok(saved)
            }
            Err(why @ (AuthError::Keychain(_) | AuthError::Io(_))) => {
                self.unsaved_renewals().insert(
                    provider.to_owned(),
                    Unsaved {
                        renews: meta.clone(),
                        credentials: credentials.clone(),
                        why,
                        retry_ms: now_ms() + UNSAVED_RETRY_MS,
                    },
                );
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }

    /// The tokens of the login `meta` describes.
    fn login_tokens(
        &self,
        provider: &str,
        meta: &LoginMeta,
    ) -> Result<Option<StoredTokens>, AuthError> {
        if let Some((known, tokens)) = self.tokens().get(provider)
            && known == meta
        {
            return Ok(Some(tokens.clone()));
        }
        let Some(secret) = self
            .inner
            .secrets
            .get(&login_name(provider))
            .map_err(keychain)?
        else {
            return Ok(None);
        };
        let tokens: StoredTokens = serde_json::from_str(&secret).map_err(|_| {
            AuthError::Keychain(format!("the stored `{provider}` login is damaged"))
        })?;
        self.tokens()
            .insert(provider.to_owned(), (meta.clone(), tokens.clone()));
        Ok(Some(tokens))
    }

    /// moru's own login for `provider`, while its tokens are in the keychain.
    pub fn login_meta(&self, provider: &str) -> Result<Option<LoginMeta>, AuthError> {
        Ok(match self.load_login(provider)? {
            Some((LoginKind::Moru(meta), _)) => Some(meta),
            _ => None,
        })
    }

    fn codex_path(&self) -> Option<PathBuf> {
        codex::cli_auth_path(&self.inner.env, self.inner.home.as_deref())
    }

    fn load_login(
        &self,
        provider: &str,
    ) -> Result<Option<(LoginKind, OAuthCredentials)>, AuthError> {
        let meta = self
            .inner
            .state
            .read()?
            .providers
            .remove(provider)
            .and_then(|entry| entry.login);
        if provider == ANTHROPIC {
            return Ok(None);
        }
        if let Some(meta) = meta {
            if let Some(credentials) = self.unsaved_renewal(provider, &meta) {
                // Another window may have been refused with the old tokens.
                let meta = LoginMeta {
                    refused: false,
                    ..meta
                };
                return Ok(Some((LoginKind::Moru(meta), credentials)));
            }
            let Some(tokens) = self.login_tokens(provider, &meta)? else {
                return Ok(None);
            };
            let credentials = OAuthCredentials {
                access: tokens.access,
                refresh: tokens.refresh,
                expires_ms: meta.expires_ms,
                account_id: meta.account_id.clone(),
                email: meta.email.clone(),
                org_id: meta.org_id.clone(),
                org_name: meta.org_name.clone(),
                id_token: None,
            };
            return Ok(Some((LoginKind::Moru(meta), credentials)));
        }
        if !self.inner.cli_logins {
            return Ok(None);
        }
        match provider {
            codex::PROVIDER => {
                let Some(path) = self.codex_path() else {
                    return Ok(None);
                };
                Ok(codex::read_cli_login(&path)?
                    .map(|credentials| (LoginKind::CodexCli(path), credentials)))
            }
            _ => Ok(None),
        }
    }

    /// Whether `provider` has a login a client can use (moru's or a CLI's).
    pub fn has_login(&self, provider: &str) -> bool {
        matches!(self.load_login(provider), Ok(Some(_)))
    }

    fn gate(&self, provider: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(provider.to_owned())
            .or_default()
            .clone()
    }

    /// The login's credentials, refreshed first when they are about to
    /// expire.
    pub async fn fresh_login(&self, provider: &str) -> Result<OAuthCredentials, AuthError> {
        self.renewed(provider, RefreshReason::Expiry, &|login| {
            login.needs_refresh(now_ms())
        })
        .await
    }

    /// The login's credentials after the provider refused `token` before it
    /// ran out: refreshed, unless another call has done so already.
    pub async fn replaced(
        &self,
        provider: &str,
        token: &str,
    ) -> Result<ResolvedCredential, AuthError> {
        let credentials = self
            .renewed(provider, RefreshReason::Unauthorized, &|login| {
                login.access == token
            })
            .await?;
        Ok(credentials.into())
    }

    /// The login's credentials, refreshed first while `stale` says so. One
    /// refresh at a time per provider: within this process by a lock, across
    /// processes by the lease in the state file. Whoever waits picks up the
    /// token the refresher stored.
    async fn renewed(
        &self,
        provider: &str,
        reason: RefreshReason,
        stale: &(dyn Fn(&OAuthCredentials) -> bool + Send + Sync),
    ) -> Result<OAuthCredentials, AuthError> {
        let gate = self.gate(provider);
        let _held = gate.lock().await;
        let not_logged_in = || AuthError::NotLoggedIn {
            provider: provider.to_owned(),
        };
        loop {
            let (kind, credentials) = self.load_login(provider)?.ok_or_else(not_logged_in)?;
            if let LoginKind::Moru(meta) = &kind
                && meta.refused
            {
                return Err(AuthError::Expired {
                    provider: provider.to_owned(),
                    detail: "the provider refused to renew it".into(),
                });
            }
            if !stale(&credentials) {
                return Ok(credentials);
            }
            let now = now_ms();
            match self
                .inner
                .state
                .try_lease(provider, &self.inner.owner, now, LEASE_TTL_MS)?
            {
                LeaseGrant::Acquired => {
                    let outcome = self.refresh_holding_lease(provider, reason, stale).await;
                    let released = self.inner.state.release_lease(provider, &self.inner.owner);
                    let credentials = outcome?;
                    released?;
                    return Ok(credentials);
                }
                LeaseGrant::Held { until_ms, .. } => {
                    let wait = Duration::from_millis(until_ms.saturating_sub(now).max(1));
                    tokio::time::sleep(wait.min(LEASE_POLL)).await;
                }
            }
        }
    }

    async fn refresh_holding_lease(
        &self,
        provider: &str,
        reason: RefreshReason,
        stale: &(dyn Fn(&OAuthCredentials) -> bool + Send + Sync),
    ) -> Result<OAuthCredentials, AuthError> {
        // Somebody may have refreshed between our read and the lease.
        let (kind, credentials) =
            self.load_login(provider)?
                .ok_or_else(|| AuthError::NotLoggedIn {
                    provider: provider.to_owned(),
                })?;
        if !stale(&credentials) {
            return Ok(credentials);
        }
        let rule = self.rule(provider).ok_or_else(|| AuthError::Unsupported {
            provider: provider.to_owned(),
            reason: "no refresh rule".into(),
        })?;
        let refreshed = engine::refresh(&self.ctx(provider), &rule, &credentials, reason)
            .await
            .inspect_err(|error| {
                if let (AuthError::Expired { .. }, LoginKind::Moru(meta)) = (error, &kind) {
                    self.mark_refused(provider, meta);
                }
            })?;
        match kind {
            LoginKind::Moru(meta) => {
                if !self.save_renewal(provider, &refreshed, &meta).await? {
                    // Signed out meanwhile, or in again as somebody else.
                    return self
                        .load_login(provider)?
                        .map(|(_, credentials)| credentials)
                        .ok_or_else(|| AuthError::NotLoggedIn {
                            provider: provider.to_owned(),
                        });
                }
            }
            LoginKind::CodexCli(path) => codex::write_cli_login(&path, &refreshed)?,
        }
        Ok(refreshed)
    }

    /// The grant behind `meta` is dead. Kept with the login, so nothing asks
    /// the provider again until the person signs in.
    fn mark_refused(&self, provider: &str, meta: &LoginMeta) {
        self.unsaved_renewals().remove(provider);
        // Without the mark the next call only asks once more.
        let _ = self.inner.state.update(|state| {
            if let Some(login) = state
                .providers
                .get_mut(provider)
                .and_then(|entry| entry.login.as_mut())
                && login == meta
            {
                login.refused = true;
            }
        });
    }

    /// A fresh access token and the identity a request carries with it.
    pub async fn access_token(&self, provider: &str) -> Result<ResolvedCredential, AuthError> {
        Ok(self.fresh_login(provider).await?.into())
    }

    /// A per-request credential for `provider`'s login, if it has one.
    pub fn credential_source(&self, provider: &str) -> Option<Arc<dyn CredentialSource>> {
        self.has_login(provider).then(|| {
            Arc::new(LoginSource {
                store: self.clone(),
                provider: provider.to_owned(),
            }) as Arc<dyn CredentialSource>
        })
    }

    // --- status

    pub fn status(&self, provider: &str) -> ProviderStatus {
        let mut sources = Vec::new();
        for var in self.env_vars(provider) {
            if (self.inner.env)(&var).is_some_and(|value| !value.trim().is_empty()) {
                sources.push(SourceStatus::Env { var });
            }
        }
        let entry = self
            .inner
            .state
            .read()
            .ok()
            .and_then(|mut state| state.providers.remove(provider))
            .unwrap_or_default();
        if entry.api_key {
            sources.push(SourceStatus::StoredKey);
        }
        if let Some(login) = entry.login.filter(|_| provider != ANTHROPIC) {
            sources.push(SourceStatus::Login {
                email: login.email,
                account_id: login.account_id,
                expires_ms: login.expires_ms,
                refused: login.refused,
            });
        } else if self.inner.cli_logins
            && provider == codex::PROVIDER
            && let Some(path) = self.codex_path()
            && let Ok(Some(credentials)) = codex::read_cli_login(&path)
        {
            sources.push(SourceStatus::CliLogin {
                cli: "Codex CLI",
                path,
                email: credentials.email,
                expires_ms: credentials.expires_ms,
            });
        }
        if provider == antigravity::PROVIDER {
            sources.push(SourceStatus::Agy(antigravity::status(
                &self.inner.env,
                self.inner.home.as_deref(),
            )));
        }
        if catalog().rule(provider).is_some_and(|rule| rule.keyless) {
            sources.push(SourceStatus::Keyless);
        }
        ProviderStatus {
            provider: provider.to_owned(),
            label: self
                .rule(provider)
                .and_then(|rule| rule.name)
                .or_else(|| catalog().rule(provider).and_then(|rule| rule.label.clone())),
            support: self.login_support(provider),
            sources,
        }
    }

    /// The subscription providers, plus every provider with a stored key, a
    /// login or a key in the environment.
    pub fn statuses(&self) -> Vec<ProviderStatus> {
        let mut providers: BTreeSet<String> =
            [ANTHROPIC, codex::PROVIDER, "google", antigravity::PROVIDER]
                .into_iter()
                .map(str::to_owned)
                .collect();
        if let Ok(state) = self.inner.state.read() {
            providers.extend(state.providers.into_keys());
        }
        for (id, rule) in catalog().rules() {
            if rule
                .env_vars
                .iter()
                .any(|var| (self.inner.env)(var).is_some_and(|value| !value.trim().is_empty()))
            {
                providers.insert(id.clone());
            }
        }
        providers
            .iter()
            .map(|provider| self.status(provider))
            .collect()
    }
}

/// The catalog has a chat model for `provider` on a protocol moru speaks.
fn speaks(provider: &str) -> bool {
    catalog().models(provider).is_some_and(|models| {
        models
            .iter()
            .any(|model| model.is_chat() && model.protocol.is_supported())
    })
}

impl From<OAuthCredentials> for ResolvedCredential {
    fn from(credentials: OAuthCredentials) -> Self {
        ResolvedCredential {
            token: credentials.access,
            account_id: credentials.account_id,
        }
    }
}

struct LoginSource {
    store: AuthStore,
    provider: String,
}

impl CredentialSource for LoginSource {
    fn credential(&self) -> CredentialFuture<'_> {
        Box::pin(self.store.access_token(&self.provider))
    }
}
