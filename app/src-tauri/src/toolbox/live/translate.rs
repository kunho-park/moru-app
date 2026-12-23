use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use moru_core::glossary::store::is_locale;
use moru_core::scanner::{ScanOptions, Scanner, minecraft_version};
use moru_translate::job::now_ms;
use moru_translate::prompt::{SpeechLevel, TermStyle};
use moru_translate::{
    JobControl, JobDir, JobOptions, JobRecord, JobRun, JobState, LaneEvent, MockScript,
    ScriptedModel, Stop, TmMemory, TranslationModel, TransportPolicy,
};
use moru_web_client::CancellationToken;
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::paths;
use super::{CANCELLED, Emit, Fields, ToolStream, check_cancel, json_line, read_bounded};
use crate::jobs::Scan;
use crate::models::{LOCALS, valid_model_id};
use crate::prompts::{Lang, count, price, usd};
use crate::{Environment, Lease, Workbench, blocking, detail};

const MAX_CONCURRENT: usize = 64;
const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
const MOCK_MARKER: &str = "toolbox-mock";
const MOCK_DATA_DIR: &str = "toolbox-mock-data";

struct Input {
    source: Option<String>,
    target: Option<String>,
    model: Option<String>,
    resume: Option<String>,
    modpack: Option<PathBuf>,
    data: PathBuf,
    out: Option<PathBuf>,
    mock: Option<PathBuf>,
    version: Option<String>,
    speech: Option<SpeechLevel>,
    terms: Option<TermStyle>,
    concurrent: Option<usize>,
    no_tm: bool,
}

struct Prepared {
    lease: Lease,
    data: PathBuf,
    source: PathBuf,
    out: Option<PathBuf>,
    record: JobRecord,
    resume: bool,
    no_tm: bool,
    example: bool,
    mock: Option<Mock>,
    scan: Scan,
}

struct Mock {
    script: MockScript,
    digest: String,
}

