//! Where secret values live: the OS keychain in the product, a map in tests.
//!
//! Only tokens and keys go here. Expiry times, identities and refresh leases
//! are not secret and live in the state file next to the app data
//! ([`super::state`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The keychain service every moru secret is filed under.
pub const KEYCHAIN_SERVICE: &str = "moru";

/// Windows Credential Manager caps one credential at 2,560 bytes, and a
/// ChatGPT access token plus its refresh token is longer than that, so longer
/// secrets are split across numbered entries.
const CHUNK_BYTES: usize = 2_000;
const CHUNK_MARKER: &str = "moru-chunks:";

/// A store for secret strings keyed by name.
pub trait SecretBackend: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Removing a name that is not there is not an error.
    fn delete(&self, name: &str) -> Result<(), String>;
}

/// The OS keychain: macOS Keychain, Windows Credential Manager, the Secret
/// Service on Linux.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyringBackend;

impl KeyringBackend {
    fn entry(name: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYCHAIN_SERVICE, name).map_err(keychain_error)
    }

    fn read(name: &str) -> Result<Option<String>, String> {
        match Self::entry(name)?.get_secret() {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| format!("the keychain entry `{name}` is not text")),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn remove(name: &str) -> Result<(), String> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

fn keychain_error(error: keyring::Error) -> String {
    match error {
        keyring::Error::NoDefaultStore => {
            "no OS keychain is available on this machine (on Linux moru needs a Secret Service such as GNOME Keyring or KWallet); set the provider's environment variable instead".into()
        }
        other => format!("keychain: {other}"),
    }
}

impl SecretBackend for KeyringBackend {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let Some(head) = Self::read(name)? else {
            return Ok(None);
        };
        let Some(count) = head.strip_prefix(CHUNK_MARKER) else {
            return Ok(Some(head));
        };
        let count: usize = count
            .parse()
            .map_err(|_| format!("the keychain entry `{name}` is damaged"))?;
        let mut value = String::new();
        for index in 1..=count {
            match Self::read(&format!("{name}#{index}"))? {
                Some(part) => value.push_str(&part),
                None => return Err(format!("the keychain entry `{name}` is incomplete")),
            }
        }
        Ok(Some(value))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.delete(name)?;
        if value.len() <= CHUNK_BYTES && !value.starts_with(CHUNK_MARKER) {
            return Self::entry(name)?
                .set_secret(value.as_bytes())
                .map_err(keychain_error);
        }
        let parts = split_utf8(value, CHUNK_BYTES);
        for (index, part) in parts.iter().enumerate() {
            Self::entry(&format!("{name}#{}", index + 1))?
                .set_secret(part.as_bytes())
                .map_err(keychain_error)?;
        }
        Self::entry(name)?
            .set_secret(format!("{CHUNK_MARKER}{}", parts.len()).as_bytes())
            .map_err(keychain_error)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        if let Some(head) = Self::read(name)?
            && let Some(count) = head
                .strip_prefix(CHUNK_MARKER)
                .and_then(|count| count.parse::<usize>().ok())
        {
            for index in 1..=count {
                Self::remove(&format!("{name}#{index}"))?;
            }
        }
        Self::remove(name)
    }
}

/// Splits on character boundaries into pieces of at most `limit` bytes.
fn split_utf8(value: &str, limit: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = value;
    while !rest.is_empty() {
        let mut end = rest.len().min(limit);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (part, tail) = rest.split_at(end);
        parts.push(part);
        rest = tail;
    }
    parts
}

/// An in-memory store. Clones share the same map, so two stores built on one
/// `MemoryBackend` behave like two processes sharing a keychain.
#[derive(Clone, Default)]
pub struct MemoryBackend {
    entries: Arc<Mutex<HashMap<String, String>>>,
}

impl MemoryBackend {
    pub fn new() -> MemoryBackend {
        MemoryBackend::default()
    }

    /// Names currently stored, sorted (tests).
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.lock().keys().cloned().collect();
        names.sort();
        names
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl SecretBackend for MemoryBackend {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.lock().get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.lock().insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.lock().remove(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_char_boundaries() {
        let value = "가".repeat(1_000);
        let parts = split_utf8(&value, 2_000);
        assert!(parts.iter().all(|part| part.len() <= 2_000));
        assert_eq!(parts.concat(), value);
        assert!(split_utf8("", 10).is_empty());
    }
}
