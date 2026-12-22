//! The non-secret half of the credential store: one small JSON file under the
//! app data directory with what each login looks like (expiry, account,
//! e-mail) and who is refreshing it right now.
//!
//! Every change is a read-modify-write under an exclusive lock on a sibling
//! `.lock` file, so two moru processes never interleave their writes. The
//! lock is held for the length of one change only; a token refresh, which
//! takes a network round trip, is coordinated by a [`Lease`] recorded in the
//! file instead.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const STATE_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderState>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderState {
    /// An API key for this provider is in the keychain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub api_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<Lease>,
}

impl ProviderState {
    fn is_empty(&self) -> bool {
        !self.api_key && self.login.is_none() && self.lease.is_none()
    }
}

/// What a subscription login looks like, minus its tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginMeta {
    /// Epoch milliseconds after which the access token should be refreshed.
    pub expires_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
    /// When the interactive login happened (refreshes keep it).
    #[serde(default)]
    pub authorized_ms: u64,
    #[serde(default)]
    pub refreshed_ms: u64,
    /// Names the tokens this describes, so a copy of older ones is told apart.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tokens: String,
    /// The provider turned the refresh token down: only a new sign-in helps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
}

/// "This owner is refreshing the token until `until_ms`." A lease that has
/// run out belongs to nobody, so a process that died mid-refresh blocks the
/// others for one lease length at most.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub owner: String,
    pub until_ms: u64,
}

/// The outcome of asking for a refresh lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseGrant {
    Acquired,
    /// Somebody else holds it until then.
    Held {
        owner: String,
        until_ms: u64,
    },
}

/// The state file and its lock.
#[derive(Clone, Debug)]
pub struct StateFile {
    path: PathBuf,
    lock_path: PathBuf,
}

impl StateFile {
    /// `auth.json` (and `auth.json.lock`) inside `dir`.
    pub fn in_dir(dir: &Path) -> StateFile {
        StateFile {
            path: dir.join("auth.json"),
            lock_path: dir.join("auth.json.lock"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The current state; a missing file is an empty state.
    pub fn read(&self) -> io::Result<State> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: {error}", self.path.display()),
                )
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(error),
        }
    }

    /// Applies `change` under the exclusive lock and writes the result.
    pub fn update<R>(&self, change: impl FnOnce(&mut State) -> R) -> io::Result<R> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock_path)?;
        lock.lock()?;
        let outcome = (|| {
            let mut state = self.read()?;
            let before = state.clone();
            let result = change(&mut state);
            state.providers.retain(|_, provider| !provider.is_empty());
            if state != before {
                state.version = STATE_VERSION;
                self.write(&state)?;
            }
            Ok(result)
        })();
        let _ = lock.unlock();
        outcome
    }

    fn write(&self, state: &State) -> io::Result<()> {
        let temporary = self.path.with_extension("json.tmp");
        let mut file = private_file(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(state).map_err(io::Error::other)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &self.path)
    }

    /// Takes the refresh lease for `provider` unless a live one belongs to
    /// somebody else. Re-entering with the same owner extends it.
    pub fn try_lease(
        &self,
        provider: &str,
        owner: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> io::Result<LeaseGrant> {
        self.update(|state| {
            let entry = state.providers.entry(provider.to_owned()).or_default();
            if let Some(lease) = &entry.lease
                && lease.owner != owner
                && lease.until_ms > now_ms
            {
                return LeaseGrant::Held {
                    owner: lease.owner.clone(),
                    until_ms: lease.until_ms,
                };
            }
            entry.lease = Some(Lease {
                owner: owner.to_owned(),
                until_ms: now_ms + ttl_ms,
            });
            LeaseGrant::Acquired
        })
    }

    /// Gives the lease back if `owner` still holds it.
    pub fn release_lease(&self, provider: &str, owner: &str) -> io::Result<()> {
        self.update(|state| {
            if let Some(entry) = state.providers.get_mut(provider)
                && entry
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.owner == owner)
            {
                entry.lease = None;
            }
        })
    }
}

/// Creates (or truncates) a file only the current user can read.
pub(crate) fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_is_exclusive_until_it_runs_out() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = StateFile::in_dir(dir.path());
        assert_eq!(
            file.try_lease("anthropic", "a", 1_000, 500).expect("lease"),
            LeaseGrant::Acquired
        );
        assert_eq!(
            file.try_lease("anthropic", "b", 1_200, 500).expect("lease"),
            LeaseGrant::Held {
                owner: "a".into(),
                until_ms: 1_500
            }
        );
        // a's lease ran out: b may take it.
        assert_eq!(
            file.try_lease("anthropic", "b", 1_600, 500).expect("lease"),
            LeaseGrant::Acquired
        );
        // a no longer holds it, so its release changes nothing.
        file.release_lease("anthropic", "a").expect("release");
        assert!(
            file.read().expect("read").providers["anthropic"]
                .lease
                .is_some()
        );
        file.release_lease("anthropic", "b").expect("release");
        // Nothing else was recorded, so the provider row disappears.
        assert!(file.read().expect("read").providers.is_empty());
    }
}