pub(super) async fn run(
    wb: &Workbench,
    fields: Fields<'_>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let input = Input::new(wb, fields)?;
    let json_lines = fields.flag("json");
    let offline = fields.flag("offline") || input.mock.is_some() || wb.0.environment.portable();
    if !json_lines {
        emit(ToolStream::Stderr, "원문과 설치 가능 형식을 확인해요.\n");
    }
    let this = wb.clone();
    let stop_scan = cancel.clone();
    let prepared = blocking(move || input.prepare(&this, &stop_scan)).await?;
    check_cancel(cancel)?;
    approve(wb, &prepared, json_lines, emit).await?;
    check_cancel(cancel)?;

    let Prepared {
        lease,
        data,
        source,
        out,
        record,
        resume,
        no_tm,
        example,
        mock,
        scan,
    } = prepared;
    let using_mock = mock.is_some();
    let (model, mock_digest): (Box<dyn TranslationModel>, _) = if let Some(Mock {
        script,
        digest,
    }) = mock
    {
        (
            Box::new(ScriptedModel::from_script(&record.model, script)),
            Some(digest),
        )
    } else {
        let model = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("모델 요청 전에 번역을 중단했어요.".into()),
            result = wb.connect_model_with_effort(wb.resolve_model(&record.model)?, record.options.reasoning_effort) => result?,
        };
        (Box::new(model), None)
    };
    check_cancel(cancel)?;

    let this = wb.clone();
    let job_data = data.clone();
    let left_out = scan.left_out.clone();
    let job = blocking(move || {
        paths::validate_data(&job_data)?;
        let mut job = if resume {
            let job = paths::open_job(&this, &job_data, &record.id)?;
            if job.record != record {
                return Err("승인하는 동안 작업이 바뀌었어요. 작업 상태를 다시 확인해요.".into());
            }
            verify_mock(&job, mock_digest.as_deref())?;
            job
        } else {
            create_job(&job_data, record, example, mock_digest.as_deref())?
        };
        job.record.options.no_tm |= no_tm;
        job.record.options.left_out = left_out;
        Ok(job)
    })
    .await?;
    let control = JobControl::new();
    lease.signals(Some(control.clone()));
    if json_lines {
        json_line(
            emit,
            ToolStream::Stdout,
            &json!({"event":"job","job":job.record.id,"model":job.record.model,"mock":using_mock}),
        )?;
    } else {
        emit(
            ToolStream::Stderr,
            &format!(
                "작업 {} · {}{}\n",
                job.record.id,
                job.record.model,
                if using_mock { " (스크립트)" } else { "" }
            ),
        );
    }

    let (job, terms, memory) = blocking(move || {
        let terms = moru_runtime::job_glossary(&data, &job, offline, &scan.files)?;
        let memory = if job.record.options.no_tm {
            None
        } else {
            let mock_data;
            let data = if using_mock {
                // Script answers never enter the live translation memory.
                mock_data = data.join(MOCK_DATA_DIR);
                match fs::create_dir(&mock_data) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(detail(error)),
                }
                paths::validate_data(&mock_data)?;
                &mock_data
            } else {
                &data
            };
            Some(TmMemory::new(
                moru_runtime::open_memory(data)?,
                terms.rules(),
            ))
        };
        Ok(((job, scan, data), terms, memory))
    })
    .await?;
    let (mut job, scan, data) = job;
    if json_lines {
        json_line(
            emit,
            ToolStream::Stdout,
            &json!({"event":"glossary","rules":terms.rules().len(),"tm":memory.is_some(),"offline":offline}),
        )?;
    }

    let events = |event: &LaneEvent| {
        lane_event(event, json_lines, emit);
        if cancel.is_cancelled() {
            control.pause();
        }
    };
    let outcome = {
        let running = moru_translate::run_job(
            &mut job,
            JobRun {
                files: &scan.files,
                model: model.as_ref(),
                terms: &terms,
                memory: memory.as_ref(),
                control: &control,
                events: &events,
                transport: TransportPolicy::default(),
            },
        );
        tokio::pin!(running);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                // Preserve the journal and finish admitted requests. No new
                // requests are admitted; the job stays resumable.
                control.pause();
                running.await
            }
            result = &mut running => result,
        }
        .map_err(detail)?
    };
    lease.signals(None);
    let stopped_for_user = cancel.is_cancelled() && matches!(&outcome.stop, Stop::Paused(_));
    let glossary = memory.as_ref().map_or_else(
        || moru_translate::glossary_version(terms.rules()),
        |memory| memory.glossary_version().to_owned(),
    );
    drop(memory);
    drop(terms);
    drop(model);

    let has_result = outcome.has_result();
    let moru_translate::LaneOutcome {
        entries,
        stats,
        stop,
    } = outcome;
    // Half a map is no copy to play.
    let unfinished = job.record.options.map && !matches!(&stop, Stop::Completed);
    let (export, export_error) =
        if !has_result || unfinished || cancel.is_cancelled() || matches!(&stop, Stop::Cancelled) {
            (None, None)
        } else {
            let this = wb.clone();
            let result_record = job.record.clone();
            let export_cancel = cancel.clone();
            match blocking(move || {
                check_cancel(&export_cancel)?;
                // Export can read original override files while rendering. A
                // later symlink or changed selection cannot widen the earlier grant.
                paths::modpack(&this, &source)?;
                let base = if let Some(out) = out {
                    let out = moru_cli::desktop_inputs::directory(&out)?;
                    paths::protect_destination(&this, &out, Some(&source), &data)?;
                    out
                } else {
                    let current = paths::open_job(&this, &data, &result_record.id)?;
                    let out = current.dir.join("export");
                    fs::create_dir_all(&out).map_err(detail)?;
                    if moru_cli::desktop_inputs::directory(&out)? != out {
                        return Err("The job export directory moved.".into());
                    }
                    out
                };
                if result_record.options.map {
                    let job = paths::open_job(&this, &data, &result_record.id)?;
                    return moru_runtime::export_map(&job, &base).map(|copied| json!(copied));
                }
                export(
                    &result_record,
                    &base,
                    glossary,
                    &entries,
                    &scan.files,
                    &export_cancel,
                )
            })
            .await
            {
                Ok(value) => (Some(value), None),
                Err(_) if cancel.is_cancelled() => (None, None),
                Err(error) => {
                    emit(ToolStream::Stderr, &format!("내보내지 못했어요: {error}\n"));
                    (None, Some(error))
                }
            }
        };
    let export_failed = export_error.is_some()
        || export.as_ref().is_some_and(|value| {
            [
                &value["left_out"],
                &value["refused"],
                &value["withheld"]["rows"],
            ]
            .iter()
            .any(|list| list.as_array().is_some_and(|list| !list.is_empty()))
        });
    let success = matches!(&stop, Stop::Completed) && stats.failed_entries == 0 && !export_failed;
    json_line(
        emit,
        ToolStream::Stdout,
        &json!({
            "event":"result", "job":job.record.id, "state":job.record.state, "model":job.record.model,
            "mock":using_mock, "pause":job.record.pause, "stats":stats, "usage":job.record.usage,
            "unsupported_files":scan.unsupported, "manual_review":scan.manual_review,
            "export":export, "export_error":export_error,
        }),
    )?;
    drop(lease);
    Ok(
        if stopped_for_user
            || (cancel.is_cancelled() && export.is_none())
            || matches!(stop, Stop::Cancelled)
        {
            CANCELLED
        } else if success {
            0
        } else {
            1
        },
    )
}

