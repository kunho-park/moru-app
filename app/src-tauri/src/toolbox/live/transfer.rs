use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moru_translate::review::{Review, RowId};
use moru_translate::{JobDir, JobState, TranslationModel};
use moru_web_client::{CancellationToken, DesktopToken, PackMetadata, WebClient};
use url::Url;
use uuid::Uuid;

use super::super::paths;
use super::{CANCELLED, Emit, Fields, ToolStream, check_cancel, json_line, read_bounded};
use crate::prompts::Lang;
use crate::review_actions::retranslate_chain;
use crate::{Lease, VERSION, Workbench, blocking, detail, write_json};

const MAX_ROWS_BYTES: u64 = 1024 * 1024;
const MAX_ROWS: usize = 2000;
const PUBLIC_SITE: &str = "https://moru.gg";

struct JobSelection {
    _lease: Lease,
    data: PathBuf,
    source: PathBuf,
    job: JobDir,
}

impl JobSelection {
    async fn open(wb: &Workbench, fields: Fields<'_>) -> Result<Self, String> {
        let data = fields.data(wb);
        let id = fields.required("job")?.to_owned();
        let folder = fields.path("modpack_root").map(Path::to_path_buf);
        let this = wb.clone();
        blocking(move || {
            let _lease = paths::job_scope(&this, &data, &id)?;
            let job = paths::open_job(&this, &data, &id)?;
            let source = paths::job_source(&this, &data, &job, folder.as_deref())?;
            Ok(Self {
                _lease,
                data,
                source,
                job,
            })
        })
        .await
    }

    async fn recheck(&self, wb: &Workbench) -> Result<(), String> {
        let this = wb.clone();
        let data = self.data.clone();
        let source = self.source.clone();
        let record = self.job.record.clone();
        blocking(move || {
            let job = paths::open_job(&this, &data, &record.id)?;
            if job.record != record {
                return Err("승인하는 동안 작업이 바뀌었어요. 작업 상태를 다시 확인해요.".into());
            }
            paths::job_source(&this, &data, &job, Some(&source))?;
            Ok(())
        })
        .await
    }
}

pub(super) async fn retranslate(
    wb: &Workbench,
    fields: Fields<'_>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let path = fields
        .path("rows")
        .ok_or("검수 행 ID가 담긴 JSON 파일을 선택해요.")?
        .to_owned();
    let selected = JobSelection::open(wb, fields).await?;
    if wb.is_mock(&selected.job) {
        return Err("스크립트 작업에는 실제 모델로 검수 제안을 만들 수 없어요.".into());
    }
    super::translate::validate_saved_options(&selected.job.record)?;
    let rows = blocking(move || read_rows(&path)).await?;
    check_cancel(cancel)?;
    // The review desk's chain; each model connects when it first calls it.
    let settings = wb.settings();
    let (role, chain) = retranslate_chain(&settings, &selected.job.record);
    let chain = wb.resolve_chain(&chain)?;
    let chosen = format!("{}/{}", chain[0].provider, chain[0].id);
    wb.approve_retranslate(&selected.job, &chain, &rows, &settings)
        .await?;
    check_cancel(cancel)?;
    selected.recheck(wb).await?;
    emit(
        ToolStream::Stderr,
        &format!(
            "{} · {chosen} · {}줄 다시 번역\n",
            selected.job.record.id,
            rows.len()
        ),
    );
    let model = wb.lazy_chain(role, chain, &settings);
    let review = Review::new(&selected.job);
    let preview = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            emit(ToolStream::Stderr, "다시 번역을 중단했어요. 적용되지 않았어요. 공급자가 이미 시작된 호출의 사용량을 계산할 수 있어요.\n");
            return Ok(CANCELLED);
        }
        result = tokio::time::timeout(Duration::from_secs(600), review.retranslate(&rows, &model)) => result
            .map_err(|_| "다시 번역하는 시간이 지났어요. 공급자가 이미 시작된 호출의 사용량을 계산할 수 있어요.")?
            .map_err(detail)?,
    };
    for switch in model.take_switches() {
        emit(ToolStream::Stderr, &format!("대체 모델 · {}\n", switch.to));
    }
    let exit = if preview.failures.is_empty() { 0 } else { 1 };
    json_line(emit, ToolStream::Stdout, &preview)?;
    Ok(exit)
}

