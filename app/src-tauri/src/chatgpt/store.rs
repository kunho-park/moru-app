//! The OS keychain holds only a short master key. One atomic, authenticated file
//! contains the registrations and every rotating credential for this installation.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_core::golden::is_link;
use moru_llm::auth::secret::SecretBackend;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

use super::Bundle;
use crate::signin::{Cause, Problem};

const FORMAT: &[u8] = b"moru-chatgpt-v1\0";
const LIMIT: usize = 2 * 1024 * 1024;
pub(super) const STORE_ERROR: Problem = Problem::new(
    Cause::Storage,
    "ChatGPT 연결 정보를 안전하게 저장하거나 읽을 수 없어요.",
);
const KEYCHAIN_ERROR: Problem = Problem::new(
    Cause::Keychain,
    "ChatGPT 연결을 저장하려면 운영체제의 키 저장소를 잠금 해제해 주세요.",
);
const IN_USE: Problem = Problem::new(
    Cause::InUse,
    "다른 모루 창에서 ChatGPT 연결을 사용 중이에요.",
);

pub(super) struct Store {
    directory: PathBuf,
    path: PathBuf,
    secret: Arc<dyn SecretBackend>,
    cipher: Mutex<Option<LessSafeKey>>,
    // Held through rotation, revocation, and persist(), even if the UI call is dropped.
    _lock: File,
}

impl Store {
    pub(super) fn open(
        data: &Path,
        secret: Arc<dyn SecretBackend>,
    ) -> Result<(Self, Option<Bundle>), Problem> {
        let directory = data.join(if cfg!(feature = "preview") {
            "chatgpt-preview"
        } else {
            "chatgpt"
        });
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        match builder.create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(STORE_ERROR),
        }
        let metadata = fs::symlink_metadata(&directory).map_err(|_| STORE_ERROR)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(STORE_ERROR);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(STORE_ERROR);
            }
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("lock"))
            .map_err(|_| STORE_ERROR)?;
        // A program the app is just starting holds a copy of it for a moment.
        let mut tries = 20;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if tries > 0 => tries -= 1,
                Err(TryLockError::WouldBlock) => return Err(IN_USE),
                Err(TryLockError::Error(_)) => return Err(STORE_ERROR),
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let store = Self {
            path: directory.join("accounts.enc"),
            directory,
            secret,
            cipher: Mutex::new(None),
            _lock: lock,
        };
        let bundle = store.read()?;
        Ok((store, bundle))
    }

    /// Runs with the master key; `None` when there is none to read by and
    /// `create` does not make one.
    fn with_key<T>(
        &self,
        create: bool,
        run: impl FnOnce(&LessSafeKey) -> Result<T, Problem>,
    ) -> Result<Option<T>, Problem> {
        let mut cached = crate::lock(&self.cipher);
        if cached.is_none() {
            let entry = crate::keychain_entry("chatgpt-master");
            let mut bytes = [0; 33];
            match self.secret.get(&entry).map_err(|_| KEYCHAIN_ERROR)? {
                Some(encoded) if encoded.len() == 43 => {
                    let written = URL_SAFE_NO_PAD
                        .decode_slice(encoded.as_bytes(), &mut bytes)
                        .map_err(|_| KEYCHAIN_ERROR)?;
                    if written != AES_256_GCM.key_len() {
                        return Err(KEYCHAIN_ERROR);
                    }
                }
                None if !create => return Ok(None),
                None => {
                    let key = &mut bytes[..AES_256_GCM.key_len()];
                    SystemRandom::new().fill(key).map_err(|_| KEYCHAIN_ERROR)?;
                    self.secret
                        .set(&entry, &URL_SAFE_NO_PAD.encode(key))
                        .map_err(|_| KEYCHAIN_ERROR)?;
                }
                Some(_) => return Err(KEYCHAIN_ERROR),
            }
            let key = UnboundKey::new(&AES_256_GCM, &bytes[..AES_256_GCM.key_len()])
                .map_err(|_| KEYCHAIN_ERROR)?;
            *cached = Some(LessSafeKey::new(key));
        }
        run(cached.as_ref().ok_or(KEYCHAIN_ERROR)?).map(Some)
    }

    fn read(&self) -> Result<Option<Bundle>, Problem> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(STORE_ERROR),
        };
        let mut bytes = Vec::new();
        file.take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| STORE_ERROR)?;
        if !bytes.starts_with(FORMAT) || bytes.len() > LIMIT {
            return Err(STORE_ERROR);
        }
        let (nonce, encrypted) = bytes[FORMAT.len()..]
            .split_at_mut_checked(NONCE_LEN)
            .ok_or(STORE_ERROR)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| STORE_ERROR)?;
        // Without its key the file can never be read again (a cleared
        // keychain, app data moved to another computer): signing in anew
        // replaces it.
        self.with_key(false, |key| {
            let plain = key
                .open_in_place(nonce, Aad::from(FORMAT), encrypted)
                .map_err(|_| STORE_ERROR)?;
            serde_json::from_slice(plain).map_err(|_| STORE_ERROR)
        })
    }

    pub(super) fn save(&self, bundle: &Bundle) -> Result<(), Problem> {
        let mut bytes = serde_json::to_vec(bundle).map_err(|_| STORE_ERROR)?;
        if FORMAT.len() + NONCE_LEN + bytes.len() + AES_256_GCM.tag_len() > LIMIT {
            return Err(STORE_ERROR);
        }
        let mut nonce = [0; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| STORE_ERROR)?;
        self.with_key(true, |key| {
            key.seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(FORMAT),
                &mut bytes,
            )
            .map_err(|_| STORE_ERROR)
        })?;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory).map_err(|_| STORE_ERROR)?;
        file.write_all(FORMAT).map_err(|_| STORE_ERROR)?;
        file.write_all(&nonce).map_err(|_| STORE_ERROR)?;
        file.write_all(&bytes).map_err(|_| STORE_ERROR)?;
        file.as_file().sync_all().map_err(|_| STORE_ERROR)?;
        file.persist(&self.path).map_err(|_| STORE_ERROR)?;
        #[cfg(unix)]
        File::open(&self.directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| STORE_ERROR)?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}
