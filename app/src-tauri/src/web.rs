use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;

use moru_llm::auth::secret::{KeyringBackend, SecretBackend};
use moru_translate::{JobDir, JobState};
use moru_web_client::{
    AppReport, CancellationToken, DesktopToken, PackMetadata, ReportKind, WebClient,
};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::jobs::check_source;
use crate::{
    Environment, Settings, VERSION, Workbench, blocking, detail, keychain_entry, lock, read_json,
    safe_id, write_json,
};

const SITE: &str = "https://moru.gg";
const PREVIEW_SITE: &str = "http://127.0.0.1:4194";
const DISCORD_INVITE: &str = "https://discord.gg/UBkvjNgvYX";

#[derive(Clone, Deserialize, Serialize)]
pub struct Account {
    name: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Publication {
    url: String,
    pub(crate) pack_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    name: String,
    version: String,
    #[serde(rename = "projectID", alias = "projectId")]
    project_id: Option<u32>,
    #[serde(rename = "fileID", alias = "fileId")]
    file_id: Option<u32>,
    minecraft: Minecraft,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Minecraft {
    mod_loaders: Vec<ModLoader>,
}

#[derive(Deserialize)]
struct ModLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

impl Workbench {
    pub(crate) fn web_origin(&self) -> Option<&str> {
        match &self.0.environment {
            Environment::Native { .. } if cfg!(feature = "preview") => Some(PREVIEW_SITE),
            Environment::Native { .. } => Some(SITE),
            Environment::Portable { web_origin, .. } => web_origin.as_ref().map(Url::as_str),
        }
    }

    fn web_client(&self, token: Option<DesktopToken>) -> Result<WebClient, String> {
        let origin = self
            .web_origin()
            .ok_or("No local web origin was configured for the QA host.")?;
        WebClient::new(origin, VERSION, token).map_err(detail)
    }

    pub(crate) fn cached_account(&self) -> Result<Option<Account>, String> {
        if self.0.environment.portable() {
            return Ok(lock(&self.0.local_account)
                .as_ref()
                .map(|(account, _)| account.clone()));
        }
        read_json(&self.0.data.join("account.json"))
    }

    async fn web_token(&self) -> Result<Option<DesktopToken>, String> {
        if self.0.environment.portable() {
            return Ok(lock(&self.0.local_account)
                .as_ref()
                .map(|(_, token)| token.clone()));
        }
        let this = self.clone();
        blocking(move || {
            if this.cached_account()?.is_none() {
                return Ok(None);
            }
            let secret = KeyringBackend
                .get(&keychain_entry("web-token"))
                .map_err(|_| "Could not read the OS keychain.")?
                .ok_or("The desktop login is missing from the OS keychain. Sign in again.")?;
            DesktopToken::new(&secret).map(Some).map_err(detail)
        })
        .await
    }

    pub async fn login_web(&self) -> Result<Account, String> {
        let _lease = self.lease("$account", None)?;
        let web = self.web_client(None)?;
        self.approve(
            "디스코드 계정으로 로그인",
            format!(
                "브라우저에서 {}의 로그인 페이지를 열어요.",
                self.web_origin().unwrap_or_default()
            ),
        )
        .await?;
        let login = web.start_login().await.map_err(detail)?;
        self.open_site(login.url().clone()).await?;
        let signed_in = login
            .wait(&CancellationToken::new())
            .await
            .map_err(detail)?;
        let account = Account {
            name: display_text(&signed_in.profile.name, 120),
        };
        if account.name.is_empty() {
            return Err("The verified moru account does not have a usable display name.".into());
        }
        // The legacy loopback callback does not return a state nonce. Never
        // accept the browser-supplied name: verify /api/me, then let the person
        // reject an unexpected account before any credential is saved.
        self.approve(
            "계정 확인",
            format!("브라우저에서 로그인한 계정이 ‘{}’인가요?", account.name),
        )
        .await?;
        if self.0.environment.portable() {
            *lock(&self.0.local_account) = Some((account.clone(), signed_in.token));
            return Ok(account);
        }
        let path = self.0.data.join("account.json");
        blocking(move || {
            let entry = keychain_entry("web-token");
            KeyringBackend
                .set(&entry, signed_in.token.expose_secret())
                .map_err(|_| "Could not update the OS keychain.")?;
            if let Err(error) = write_json(&path, &account) {
                let _ = KeyringBackend.delete(&entry);
                return Err(error);
            }
            Ok(account)
        })
        .await
    }

    pub async fn logout_web(&self) -> Result<(), String> {
        let _lease = self.lease("$account", None)?;
        self.approve("로그아웃", "이 앱에 저장된 moru.gg 로그인을 지워요.".into())
            .await?;
        if self.0.environment.portable() {
            lock(&self.0.local_account).take();
            return Ok(());
        }
        let path = self.0.data.join("account.json");
        blocking(move || {
            KeyringBackend
                .delete(&keychain_entry("web-token"))
                .map_err(|_| "Could not update the OS keychain.")?;
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(detail(error)),
            }
        })
        .await
    }

    pub async fn join_community(&self) -> Result<(), String> {
        if self.0.environment.portable() {
            return Err("The fixture QA host cannot open the public Discord invite.".into());
        }
        self.approve(
            "디스코드 서버",
            "브라우저에서 모루의 공식 디스코드 초대를 열어요.".into(),
        )
        .await?;
        self.open_browser(Url::parse(DISCORD_INVITE).map_err(detail)?)
            .await
    }

    pub async fn open_pack(&self, id: String) -> Result<(), String> {
        let job = self.fetch_job(id).await?;
        let publication = self
            .receipt(&job)?
            .ok_or("This job has no saved publication.")?;
        self.approve(
            "공개된 번역 열기",
            format!(
                "브라우저에서 {}의 번역 페이지를 열어요.",
                self.web_origin().unwrap_or_default()
            ),
        )
        .await?;
        self.open_site(Url::parse(&publication.url).map_err(detail)?)
            .await
    }

    async fn open_site(&self, url: Url) -> Result<(), String> {
        if !self.is_site_url(&url) {
            return Err("Refused to open an address outside the configured moru site.".into());
        }
        self.open_browser(url).await
    }

    fn is_site_url(&self, url: &Url) -> bool {
        url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && self
                .web_origin()
                .and_then(|origin| Url::parse(origin).ok())
                .is_some_and(|origin| url.origin() == origin.origin())
    }

    async fn open_browser(&self, url: Url) -> Result<(), String> {
        let shell = self.0.shell.clone();
        blocking(move || shell.open_browser(&url)).await
    }

    pub async fn publish_job(&self, id: String) -> Result<Publication, String> {
        let _lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        let (metadata, web) = self.prepare_publication(&job).await?;
        self.approve(
            "번역 공개",
            format!(
                "‘{}’의 검증된 번역 파일을 {}에 공개해요. 원본 모드팩과 API 키는 보내지 않아요.",
                metadata.modpack_name,
                self.web_origin().unwrap_or_default()
            ),
        )
        .await?;
        self.publish_approved(&job, Some((metadata, web))).await
    }

    async fn prepare_publication(&self, job: &JobDir) -> Result<(PackMetadata, WebClient), String> {
        if self.is_example(job) || self.is_mock(job) {
            return Err("Tutorial and scripted test jobs cannot be published.".into());
        }
        if job.record.state != JobState::Completed {
            return Err("Only completed jobs can be published.".into());
        }
        let token = self.web_token().await?;
        let previous = self.receipt(job)?;
        if previous.is_some() && token.is_none() {
            return Err("Sign in before updating a previously published pack.".into());
        }
        let web = self.web_client(token)?;
        let id = job.record.id.clone();
        let this = self.clone();
        let metadata = blocking(move || {
            let job = this.open_job(&id)?;
            let path = Path::new(&job.record.modpack);
            check_source(path)?;
            let manifest = pack_manifest(path);
            let loader = manifest
                .minecraft
                .mod_loaders
                .iter()
                .find(|loader| loader.primary)
                .or_else(|| manifest.minecraft.mod_loaders.first())
                .and_then(|loader| {
                    ["neoforge", "forge", "fabric", "quilt"]
                        .into_iter()
                        .find(|&prefix| {
                            loader.id == prefix
                                || loader
                                    .id
                                    .strip_prefix(prefix)
                                    .is_some_and(|suffix| suffix.starts_with('-'))
                        })
                })
                .map(str::to_owned);
            let modpack_name = nonempty(&manifest.name, 200)
                .or_else(|| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| nonempty(name, 200))
                })
                .ok_or("The selected modpack does not have a usable name.")?;
            Ok(PackMetadata {
                pack_id: previous.map(|receipt| receipt.pack_id),
                modpack_name,
                modpack_version: nonempty(&manifest.version, 100),
                curseforge_id: public_project_id(manifest.project_id),
                curseforge_file_id: public_project_id(manifest.file_id),
                loader,
                game_versions: job
                    .record
                    .options
                    .minecraft_version
                    .map(|version| vec![version]),
                source_lang: job.record.source,
                target_lang: job.record.target,
                ..Default::default()
            })
        })
        .await?;
        Ok((metadata, web))
    }

    pub(crate) async fn publish_approved(
        &self,
        job: &JobDir,
        prepared: Option<(PackMetadata, WebClient)>,
    ) -> Result<Publication, String> {
        if self.is_example(job) || self.is_mock(job) {
            return Err("Tutorial and scripted test jobs cannot be published.".into());
        }
        let (metadata, web) = match prepared {
            Some(pair) => pair,
            None => self.prepare_publication(job).await?,
        };
        let id = job.record.id.clone();
        let path = Path::new(&job.record.modpack).to_owned();
        blocking(move || check_source(&path)).await?;
        let receipt =
            moru_runtime::publish_job(job, metadata, &web, &CancellationToken::new()).await?;
        let publication = self.validate_receipt(receipt.pack_id, &receipt.url)?;
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            write_json(&job.dir.join("publication.json"), &publication)
                .map_err(|error| format!("The website registered the pack, but its local receipt could not be saved: {error}"))?;
            Ok(publication)
        }).await
    }

    pub(crate) fn receipt(&self, job: &JobDir) -> Result<Option<Publication>, String> {
        let found: Option<Publication> = read_json(&job.dir.join("publication.json"))?;
        found
            .map(|receipt| self.validate_receipt(receipt.pack_id, &receipt.url))
            .transpose()
    }

    pub(crate) fn validate_receipt(
        &self,
        pack_id: String,
        url: &str,
    ) -> Result<Publication, String> {
        let mut url = Url::parse(url)
            .map_err(|_| "The publication receipt did not contain a valid pack address.")?;
        let local = self
            .web_origin()
            .and_then(|origin| Url::parse(origin).ok())
            .filter(|origin| origin.scheme() == "http" && origin.host_str() == Some("127.0.0.1"));
        // Local moru can return the production canonical URL. Project only
        // a verified pack path onto the local origin; never open production.
        let project = local.is_some()
            && url.scheme() == "https"
            && url.host_str() == Some("moru.gg")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none();
        if !safe_id(&pack_id) || (!self.is_site_url(&url) && !project) || url.query().is_some() {
            return Err(
                "The website returned an unexpected publication receipt; no link was opened."
                    .into(),
            );
        }
        let mut segments = url
            .path_segments()
            .ok_or("The publication link has no pack path.")?;
        let pack = match segments.next() {
            Some("pack") => Some("pack"),
            Some("ko" | "en" | "ja" | "zh" | "zh-cn" | "zh-CN") => segments.next(),
            _ => None,
        };
        if pack != Some("pack")
            || segments.next() != Some(pack_id.as_str())
            || segments.next().is_some()
        {
            return Err("The publication link does not point to the registered pack.".into());
        }
        if project {
            let mut loopback = local.expect("projection requires a local origin");
            loopback.set_path(url.path());
            url = loopback;
        }
        Ok(Publication {
            url: url.to_string(),
            pack_id,
        })
    }

    pub(crate) async fn report_run(
        &self,
        job: &JobDir,
        approved: &Settings,
        failed: usize,
        unsupported: usize,
    ) -> Result<(), String> {
        // The upload confirmation explicitly covers counts only. Never attach
        // a local path, original text, a provider error body, a log or a stack.
        let current = self.settings();
        let failures = (approved.report_errors && current.report_errors && failed > 0).then(|| {
            (
                ReportKind::Bug,
                "translation-rows-failed",
                format!("{failed} translation rows failed validation or processing"),
            )
        });
        let files =
            (approved.report_untranslatable && current.report_untranslatable && unsupported > 0)
                .then(|| {
                    (
                        ReportKind::Untranslatable,
                        "unsupported-source-files",
                        format!("{unsupported} source files were unsupported"),
                    )
                });
        if failures.is_none() && files.is_none() {
            return Ok(());
        }
        let web = self.web_client(self.web_token().await?)?;
        let cancel = CancellationToken::new();
        let install_id = lock(&self.0.preferences).installation_id;
        for (kind, fingerprint, summary) in [failures, files].into_iter().flatten() {
            let mut report = AppReport::new(
                kind,
                fingerprint.to_owned(),
                install_id,
                VERSION.to_owned(),
                summary,
            );
            report.phase = Some("translate".into());
            report.source_lang = Some(job.record.source.clone());
            report.target_lang = Some(job.record.target.clone());
            web.send_report(&report, &cancel).await.map_err(detail)?;
        }
        Ok(())
    }
}

fn display_text(value: &str, max: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

fn nonempty(value: &str, max: usize) -> Option<String> {
    let value = display_text(value, max);
    (!value.is_empty() && value.encode_utf16().count() <= max).then_some(value)
}

fn public_project_id(value: Option<u32>) -> Option<u32> {
    value.filter(|&id| id > 0 && i32::try_from(id).is_ok())
}

fn pack_manifest(root: &Path) -> Manifest {
    [
        "manifest.json",
        "minecraftinstance.json",
        "modrinth.index.json",
    ]
    .into_iter()
    .find_map(|name| {
        let path = root.join(name).canonicalize().ok()?;
        if !path.starts_with(root) || !path.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let manifest: Manifest =
            serde_json::from_reader(BufReader::new(file.take(1024 * 1024))).ok()?;
        (!manifest.name.trim().is_empty()).then_some(manifest)
    })
    .unwrap_or_default()
}
