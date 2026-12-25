//! Mojang's Java Edition release metadata and content-addressed assets.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::time::Duration;

use reqwest::Url;
use serde::Deserialize;
use zip::ZipArchive;

use super::fetch::{Fetcher, Hash, Remote};

const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const RESOURCES_URL: &str = "https://resources.download.minecraft.net/";
const PATIENCE: Duration = Duration::from_secs(30);
const MANIFEST_LIMIT: usize = 2 * 1024 * 1024;
const RELEASE_LIMIT: usize = 2 * 1024 * 1024;
const INDEX_LIMIT: usize = 8 * 1024 * 1024;
const CLIENT_LIMIT: usize = 96 * 1024 * 1024;
pub(super) const LANG_LIMIT: usize = 4 * 1024 * 1024;
const ENGLISH_MEMBER: &str = "assets/minecraft/lang/en_us.json";

#[derive(Deserialize)]
pub(super) struct Manifest {
    latest: Latest,
    versions: Vec<Release>,
}

impl Manifest {
    pub(super) fn latest_release(&self) -> Result<&str, String> {
        let id = &self.latest.release;
        self.versions
            .iter()
            .any(|release| release.id == *id && release.kind == "release")
            .then_some(id.as_str())
            .ok_or_else(|| "Mojang's manifest does not identify a stable release".to_owned())
    }
}

#[derive(Deserialize)]
struct Latest {
    release: String,
}

#[derive(Deserialize)]
struct Release {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    url: String,
    sha1: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionDetails {
    id: String,
    asset_index: Option<Download>,
    downloads: Option<Downloads>,
}

#[derive(Deserialize)]
struct Downloads {
    client: Option<Download>,
}

#[derive(Deserialize)]
struct Download {
    url: String,
    sha1: String,
    size: u64,
}

#[derive(Default, Deserialize)]
struct AssetIndex {
    objects: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
    size: u64,
}

pub(super) struct ReleaseAssets {
    index: AssetIndex,
    client: Option<Download>,
}

pub(super) enum LanguageSource<'a> {
    Index {
        hash: &'a str,
        size: u64,
    },
    Client {
        url: &'a str,
        sha1: &'a str,
        size: u64,
    },
}

impl ReleaseAssets {
    pub(super) fn language(&self, locale: &str) -> Result<LanguageSource<'_>, String> {
        if let Some(asset) = self
            .index
            .objects
            .get(&format!("minecraft/lang/{locale}.json"))
        {
            return Ok(LanguageSource::Index {
                hash: &asset.hash,
                size: asset.size,
            });
        }
        // Only English (US) ships inside the client JAR rather than in the index.
        if locale == "en_us"
            && let Some(client) = &self.client
        {
            return Ok(LanguageSource::Client {
                url: &client.url,
                sha1: &client.sha1,
                size: client.size,
            });
        }
        Err(format!(
            "no vanilla JSON for locale {locale} in Mojang's assets"
        ))
    }
}

pub(super) struct Mojang<'a> {
    manifest: &'a str,
    resources: &'a str,
    fetcher: Option<Fetcher<'a>>,
    pub(super) stop: &'a dyn Fn() -> bool,
    #[cfg(test)]
    fixture_origin: Option<reqwest::Url>,
}

impl<'a> Mojang<'a> {
    pub(super) fn official(stop: &'a dyn Fn() -> bool) -> Self {
        Self {
            manifest: MANIFEST_URL,
            resources: RESOURCES_URL,
            fetcher: None,
            stop,
            #[cfg(test)]
            fixture_origin: None,
        }
    }

    pub(super) fn manifest(&mut self) -> Result<Manifest, String> {
        let label = "Mojang's version manifest";
        decode(
            label,
            &self.get(label, self.manifest, MANIFEST_LIMIT, None, None)?,
        )
    }