impl Input {
    fn new(wb: &Workbench, fields: Fields<'_>) -> Result<Self, String> {
        let locale = |key| {
            fields
                .text(key)
                .map(|text| text.trim().to_ascii_lowercase())
        };
        let speech = fields
            .text("speech_level")
            .map(|value| SpeechLevel::parse(value).ok_or("Unknown speech level."))
            .transpose()?;
        let terms = fields
            .text("term_style")
            .map(|value| TermStyle::parse(value).ok_or("Unknown term style."))
            .transpose()?;
        let concurrent = fields
            .number("max_concurrent")?
            .map(|n| {
                let n = usize::try_from(n).map_err(|_| "Invalid max concurrency.".to_owned())?;
                if !(1..=MAX_CONCURRENT).contains(&n) {
                    return Err(format!(
                        "동시 호출 수는 1~{MAX_CONCURRENT} 사이로 입력해요."
                    ));
                }
                Ok(n)
            })
            .transpose()?;
        Ok(Self {
            source: locale("source"),
            target: locale("target"),
            model: fields.text("model").map(str::to_owned),
            resume: fields.text("resume").map(str::to_owned),
            modpack: fields.path("modpack").map(Path::to_path_buf),
            data: fields.data(wb),
            out: fields.path("out").map(Path::to_path_buf),
            mock: fields.path("mock").map(Path::to_path_buf),
            version: fields.text("minecraft_version").map(str::to_owned),
            speech,
            terms,
            concurrent,
            no_tm: fields.flag("no_tm"),
        })
    }

    fn prepare(self, wb: &Workbench, cancel: &CancellationToken) -> Result<Prepared, String> {
        paths::restrict_portable(wb, &self.data, true)?;
        paths::validate_data(&self.data)?;
        let mock = self.mock.as_deref().map(read_mock).transpose()?;
        let (lease, mut record, source, example) = if let Some(id) = &self.resume {
            let lease = paths::job_scope(wb, &self.data, id)?;
            let job = paths::open_job(wb, &self.data, id)?;
            verify_mock(&job, mock.as_ref().map(|mock| mock.digest.as_str()))?;
            self.check_resume(&job.record)?;
            let source = paths::job_source(wb, &self.data, &job, self.modpack.as_deref())?;
            let example = wb.is_example(&job);
            (lease, job.record, source, example)
        } else {
            let selection = wb.selection().ok();
            let picked = self
                .modpack
                .as_deref()
                .or_else(|| selection.as_ref().map(|selection| selection.path.as_path()))
                .ok_or("번역할 모드팩 폴더나 맵을 선택해요.")?;
            let source = paths::modpack(wb, picked)?;
            let example = selection
                .as_ref()
                .is_some_and(|selection| selection.path == source && selection.is_example)
                || matches!(&wb.0.environment, Environment::Native { example }
                    if example.canonicalize().is_ok_and(|example| source.starts_with(example)));
            let record = self.new_record(wb, &source)?;
            let lease = paths::job_scope(wb, &self.data, &record.id)?;
            (lease, record, source, example)
        };
        if self.data.starts_with(&source) {
            return Err("모드팩 폴더 바깥의 작업 데이터 폴더를 선택해요.".into());
        }
        if let Some(out) = &self.out {
            paths::protect_destination(wb, out, Some(&source), &self.data)?;
        }
        validate_saved_options(&record)?;
        let (provider, name) = record
            .model
            .split_once('/')
            .ok_or("모델을 provider/model 형식으로 선택해요.")?;
        if (!crate::safe_id(provider) && provider != "llama.cpp") || !valid_model_id(name) {
            return Err("모델을 provider/model 형식으로 선택해요.".into());
        }
        check_cancel(cancel)?;
        let scan = {
            let _guard = wb.0.scanner.blocking_lock();
            check_cancel(cancel)?;
            let options = ScanOptions {
                cache_dir: Some(paths::scan_cache(&self.data)?),
            };
            // A translation applied from this source language is read as it was before.
            let originals = wb.originals_of(&source, &record.source)?;
            let (scan, _) = Scanner::new(&record.source, &record.target, &[])
                .scan_with_over(&source, &options, originals.as_ref())
                .map_err(detail)?;
            let version = if self.resume.is_some() {
                record.options.minecraft_version.clone()
            } else {
                record
                    .options
                    .minecraft_version
                    .take()
                    .or_else(|| minecraft_version::detect(&source))
            };
            Scan::from_result(&scan, version, record.options.scope.as_ref())
        };
        check_cancel(cancel)?;
        if !scan.files.iter().any(|file| !file.source.is_empty()) {
            return Err(format!(
                "번역 가능한 원문이 없어요. 미지원 파일 {}개 · 직접 검수 {}개.",
                scan.unsupported.len(),
                scan.manual_review.len()
            ));
        }
        if self.resume.is_none() {
            record.options.minecraft_version.clone_from(&scan.version);
            record.options.map = scan.map.is_some();
        }
        Ok(Prepared {
            lease,
            data: self.data,
            source,
            out: self.out,
            record,
            resume: self.resume.is_some(),
            no_tm: self.no_tm,
            example,
            mock,
            scan,
        })
    }

