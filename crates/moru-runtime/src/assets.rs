//! Resolve the exact vanilla language pair before deriving glossary rules.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use moru_core::glossary::store::is_locale;
use moru_core::glossary::{LangPair, TermRule, vanilla};
use tempfile::NamedTempFile;

use super::mojang::{LANG_LIMIT, LanguageSource, Manifest, Mojang};

const MAX_VERSION_LENGTH: usize = 64;
const MAX_LOCALE_LENGTH: usize = 32;

type Language = IndexMap<String, String>;

#[derive(Debug)]
pub struct ResolvedVanilla {
    pub version: String,
    pub rules: Arc<Vec<TermRule>>,
    pub notice: Option<String>,
}

#[derive(Debug)]
pub enum LookupError {
    InvalidInput(String),
    Unavailable(String),
    Stopped,
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) | Self::Unavailable(message) => f.write_str(message),
            Self::Stopped => f.write_str("glossary preparation stopped"),
        }
    }
}

pub fn resolve(
    data_dir: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
) -> Result<ResolvedVanilla, LookupError> {
    resolve_controlled(data_dir, pair, version, offline, &|| false)
}

pub(super) fn resolve_controlled(
    data_dir: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
    stop: &dyn Fn() -> bool,
) -> Result<ResolvedVanilla, LookupError> {
    resolve_with(data_dir, pair, version, offline, Mojang::official(stop))
}

fn resolve_with(
    data_dir: &Path,
    pair: &LangPair,
    version: Option<&str>,
    offline: bool,
    remote: Mojang<'_>,
) -> Result<ResolvedVanilla, LookupError> {
    let stop = remote.stop;
    if stop() {
        return Err(LookupError::Stopped);
    }
    for locale in [&pair.source, &pair.target] {
        if !is_locale(locale) || locale.len() > MAX_LOCALE_LENGTH || reserved_name(locale) {
            return Err(LookupError::InvalidInput(format!(
                "not a Minecraft locale code: {locale:?}"
            )));
        }
    }
    if let Some(version) = version {
        safe_version(version).map_err(LookupError::InvalidInput)?;
    }
    if pair.source == pair.target {
        return Err(LookupError::Unavailable(format!(
            "no vanilla glossary for {pair}: source and target are the same"
        )));
    }

    let mut loader = Loader {
        pair,
        cache: Cache(data_dir.join("vanilla")),
        remote,
    };
    let result = match version {
        Some(version) if offline => loader
            .exact(version, None, true)
            .map_err(|reason| format!("offline mode (--offline); {reason}")),
        Some(version) => loader.exact(version, None, false),
        None => loader.latest(offline),
    };
    if stop() {
        return Err(LookupError::Stopped);
    }
    result.or_else(|reason| {
        let message = format!("could not load vanilla terms for {pair}: {reason}");
        let Some(rules) = vanilla::rules_controlled(pair, stop) else {
            if stop() {
                return Err(LookupError::Stopped);
            }
            return Err(LookupError::Unavailable(message));
        };
        let version = vanilla::VANILLA_VERSION;
        Ok(ResolvedVanilla {
            version: version.to_owned(),
            rules,
            notice: Some(format!(
                "{message}; using bundled Minecraft {version} vanilla terms"
            )),
        })
    })
}

struct Loader<'a> {
    pair: &'a LangPair,
    cache: Cache,
    remote: Mojang<'a>,
}

