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
}

/// The keychain's own entries, each short enough for every OS.
trait Entries {
    fn read(&self, name: &str) -> Result<Option<String>, String>;
    fn write(&self, name: &str, value: &str) -> Result<(), String>;
    /// Removing a name that is not there is not an error.
    fn remove(&self, name: &str) -> Result<(), String>;
}

impl Entries for KeyringBackend {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        match Self::entry(name)?.get_secret() {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| format!("the keychain entry `{name}` is not text")),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn write(&self, name: &str, value: &str) -> Result<(), String> {
        Self::entry(name)?
            .set_secret(value.as_bytes())
            .map_err(keychain_error)
    }

    fn remove(&self, name: &str) -> Result<(), String> {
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

/// The numbered entries behind a long secret. Two sets of names take turns,
/// so a new value never writes over the parts of the one in use.
struct Parts {
    count: usize,
    second: bool,
}

const SECOND: &str = ":b";

impl Parts {
    /// The parts `head` points at; `None` for a value of its own.
    fn of(head: &str) -> Option<Result<Parts, std::num::ParseIntError>> {
        let count = head.strip_prefix(CHUNK_MARKER)?;
        let (count, second) = match count.strip_suffix(SECOND) {
            Some(count) => (count, true),
            None => (count, false),
        };
        Some(count.parse().map(|count| Parts { count, second }))
    }

    fn head(&self) -> String {
        let set = if self.second { SECOND } else { "" };
        format!("{CHUNK_MARKER}{}{set}", self.count)
    }

    fn names<'a>(&'a self, name: &'a str) -> impl Iterator<Item = String> + 'a {
        let set = if self.second { "b" } else { "" };
        (1..=self.count).map(move |index| format!("{name}#{set}{index}"))
    }
}

fn read_secret(keychain: &impl Entries, name: &str) -> Result<Option<String>, String> {
    let Some(head) = keychain.read(name)? else {
        return Ok(None);
    };
    let Some(parts) = Parts::of(&head) else {
        return Ok(Some(head));
    };
    let parts = parts.map_err(|_| format!("the keychain entry `{name}` is damaged"))?;
    let mut value = String::new();
    for part in parts.names(name) {
        match keychain.read(&part)? {
            Some(part) => value.push_str(&part),
            None => return Err(format!("the keychain entry `{name}` is incomplete")),
        }
    }
    Ok(Some(value))
}

/// The new value is whole before anything of the old one goes: a keychain that
/// fails half way still has the old one.
fn write_secret(keychain: &impl Entries, name: &str, value: &str) -> Result<(), String> {
    let old = keychain
        .read(name)?
        .and_then(|head| Parts::of(&head))
        .and_then(Result::ok);
    if value.len() <= CHUNK_BYTES && !value.starts_with(CHUNK_MARKER) {
        keychain.write(name, value)?;
    } else {
        let pieces = split_utf8(value, CHUNK_BYTES);
        let parts = Parts {
            count: pieces.len(),
            second: old.as_ref().is_some_and(|old| !old.second),
        };
        for (part, piece) in parts.names(name).zip(pieces) {
            keychain.write(&part, piece)?;
        }
        keychain.write(name, &parts.head())?;
    }
    for part in old.iter().flat_map(|old| old.names(name)) {
        // Nothing points at it any more.
        let _ = keychain.remove(&part);
    }
    Ok(())
}

fn delete_secret(keychain: &impl Entries, name: &str) -> Result<(), String> {
    if let Some(Ok(parts)) = keychain.read(name)?.and_then(|head| Parts::of(&head)) {
        for part in parts.names(name) {
            keychain.remove(&part)?;
        }
    }
    keychain.remove(name)
}

impl SecretBackend for KeyringBackend {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        read_secret(self, name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        write_secret(self, name, value)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        delete_secret(self, name)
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

    /// A keychain that takes `writes` more entries.
    struct Failing {
        entries: Mutex<HashMap<String, String>>,
        writes: Mutex<usize>,
    }

    impl Entries for Failing {
        fn read(&self, name: &str) -> Result<Option<String>, String> {
            Ok(self.entries.lock().unwrap().get(name).cloned())
        }

        fn write(&self, name: &str, value: &str) -> Result<(), String> {
            assert!(value.len() <= CHUNK_BYTES);
            let mut writes = self.writes.lock().unwrap();
            *writes = writes.checked_sub(1).ok_or("locked")?;
            self.entries
                .lock()
                .unwrap()
                .insert(name.into(), value.into());
            Ok(())
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.entries.lock().unwrap().remove(name);
            Ok(())
        }
    }

    #[test]
    fn a_secret_that_cannot_be_replaced_stays_readable() {
        let long = |letter: &str| letter.repeat(5_000);
        for (old, new) in [
            (long("a"), long("b")),
            ("a".to_owned(), long("b")),
            (long("a"), "b".to_owned()),
        ] {
            for writes in 0..8 {
                let keychain = Failing {
                    entries: Mutex::default(),
                    writes: Mutex::new(usize::MAX),
                };
                // Twice, so either set of names may be the one in use.
                for before in [&new, &old] {
                    write_secret(&keychain, "login", before).unwrap();
                }
                *keychain.writes.lock().unwrap() = writes;
                let set = write_secret(&keychain, "login", &new);
                let kept = read_secret(&keychain, "login").unwrap().unwrap();
                assert_eq!(kept, *if set.is_ok() { &new } else { &old }, "{writes}");
                *keychain.writes.lock().unwrap() = usize::MAX;
                write_secret(&keychain, "login", &new).unwrap();
                assert_eq!(read_secret(&keychain, "login").unwrap().unwrap(), new);
                delete_secret(&keychain, "login").unwrap();
                assert_eq!(read_secret(&keychain, "login").unwrap(), None);
            }
        }
    }

    #[test]
    fn a_secret_saved_by_an_earlier_version_is_read() {
        let keychain = Failing {
            entries: Mutex::new(HashMap::from([
                ("login".to_owned(), "moru-chunks:2".to_owned()),
                ("login#1".to_owned(), "abc".to_owned()),
                ("login#2".to_owned(), "def".to_owned()),
            ])),
            writes: Mutex::new(usize::MAX),
        };
        assert_eq!(read_secret(&keychain, "login").unwrap().unwrap(), "abcdef");
        delete_secret(&keychain, "login").unwrap();
        assert!(keychain.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn splits_on_char_boundaries() {
        let value = "가".repeat(1_000);
        let parts = split_utf8(&value, 2_000);
        assert!(parts.iter().all(|part| part.len() <= 2_000));
        assert_eq!(parts.concat(), value);
        assert!(split_utf8("", 10).is_empty());
    }
}