    fn new_record(&self, wb: &Workbench, source: &Path) -> Result<JobRecord, String> {
        let settings = wb.settings();
        let model = self.model.clone().unwrap_or(settings.translate_model);
        let model = if model.is_empty() && self.mock.is_some() {
            "mock/script".to_owned()
        } else {
            model
        };
        if model.is_empty() {
            return Err("번역 모델을 선택하거나 설정에서 지정해요.".into());
        }
        let now = now_ms();
        let defaults = JobOptions::default();
        let reasoning_effort = settings
            .model_efforts
            .get(&model)
            .copied()
            .filter(|_| self.mock.is_none());
        Ok(JobRecord {
            id: Uuid::new_v4().simple().to_string(),
            modpack: source
                .to_str()
                .ok_or("The modpack folder name must be Unicode.")?
                .to_owned(),
            source: self.source.clone().unwrap_or_else(|| "en_us".to_owned()),
            target: self.target.clone().ok_or("번역할 언어 코드를 입력해요.")?,
            model,
            options: JobOptions {
                reasoning_effort,
                compact_short_batches: settings.compact_short_batches,
                speech_level: self.speech.unwrap_or(defaults.speech_level),
                term_style: self.terms.unwrap_or(defaults.term_style),
                minecraft_version: self.version.clone(),
                max_concurrent: self.concurrent.unwrap_or(defaults.max_concurrent),
                no_tm: self.no_tm,
                ..defaults
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: now,
            updated_ms: now,
        })
    }

    fn check_resume(&self, record: &JobRecord) -> Result<(), String> {
        if !matches!(record.state, JobState::Paused | JobState::Running) {
            return Err("일시정지되거나 중단된 작업만 이어서 번역할 수 있어요.".into());
        }
        if self.source.as_ref().is_some_and(|v| v != &record.source)
            || self.target.as_ref().is_some_and(|v| v != &record.target)
            || self.model.as_ref().is_some_and(|v| v != &record.model)
            || self
                .version
                .as_ref()
                .is_some_and(|v| Some(v) != record.options.minecraft_version.as_ref())
            || self
                .speech
                .is_some_and(|v| v != record.options.speech_level)
            || self.terms.is_some_and(|v| v != record.options.term_style)
            || self
                .concurrent
                .is_some_and(|v| v != record.options.max_concurrent)
        {
            return Err("이어서 번역할 때는 저장된 언어·모델·게임 버전·문체·동시 호출 수를 바꿀 수 없어요. 변경하려면 새 작업을 시작해요.".into());
        }
        Ok(())
    }
}

pub(super) fn validate_saved_options(record: &JobRecord) -> Result<(), String> {
    if record.source == record.target
        || [&record.source, &record.target]
            .into_iter()
            .any(|code| code.len() > 32 || !is_locale(code))
    {
        return Err("서로 다른 Minecraft 언어 코드 두 개를 선택해요.".into());
    }
    let options = &record.options;
    if let Some(version) = &options.minecraft_version {
        validate_version(version)?;
    }
    let defaults = JobOptions::default();
    if !(1..=MAX_CONCURRENT).contains(&options.max_concurrent)
        || !(1..=defaults.batch_size).contains(&options.batch_size)
        || !(1..=defaults.max_batch_chars).contains(&options.max_batch_chars)
        || options.max_refine > defaults.max_refine
    {
        return Err(
            "The saved job exceeds the desktop lane's batching or concurrency limits.".into(),
        );
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), String> {
    let bytes = version.as_bytes();
    if bytes.len() > 64
        || !bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        || !bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        || !bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"._- ".contains(&b))
    {
        return Err("올바른 Minecraft 버전 ID를 입력해요.".into());
    }
    Ok(())
}

fn read_mock(path: &Path) -> Result<Mock, String> {
    let bytes = read_bounded(path, MAX_SCRIPT_BYTES, "Mock script")?;
    let mut hex = String::with_capacity(64);
    for &byte in digest(&SHA256, &bytes).as_ref() {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 15)]));
    }
    let script: MockScript = serde_json::from_slice(&bytes)
        .map_err(|error| format!("스크립트 JSON을 확인해요: {error}"))?;
    if script.turns.iter().any(|turn| turn.delay_ms > 30_000) {
        return Err("스크립트 응답의 지연 시간을 30초 이하로 입력해요.".into());
    }
    Ok(Mock {
        script,
        digest: hex,
    })
}