impl Loader<'_> {
    fn latest(&mut self, offline: bool) -> Result<ResolvedVanilla, String> {
        let reason = if offline {
            "offline mode (--offline)".to_owned()
        } else {
            let problem = match self.remote.manifest() {
                Ok(manifest) => match manifest.latest_release().and_then(safe_version) {
                    Ok(version) => {
                        self.cache.remember_latest(version, self.remote.stop);
                        return self.exact(version, Some(&manifest), false);
                    }
                    Err(problem) => problem,
                },
                Err(problem) => problem,
            };
            format!("could not check the latest stable Minecraft release: {problem}")
        };
        if (self.remote.stop)() {
            return Err("glossary preparation stopped".into());
        }
        let version = self
            .cache
            .latest()
            .map_err(|problem| format!("{reason}; {problem}"))?;
        let mut resolved = self
            .exact(&version, None, true)
            .map_err(|problem| format!("{reason}; {problem}"))?;
        resolved.notice = Some(format!(
            "{reason}; using last known stable Minecraft release {version}"
        ));
        Ok(resolved)
    }

    fn exact(
        &mut self,
        version: &str,
        manifest: Option<&Manifest>,
        offline: bool,
    ) -> Result<ResolvedVanilla, String> {
        let rules = self
            .rules_for(version, manifest, offline)
            .map_err(|reason| format!("Minecraft {version}: {reason}"))?;
        Ok(ResolvedVanilla {
            version: version.to_owned(),
            rules,
            notice: None,
        })
    }

    fn rules_for(
        &mut self,
        version: &str,
        manifest: Option<&Manifest>,
        offline: bool,
    ) -> Result<Arc<Vec<TermRule>>, String> {
        if version == vanilla::VANILLA_VERSION
            && let Some(rules) = vanilla::rules_controlled(self.pair, self.remote.stop)
        {
            return Ok(rules);
        }
        let locales = [&self.pair.source, &self.pair.target];
        let [source, target] = locales.map(|locale| self.cache.language(version, locale));
        let (source, target) = match (source, target) {
            (Ok(source), Ok(target)) => {
                return self.derive(&source, &target);
            }
            languages => languages,
        };
        if offline {
            let missing = [source.err(), target.err()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            return Err(format!(
                "required languages are not available locally: {}",
                missing.join("; ")
            ));
        }

        let fetched;
        let manifest = match manifest {
            Some(manifest) => manifest,
            None => {
                fetched = self.remote.manifest()?;
                if let Ok(latest) = fetched.latest_release().and_then(safe_version) {
                    self.cache.remember_latest(latest, self.remote.stop);
                }
                &fetched
            }
        };
        let assets = self.remote.release_assets(manifest, version)?;
        // Check both locales before fetching anything, especially the client JAR.
        let source_asset = source
            .is_err()
            .then(|| assets.language(locales[0]))
            .transpose()?;
        let target_asset = target
            .is_err()
            .then(|| assets.language(locales[1]))
            .transpose()?;
        let source = match source_asset {
            Some(asset) => self.fetch(version, locales[0], asset)?,
            None => source?,
        };
        let target = match target_asset {
            Some(asset) => self.fetch(version, locales[1], asset)?,
            None => target?,
        };
        self.derive(&source, &target)
    }

    fn derive(&self, source: &Language, target: &Language) -> Result<Arc<Vec<TermRule>>, String> {
        vanilla::build_rules_controlled(source, target, self.remote.stop)
            .map(Arc::new)
            .ok_or_else(|| "glossary preparation stopped".into())
    }

    fn fetch(
        &mut self,
        version: &str,
        locale: &str,
        asset: LanguageSource<'_>,
    ) -> Result<Language, String> {
        let bytes = self.remote.download_language(locale, asset)?;
        let language =
            parse_language(&bytes).map_err(|reason| format!("{locale}.json: {reason}"))?;
        remember(
            &self.cache.language_path(version, locale),
            &bytes,
            self.remote.stop,
        );
        Ok(language)
    }
}

struct Cache(PathBuf);

impl Cache {
    fn language_path(&self, version: &str, locale: &str) -> PathBuf {
        self.0.join(version).join(format!("{locale}.json"))
    }

    fn language(&self, version: &str, locale: &str) -> Result<Language, String> {
        if version == vanilla::VANILLA_VERSION
            && let Some(language) = vanilla::lang_file(locale)
        {
            return Ok(language);
        }
        let path = self.language_path(version, locale);
        let bytes = read_bounded(&path, LANG_LIMIT)
            .map_err(|error| format!("cached {locale}.json: {error}"))?;
        parse_language(&bytes).map_err(|error| format!("cached {locale}.json: {error}"))
    }

    fn latest(&self) -> Result<String, String> {
        let path = self.0.join("latest-release");
        let bytes = read_bounded(&path, MAX_VERSION_LENGTH).map_err(|error| {
            format!("cannot read the last known stable Minecraft release: {error}")
        })?;
        let version =
            String::from_utf8(bytes).map_err(|error| format!("invalid cached release: {error}"))?;
        safe_version(&version)?;
        Ok(version)
    }

    fn remember_latest(&self, version: &str, stop: &dyn Fn() -> bool) {
        if self.latest().as_deref() != Ok(version) {
            remember(&self.0.join("latest-release"), version.as_bytes(), stop);
        }
    }
}

fn parse_language(bytes: &[u8]) -> Result<Language, String> {
    let language: Language =
        serde_json::from_slice(bytes).map_err(|error| format!("invalid language JSON: {error}"))?;
    if language.is_empty() {
        return Err("empty language JSON".to_owned());
    }
    Ok(language)
}

fn read_bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds the size limit",
        ));
    }
    Ok(bytes)
}

fn remember(path: &Path, bytes: &[u8], stop: &dyn Fn() -> bool) {
    if stop() {
        return;
    }
    let write = || -> io::Result<()> {
        let dir = path.parent().expect("cache files have a parent directory");
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(bytes)?;
        if stop() {
            return Ok(());
        }
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    if let Err(error) = write() {
        eprintln!(
            "warning: could not cache vanilla data at {}: {error}",
            path.display()
        );
    }
}

fn safe_version(version: &str) -> Result<&str, String> {
    let bytes = version.as_bytes();
    if bytes.len() <= MAX_VERSION_LENGTH
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b' '))
        && !reserved_name(version)
    {
        Ok(version)
    } else {
        Err(format!("not a Minecraft version ID: {version:?}"))
    }
}

fn reserved_name(value: &str) -> bool {
    // Even names such as `nul.json` are not ordinary files on Windows.
    let first = value
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    ["con", "prn", "aux", "nul"]
        .iter()
        .any(|name| first.eq_ignore_ascii_case(name))
        || first.len() == 4
            && first.as_bytes()[3].is_ascii_digit()
            && first.get(..3).is_some_and(|prefix| {
                prefix.eq_ignore_ascii_case("com") || prefix.eq_ignore_ascii_case("lpt")
            })
}

#[cfg(test)]
mod tests;