fn read_rows(path: &Path) -> Result<Vec<RowId>, String> {
    let bytes = read_bounded(path, MAX_ROWS_BYTES, "Review row IDs")?;
    let rows: Vec<RowId> = serde_json::from_slice(&bytes)
        .map_err(|error| format!("검수 행 ID JSON을 확인해요: {error}"))?;
    if !(1..=MAX_ROWS).contains(&rows.len()) {
        return Err(format!("다시 번역할 행 ID를 1~{MAX_ROWS}개 선택해요."));
    }
    let mut seen = HashSet::with_capacity(rows.len());
    for row in &rows {
        if row.file.len() > 4096
            || row.file.contains(['\\', ':'])
            || row
                .file
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
            || row.key.is_empty()
            || row.key.len() > 65536
            || row
                .file
                .chars()
                .chain(row.key.chars())
                .any(char::is_control)
            || row.source_digest.len() != 16
            || !row
                .source_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || !seen.insert(row)
        {
            return Err("검수 목록에서 얻은 고유한 행 ID를 입력해요.".into());
        }
    }
    Ok(rows)
}

pub(super) async fn publish(
    wb: &Workbench,
    fields: Fields<'_>,
    stdin: Option<String>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let configured = wb
        .web_origin()
        .ok_or("이 앱에는 연결할 모루 사이트가 없어요.")?;
    let origin = approved_origin(configured, fields.text("web"))?;
    let token = if fields.flag("token_stdin") {
        if wb.0.environment.portable() || origin.as_str().trim_end_matches('/') != PUBLIC_SITE {
            return Err(
                "모루 계정 토큰은 설치된 앱에서 https://moru.gg에 직접 올릴 때만 사용해요.".into(),
            );
        }
        Some(desktop_token(
            stdin.as_deref().ok_or("모루 데스크톱 토큰을 입력해요.")?,
        )?)
    } else {
        if stdin.is_some() {
            return Err("토큰을 사용하려면 token_stdin을 선택해요.".into());
        }
        None
    };
    let name = public_text(fields.required("name")?, 200)?;
    let modpack_version = fields
        .text("modpack_version")
        .map(|version| public_text(version, 100))
        .transpose()?;
    let curseforge_id = fields
        .number("curseforge_id")?
        .map(|id| {
            if !(1..=i32::MAX as u64).contains(&id) {
                return Err("CurseForge 프로젝트 ID를 확인해요.".to_owned());
            }
            Ok(id as u32)
        })
        .transpose()?;
    let selected = JobSelection::open(wb, fields).await?;
    let job = &selected.job;
    require_publishable(wb, job)?;
    let previous = wb.receipt(job)?;
    let update = previous.is_some();
    if wb.publication_pending(job)? {
        return Err(
            "이 작업의 공개 결과를 확인하지 못했어요. 사이트에서 등록 여부를 확인해요.".into(),
        );
    }
    if update && token.is_none() {
        return Err(
            "이미 공개한 번역을 갱신하려면 실제 공개 사이트의 모루 데스크톱 토큰이 필요해요."
                .into(),
        );
    }
    let signed = token.is_some();
    let web = WebClient::new(origin.as_str(), VERSION, token).map_err(detail)?;
    let metadata = PackMetadata {
        modpack_name: name,
        modpack_version,
        curseforge_id,
        pack_id: previous.map(|receipt| receipt.pack_id),
        game_versions: job
            .record
            .options
            .minecraft_version
            .as_ref()
            .map(|version| vec![version.clone()]),
        ..Default::default()
    };
    let lang = Lang::of(&wb.settings().ui_locale);
    let name = &metadata.modpack_name;
    let site = origin.origin().ascii_serialization();
    let question = match lang {
        Lang::Ko => format!("‘{name}’ 번역을 {site}에 올릴까요?"),
        Lang::En => format!("Publish ‘{name}’ to {site}?"),
        Lang::Ja => format!("‘{name}’ の翻訳を {site} に公開しますか？"),
        Lang::Zh => format!("将‘{name}’的翻译发布到 {site} 吗？"),
    };
    let who = if signed {
        lang.pick(["모루 토큰", "moru token", "moru トークン", "moru 令牌"])
    } else {
        lang.pick(["익명", "Anonymous", "匿名", "匿名"])
    };
    let pair = format!("{} → {}", job.record.source, job.record.target);
    wb.approve(
        lang.pick(["번역 공개", "Publish translation", "翻訳を公開", "发布翻译"]),
        format!("{question}\n{} · {pair} · {who}", job.record.id),
    )
    .await?;
    check_cancel(cancel)?;
    selected.recheck(wb).await?;
    check_cancel(cancel)?;
    emit(
        ToolStream::Stderr,
        "검수 내용을 다시 확인하고 공개 파일을 만들어요.\n",
    );
    let result = if update {
        update_pack(wb, &selected, metadata, &web, cancel).await
    } else {
        wb.publish_new(job, metadata, &web, cancel, None).await
    };
    let publication = match result {
        Ok(receipt) => receipt,
        Err(_) if cancel.is_cancelled() => {
            emit(
                ToolStream::Stderr,
                "공개를 중단했어요. 이미 전송한 요청이 있으면 모루 사이트에서 등록 여부를 확인해요.\n",
            );
            return Ok(CANCELLED);
        }
        Err(error) => return Err(error),
    };
    json_line(emit, ToolStream::Stdout, &publication)?;
    Ok(0)
}