fn verify_mock(job: &JobDir, wanted: Option<&str>) -> Result<(), String> {
    let marker = job.dir.join(MOCK_MARKER);
    match (fs::symlink_metadata(&marker), wanted) {
        (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        (Err(error), Some(_)) if error.kind() == std::io::ErrorKind::NotFound => {
            Err("실제 모델로 시작한 작업은 스크립트 모델로 이어서 번역할 수 없어요.".into())
        }
        (Ok(_), Some(wanted)) => {
            let saved = read_bounded(&marker, 64, "Mock job marker")?;
            if saved == wanted.as_bytes() {
                Ok(())
            } else {
                Err("작업을 시작할 때 사용한 것과 같은 스크립트 파일을 선택해요.".into())
            }
        }
        (Ok(_), None) => Err(
            "이 작업은 스크립트로 시작했어요. 원래 스크립트 파일을 선택해 이어서 번역해요.".into(),
        ),
        (Err(error), _) => Err(detail(error)),
    }
}

fn create_job(
    data: &Path,
    record: JobRecord,
    example: bool,
    mock: Option<&str>,
) -> Result<JobDir, String> {
    let root = data.join("jobs");
    fs::create_dir_all(&root).map_err(detail)?;
    let dir = root.join(&record.id);
    fs::create_dir(&dir).map_err(detail)?;
    if let Some(digest) = mock {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(MOCK_MARKER))
            .map_err(detail)?;
        file.write_all(digest.as_bytes()).map_err(detail)?;
        file.sync_all().map_err(detail)?;
    }
    if example {
        fs::File::create_new(dir.join("example")).map_err(detail)?;
    }
    JobDir::create(&root, record).map_err(detail)
}