    pub(super) fn release_assets(
        &mut self,
        manifest: &Manifest,
        version: &str,
    ) -> Result<ReleaseAssets, String> {
        let release = manifest
            .versions
            .iter()
            .find(|release| release.id == version)
            .ok_or_else(|| format!("version {version:?} is not in Mojang's manifest"))?;
        let label = "Mojang's release metadata";
        let bytes = self.get(
            label,
            &release.url,
            RELEASE_LIMIT,
            Some(&release.sha1),
            None,
        )?;
        let details: VersionDetails = decode(label, &bytes)?;
        if details.id != version {
            return Err(format!(
                "Mojang's release metadata identifies {:?}",
                details.id
            ));
        }
        let index = match details.asset_index {
            Some(index) => {
                let label = "Mojang's asset index";
                let bytes = self.get(
                    label,
                    &index.url,
                    INDEX_LIMIT,
                    Some(&index.sha1),
                    Some(index.size),
                )?;
                decode(label, &bytes)?
            }
            None => AssetIndex::default(),
        };
        Ok(ReleaseAssets {
            index,
            client: details.downloads.and_then(|downloads| downloads.client),
        })
    }

    pub(super) fn download_language(
        &mut self,
        locale: &str,
        source: LanguageSource<'_>,
    ) -> Result<Vec<u8>, String> {
        match source {
            LanguageSource::Index { hash, size } => {
                let label = format!("Mojang's {locale}.json");
                let prefix = hash
                    .get(..2)
                    .ok_or_else(|| format!("{label}: invalid SHA-1 in metadata"))?;
                let url = format!("{}{prefix}/{hash}", self.resources);
                self.get(&label, &url, LANG_LIMIT, Some(hash), Some(size))
            }
            LanguageSource::Client { url, sha1, size } => {
                let jar = self.get(
                    "Mojang's client JAR",
                    url,
                    CLIENT_LIMIT,
                    Some(sha1),
                    Some(size),
                )?;
                client_english(jar)
            }
        }
    }

    fn get(
        &mut self,
        label: &str,
        url: &str,
        cap: usize,
        sha1: Option<&str>,
        expected_size: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let error = |message: &str| format!("{label}: {message}");
        let url = Url::parse(url).map_err(|err| error(&err.to_string()))?;
        if !self.allowed_url(&url) {
            return Err(error("refusing a URL outside Mojang's asset servers"));
        }
        let fetcher = match &mut self.fetcher {
            Some(fetcher) => fetcher,
            none => none.insert(Fetcher::new(PATIENCE, self.stop).map_err(|err| error(&err))?),
        };
        let file = Remote {
            addresses: vec![url.into()],
            limit: cap,
            size: expected_size,
            hash: sha1.map(Hash::Sha1),
        };
        fetcher
            .run(async |client| file.get(client).await)
            .unwrap_or_else(|| Err("glossary preparation stopped".to_owned()))
            .map_err(|err| error(&err))
    }

    fn allowed_url(&self, url: &Url) -> bool {
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        #[cfg(test)]
        if self
            .fixture_origin
            .as_ref()
            .is_some_and(|fixture| fixture.origin() == url.origin())
        {
            return true;
        }
        url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && matches!(
                url.host_str(),
                Some(
                    "piston-meta.mojang.com"
                        | "piston-data.mojang.com"
                        | "launchermeta.mojang.com"
                        | "launcher.mojang.com"
                        | "resources.download.minecraft.net"
                )
            )
    }
}

#[cfg(test)]
impl<'a> Mojang<'a> {
    pub(super) fn fixture(manifest: &'a str, resources: &'a str) -> Self {
        Self {
            manifest,
            resources,
            fetcher: None,
            stop: &|| false,
            fixture_origin: Some(Url::parse(manifest).unwrap()),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(label: &str, bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|err| format!("{label}: invalid JSON: {err}"))
}

fn client_english(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut jar =
        ZipArchive::new(Cursor::new(bytes)).map_err(|err| format!("client JAR: {err}"))?;
    let lang = jar
        .by_name(ENGLISH_MEMBER)
        .map_err(|err| format!("client JAR {ENGLISH_MEMBER}: {err}"))?;
    if lang.size() > LANG_LIMIT as u64 {
        return Err(format!(
            "client JAR {ENGLISH_MEMBER}: language file exceeds the size limit"
        ));
    }
    let mut bytes = Vec::with_capacity(lang.size() as usize);
    lang.take(LANG_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("client JAR {ENGLISH_MEMBER}: {err}"))?;
    if bytes.len() > LANG_LIMIT {
        return Err(format!(
            "client JAR {ENGLISH_MEMBER}: language file exceeds the size limit"
        ));
    }
    Ok(bytes)
}