async fn update_pack(
    wb: &Workbench,
    selected: &JobSelection,
    metadata: PackMetadata,
    web: &WebClient,
    cancel: &CancellationToken,
) -> Result<crate::web::Publication, String> {
    let job = &selected.job;
    let outcome = moru_runtime::publish_job(job, metadata, web, cancel, None)
        .await
        .map_err(detail)?;
    let facts = crate::web::PublicationFacts::of(&outcome, web);
    let mut publication =
        wb.validate_receipt(outcome.receipt.pack_id, &outcome.receipt.url, facts)?;
    let this = wb.clone();
    let id = job.record.id.clone();
    let data = selected.data.clone();
    blocking(move || {
        let job = paths::open_job(&this, &data, &id)?;
        write_json(&job.dir.join("publication.json"), &publication)?;
        publication.withheld = Some(outcome.withheld);
        Ok(publication)
    })
    .await
    .map_err(|error| format!("사이트에 등록됐지만 작업에 공개 결과를 저장하지 못했어요: {error}"))
}

fn require_publishable(wb: &Workbench, job: &JobDir) -> Result<(), String> {
    if wb.is_example(job) || wb.is_mock(job) {
        return Err("예제와 스크립트 번역은 공개할 수 없어요.".into());
    }
    if job.record.state != JobState::Completed {
        return Err("번역을 마친 작업만 공개할 수 있어요.".into());
    }
    Ok(())
}

fn approved_origin(configured: &str, requested: Option<&str>) -> Result<Url, String> {
    let configured =
        Url::parse(configured).map_err(|_| "The configured moru site is not a valid origin.")?;
    let Some(requested) = requested else {
        return Ok(configured);
    };
    let invalid = || "이 앱에 설정된 모루 사이트 주소만 사용할 수 있어요.".to_owned();
    let (_, authority) = requested.split_once("://").ok_or_else(invalid)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.is_empty()
        || authority.contains(['/', '\\', '@', '%', '?', '#'])
        || requested.chars().any(char::is_whitespace)
    {
        return Err(invalid());
    }
    let url = Url::parse(requested).map_err(|_| invalid())?;
    if url != configured {
        return Err(invalid());
    }
    Ok(configured)
}

fn desktop_token(text: &str) -> Result<DesktopToken, String> {
    let value = text.trim_end_matches(['\r', '\n']);
    if value.len() != 36 || !Uuid::parse_str(value).is_ok_and(|id| id.get_version_num() == 4) {
        return Err(
            "모루에서 발급한 데스크톱 토큰을 입력해요. 웹 세션이나 모델 API 키는 사용할 수 없어요."
                .into(),
        );
    }
    DesktopToken::new(value).map_err(detail)
}

fn public_text(text: &str, max: usize) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty()
        || text.chars().count() > max
        || text.chars().any(char::is_control)
        || text.starts_with(['/', '\\'])
        || text.as_bytes().get(1) == Some(&b':')
    {
        return Err(format!(
            "공개할 이름이나 버전을 {max}자 이내로 입력해요. 로컬 파일 경로는 넣지 않아요."
        ));
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn publication_accepts_only_the_configured_environment_origin() {
        assert!(approved_origin(PUBLIC_SITE, Some("https://moru.gg/")).is_ok());
        for url in [
            "https://moru.gg.evil.example/",
            "http://moru.gg/",
            "https://moru.gg:8080/",
            "https://@moru.gg/",
            "https://moru.gg/path/..",
            "https://moru.gg/?path=1",
        ] {
            assert!(approved_origin(PUBLIC_SITE, Some(url)).is_err(), "{url}");
        }
        let preview = "http://127.0.0.1:4194";
        assert!(approved_origin(preview, Some(PUBLIC_SITE)).is_err());
        assert_eq!(
            approved_origin(preview, None).unwrap().as_str(),
            "http://127.0.0.1:4194/"
        );
    }

    #[test]
    fn review_file_requires_unique_and_well_formed_stable_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("rows.json");
        let row = serde_json::json!({"file":"assets/fixture/lang/en_us.json","key":"item.fixture.tree","source_digest":"0123456789abcdef"});
        fs::write(&path, serde_json::to_vec(&[&row]).unwrap()).unwrap();
        assert_eq!(read_rows(&path).unwrap().len(), 1);
        fs::write(&path, serde_json::to_vec(&[&row, &row]).unwrap()).unwrap();
        assert!(read_rows(&path).is_err());
        let mut row = row;
        row["file"] = "../elsewhere".into();
        fs::write(&path, serde_json::to_vec(&[&row]).unwrap()).unwrap();
        assert!(read_rows(&path).is_err());
    }
}