/// Reports the preflight facts, then asks before a paid model translates.
/// Scripted runs and local models start without a prompt.
async fn approve(
    wb: &Workbench,
    prepared: &Prepared,
    json_lines: bool,
    emit: Emit<'_>,
) -> Result<(), String> {
    let record = &prepared.record;
    let mock = prepared.mock.is_some();
    let (files, entries, existing, pending) = prepared.scan.counts();
    let facts = if mock {
        None
    } else {
        Some(wb.resolve_model(&record.model)?)
    };
    let estimate = match &facts {
        Some(facts) => prepared.scan.estimate(facts),
        None => Some((0., 0.)),
    };
    if json_lines {
        json_line(
            emit,
            ToolStream::Stdout,
            &json!({
                "event":"preflight", "model":record.model, "mock":mock, "source":record.source, "target":record.target,
                "files":files, "entries":entries, "existing":existing, "pending":pending, "unsupported_files":prepared.scan.unsupported,
                "manual_review":prepared.scan.manual_review, "minecraft_version":prepared.scan.version,
                "estimate_expected_usd":estimate.map(|value| value.0), "estimate_conservative_usd":estimate.map(|value| value.1),
            }),
        )?;
    }
    let Some(facts) = facts.filter(|facts| !LOCALS.contains(&facts.provider.as_str())) else {
        return Ok(());
    };
    let lang = Lang::of(&wb.settings().ui_locale);
    let title = if prepared.resume {
        lang.pick([
            "이어서 번역",
            "Resume translation",
            "翻訳を再開",
            "继续翻译",
        ])
    } else {
        lang.pick(["번역 시작", "Start translation", "翻訳を開始", "开始翻译"])
    };
    let (name, pair) = (
        &facts.name,
        format!("{} → {}", record.source, record.target),
    );
    let (files, lines, existing) = (count(files), count(pending), count(existing));
    let (question, counts) = match lang {
        Lang::Ko => (
            format!("{name} 모델로 {lines}줄을 번역할까요?"),
            format!("{pair} · 파일 {files} · 기존 번역 {existing}"),
        ),
        Lang::En => (
            format!("Translate {lines} lines with {name}?"),
            format!("{pair} · {files} files · {existing} already translated"),
        ),
        Lang::Ja => (
            format!("{name} で {lines} 行を翻訳しますか？"),
            format!("{pair} · ファイル {files} · 既存の訳 {existing}"),
        ),
        Lang::Zh => (
            format!("使用 {name} 翻译 {lines} 行吗？"),
            format!("{pair} · 文件 {files} · 已有译文 {existing}"),
        ),
    };
    let cost = estimate.map_or_else(
        || price(lang, &facts),
        |(expected, conservative)| format!("≈ {} – {}", usd(expected), usd(conservative)),
    );
    let model = format!("{}/{} · {cost}", facts.provider, facts.id);
    wb.approve(title, format!("{question}\n{counts}\n{model}"))
        .await
}

fn lane_event(event: &LaneEvent, json_lines: bool, emit: Emit<'_>) {
    if json_lines {
        // Lane events consist entirely of serializable types.
        let _ = json_line(emit, ToolStream::Stdout, event);
        return;
    }
    let message = match event {
        LaneEvent::Preparing { phase, done, total } => {
            let label = match *phase {
                "classify" => "번역할 문장을 확인해요",
                "graph" => "관련 문장과 용어를 찾아요",
                "rules" => "반복되는 이름 표기를 하나로 정해요",
                "batches" => "번역할 문장을 묶어요",
                "validate" => "번역 결과를 검사해요",
                "memory" => "저장한 번역을 확인해요",
                _ => "번역을 준비해요",
            };
            match (done, total) {
                (Some(done), Some(total)) => format!("{label} · {done}/{total}\n"),
                _ => format!("{label}\n"),
            }
        }
        LaneEvent::Plan { total, settled } => format!("{settled}/{total}줄 처리됨\n"),
        LaneEvent::Progress { file, done, total } => format!("{done}/{total} · {file}\n"),
        LaneEvent::EntryFailed { file, key, errors } => {
            format!("실패 · {file} / {key}: {}\n", errors.join("; "))
        }
        LaneEvent::Paused { pause } => {
            format!("일시정지 · {}: {}\n", pause.reason.as_str(), pause.detail)
        }
        _ => return,
    };
    emit(ToolStream::Stderr, &message);
}

fn export(
    record: &JobRecord,
    base: &Path,
    glossary: String,
    entries: &[moru_translate::lane::EntryResult],
    files: &[moru_translate::LaneFile],
    cancel: &CancellationToken,
) -> Result<Value, String> {
    check_cancel(cancel)?;
    let dir = tempfile::Builder::new()
        .prefix("moru-")
        .tempdir_in(base)
        .map_err(detail)?;
    let path = dir
        .path()
        .to_str()
        .ok_or("The export path must be Unicode.")?;
    let generated =
        moru_translate::export(record, path, Some(glossary), entries, files).map_err(detail)?;
    check_cancel(cancel)?;
    let output = if generated.resourcepack_files.is_empty() && generated.override_files.is_empty() {
        None
    } else {
        Some(dir.keep())
    };
    Ok(json!({
        "directory":output, "resourcepack_files":generated.resourcepack_files, "override_files":generated.override_files,
        "lock":generated.lock_path, "left_out":generated.left_out, "refused":generated.refused,
        "skipped_existing":generated.skipped_existing,
    }))
}
