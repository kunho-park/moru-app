use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use moru_llm::{Model, Usage, cost::calculate_usage_cost};
use moru_translate::lane::EntryStatus;
use moru_translate::review::{
    AI_REVIEW_MAX_ROWS, AiReview, AiReviewPlan, Review, ReviewFilter, ReviewPreview, ReviewRow,
    ReviewTerm, RowId,
};
use serde::Serialize;
use uuid::Uuid;

use crate::models::{is_chatgpt, is_local_provider, rated};
use crate::prompts::{Lang, count, price, usd};
use crate::{Workbench, blocking, detail, lock};

/// The instructions, style notes and JSON around one request's rows.
const REQUEST_OVERHEAD: u64 = 2 * 1024;

/// Sent once the person approves a review queue. The rest of the queue
/// passes it back and goes without asking.
#[derive(Serialize)]
pub struct AiReviewApproval {
    approval: Uuid,
}

/// A job's approved review queue: these rows, each sent once, to this
/// model. Kept in memory only, so a restart asks again.
struct Approval {
    token: Uuid,
    model: String,
    rows: HashSet<RowId>,
}

#[derive(Default)]
pub(crate) struct ReviewApprovals(Mutex<HashMap<String, Approval>>);

impl ReviewApprovals {
    fn covers(&self, job: &str, token: Uuid, model: &str, rows: &[RowId]) -> bool {
        lock(&self.0).get(job).is_some_and(|approval| {
            approval.token == token
                && approval.model == model
                && rows.iter().all(|row| approval.rows.contains(row))
        })
    }

    /// A new queue replaces the job's earlier approval.
    fn grant(&self, job: &str, model: String, rows: HashSet<RowId>) -> Uuid {
        let token = Uuid::new_v4();
        lock(&self.0).insert(job.to_owned(), Approval { token, model, rows });
        token
    }

    fn sent(&self, job: &str, rows: &[RowId]) {
        if let Some(approval) = lock(&self.0).get_mut(job) {
            for row in rows {
                approval.rows.remove(row);
            }
        }
    }

    /// A deleted job's queue goes with it.
    pub(crate) fn forget(&self, job: &str) {
        lock(&self.0).remove(job);
    }
}

impl Workbench {
    pub async fn review_terms(&self, id: String, query: String) -> Result<Vec<ReviewTerm>, String> {
        self.review(id, move |review| review.terms(&query)).await
    }

    pub async fn review_term_replace(
        &self,
        id: String,
        term: ReviewTerm,
        find: String,
        rows: Option<Vec<RowId>>,
    ) -> Result<ReviewPreview, String> {
        self.review(id, move |review| {
            review.propose_term_replace(&term, &find, rows.as_deref())
        })
        .await
    }

    /// One request of a review queue: `rows` now, `queue` what is left of it,
    /// `approval` the token an earlier request of the queue returned.
    pub async fn review_ai(
        &self,
        id: String,
        rows: Vec<RowId>,
        queue: Vec<RowId>,
        approval: Option<Uuid>,
        emit: impl Fn(AiReviewApproval) + Send + Sync,
    ) -> Result<AiReview, String> {
        let _lease = self.lease(&id, None)?;
        let queue: HashSet<RowId> = queue.into_iter().collect();
        if !rows.iter().all(|row| queue.contains(row)) {
            return Err("The rows are not part of the review queue.".into());
        }
        let this = self.clone();
        let (job, selected) = (id.clone(), rows.clone());
        let (plan, original_model) = blocking(move || {
            let job = this.open_job(&job)?;
            if this.is_mock(&job) {
                return Err("A scripted test job cannot send review rows to a live model.".into());
            }
            let plan = Review::new(&job)
                .plan_ai_review(&selected)
                .map_err(detail)?;
            Ok((plan, job.record.model))
        })
        .await?;
        let settings = self.settings();
        let selected = if !settings.review_model.is_empty() {
            &settings.review_model
        } else if !settings.translate_model.is_empty() {
            &settings.translate_model
        } else {
            &original_model
        };
        let model = self.resolve_model(selected)?;
        let paid = !is_local_provider(&model.provider);
        self.approve_queue(&id, &model, &rows, queue, approval, &emit)
            .await?;
        // No credential access, OAuth refresh or provider request before the
        // person has approved this queue, its count and destination model.
        let model = self.connect_model(model).await?;
        let review = tokio::time::timeout(Duration::from_secs(180), plan.run(&model))
            .await
            .map_err(|_| "AI review timed out. The provider may count the request.".to_owned())??;
        if paid {
            self.0.review_approvals.sent(&id, &rows);
        }
        Ok(review)
    }

    /// Paid models ask once per review queue, with the whole queue's numbers;
    /// later requests carry the token that approval returned. A new queue,
    /// another model or a restart asks again. Local models never ask.
    async fn approve_queue(
        &self,
        job: &str,
        model: &Model,
        rows: &[RowId],
        queue: HashSet<RowId>,
        token: Option<Uuid>,
        emit: &(impl Fn(AiReviewApproval) + Sync),
    ) -> Result<(), String> {
        if is_local_provider(&model.provider) {
            return Ok(());
        }
        let name = format!("{}/{}", model.provider, model.id);
        let approvals = &self.0.review_approvals;
        if token.is_some_and(|token| approvals.covers(job, token, &name, rows)) {
            return Ok(());
        }
        let this = self.clone();
        let id = job.to_owned();
        let queue = blocking(move || {
            let job = this.open_job(&id)?;
            let mut rows = Review::new(&job).list(ReviewFilter::All).map_err(detail)?;
            rows.retain(|row| {
                matches!(row.status, EntryStatus::Failed | EntryStatus::Warning)
                    && queue.contains(&row.id)
            });
            Ok(rows)
        })
        .await?;
        let (title, message) = consent(Lang::of(&self.settings().ui_locale), model, &queue);
        self.approve(title, message).await?;
        let token = approvals.grant(job, name, queue.into_iter().map(|row| row.id).collect());
        emit(AiReviewApproval { approval: token });
        Ok(())
    }
}

fn consent(lang: Lang, model: &Model, queue: &[ReviewRow]) -> (&'static str, String) {
    let title = lang.pick(["AI 검수", "AI review", "AI 校正", "AI 校对"]);
    let requests = requests(queue);
    let (name, rows, calls) = (&model.name, count(queue.len()), count(requests.len()));
    let question = match lang {
        Lang::Ko => format!("{name} 모델로 {rows}줄을 검수할까요?"),
        Lang::En => format!("Review {rows} lines with {name}?"),
        Lang::Ja => format!("{name} で {rows} 行を校正しますか？"),
        Lang::Zh => format!("使用 {name} 校对 {rows} 行吗？"),
    };
    let calls = match lang {
        Lang::Ko => format!("호출 {calls}회"),
        Lang::En => format!("{calls} requests"),
        Lang::Ja => format!("リクエスト {calls} 回"),
        Lang::Zh => format!("请求 {calls} 次"),
    };
    // Every reply is priced at its token cap, so this is an upper estimate.
    let cost = if !is_chatgpt(model) && rated(model) {
        let total: f64 = requests
            .iter()
            .map(|&bytes| {
                let mut usage = Usage {
                    input: bytes + REQUEST_OVERHEAD,
                    output: AiReviewPlan::OUTPUT_TOKENS,
                    ..Usage::default()
                };
                calculate_usage_cost(&model.cost, &mut usage, None).total
            })
            .sum();
        format!("≈ {}", usd(total))
    } else {
        price(lang, model)
    };
    (
        title,
        format!(
            "{question}\n{}/{} · {calls} · {cost}",
            model.provider, model.id
        ),
    )
}

/// The row bytes of each request the review desk sends for `rows`. It packs
/// a queue with these budgets (`aiNext` in ReviewDesk.svelte.ts), so the
/// prompt counts the requests it will send.
fn requests(rows: &[ReviewRow]) -> Vec<u64> {
    const ROW_BYTES: usize = 28 * 1024;
    const ROW_FRAMING: usize = 400;
    const REPLY_TOKENS: f64 = 3_500.0;
    const ANSWER_FRAMING: f64 = 24.0;
    let mut requests = Vec::new();
    let (mut bytes, mut tokens, mut size) = (0, 0.0, 0);
    for row in rows {
        let current = row.translated_text.as_deref();
        let row_bytes = row.source_text.len()
            + current.map_or(0, str::len)
            + row.id.key.len()
            + row.id.file.len()
            + ROW_FRAMING;
        let reply = current.unwrap_or(&row.source_text).len() as f64 / 2.0 + ANSWER_FRAMING;
        if size == AI_REVIEW_MAX_ROWS
            || (size > 0 && (bytes + row_bytes > ROW_BYTES || tokens + reply > REPLY_TOKENS))
        {
            requests.push(bytes as u64);
            (bytes, tokens, size) = (0, 0.0, 0);
        }
        bytes += row_bytes;
        tokens += reply;
        size += 1;
    }
    if size > 0 {
        requests.push(bytes as u64);
    }
    requests
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use moru_llm::Protocol;
    use moru_translate::{JobDir, JobOptions, JobRecord, JobState, job::source_digest};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

    use super::*;
    use crate::{Environment, FolderPurpose, Settings, Shell, ToolPickKind};

    /// Gives one answer to every approval and keeps what it was asked.
    struct Prompts {
        answer: bool,
        asked: Mutex<Vec<(String, String)>>,
    }

    impl Prompts {
        fn new(answer: bool) -> Arc<Self> {
            Arc::new(Self {
                answer,
                asked: Mutex::default(),
            })
        }

        fn asked(&self) -> usize {
            lock(&self.asked).len()
        }
    }

    impl Shell for Prompts {
        fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
            lock(&self.asked).push((title.to_owned(), message.to_owned()));
            Ok(self.answer)
        }
        fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
            unreachable!()
        }
        fn open_browser(&self, _: &Url) -> Result<(), String> {
            unreachable!()
        }
    }

    fn row(n: usize) -> RowId {
        RowId {
            file: "demo.json".into(),
            key: format!("menu.{n:02}"),
            source_digest: source_digest("Hello %s"),
        }
    }

    /// A finished job whose first `rows` lines all failed validation.
    fn flagged_job(wb: &Workbench, modpack: &Path, rows: usize) -> JobDir {
        std::fs::create_dir_all(modpack).unwrap();
        let job = JobDir::create(
            &wb.jobs_dir(),
            JobRecord {
                id: "demo".into(),
                modpack: modpack.to_string_lossy().into_owned(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "ollama/translator".into(),
                options: JobOptions::default(),
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 1,
                updated_ms: 2,
            },
        )
        .unwrap();
        let entries: Vec<Value> = (0..rows)
            .map(|n| json!({"file":"demo.json","key":row(n).key,"source_text":"Hello %s","translated_text":"안녕","status":"failed","errors":["Missing argument"]}))
            .collect();
        job.write_result(&json!({"job":"demo","entries":entries}))
            .unwrap();
        job
    }

    /// The installed app's host: paid models resolve there without a key.
    fn native(root: &Path, shell: Arc<Prompts>) -> Workbench {
        Workbench::new(
            root.join("data"),
            Environment::Native {
                example: root.join("example"),
            },
            shell,
        )
        .unwrap()
    }

    /// Answers one model request the way Ollama does; returns the request body.
    async fn answer_once(listener: TcpListener, content: &str) -> String {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (mut request, mut buffer) = (Vec::new(), [0; 8192]);
        let (body, length) = loop {
            let read = socket.read(&mut buffer).await.unwrap();
            assert_ne!(read, 0, "the request ended early");
            request.extend_from_slice(&buffer[..read]);
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = std::str::from_utf8(&request[..end])
                    .unwrap()
                    .to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .map_or(0, |value| value.trim().parse().unwrap());
                break (end + 4, length);
            }
        };
        while request.len() < body + length {
            let read = socket.read(&mut buffer).await.unwrap();
            assert_ne!(read, 0, "the request ended early");
            request.extend_from_slice(&buffer[..read]);
        }
        let reply = format!(
            "{}\n",
            json!({"model": "reviewer", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"})
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request[body..].to_vec()).unwrap()
    }

    #[tokio::test]
    async fn declining_the_selected_model_sends_no_rows_and_writes_no_review() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shell = Prompts::new(false);
        let wb = native(&root, shell.clone());
        wb.save_settings(Settings {
            ui_locale: "en".into(),
            review_model: "dashscope/qwen-plus".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        let job = flagged_job(&wb, &root.join("pack"), 1);
        let approvals = Mutex::new(Vec::new());
        let error = wb
            .review_ai("demo".into(), vec![row(0)], vec![row(0)], None, |event| {
                lock(&approvals).push(event.approval)
            })
            .await
            .unwrap_err();
        assert_eq!(error, "Cancelled by the user.");
        assert_eq!(
            *lock(&shell.asked),
            [(
                "AI review".to_owned(),
                "Review 1 lines with qwen-plus?\ndashscope/qwen-plus · 1 requests · Price unknown"
                    .to_owned()
            )]
        );
        assert!(lock(&approvals).is_empty());
        assert!(Review::new(&job).batches().unwrap().is_empty());
    }

    #[tokio::test]
    async fn local_models_review_without_asking() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let pack = root.join("pack");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let shell = Prompts::new(false);
        let wb = Workbench::new(
            root.join("data"),
            Environment::Portable {
                fixture: pack.clone(),
                model_origin: Some(origin),
                web_origin: None,
            },
            shell.clone(),
        )
        .unwrap();
        wb.save_settings(Settings {
            review_model: "ollama/reviewer".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        flagged_job(&wb, &pack, 2);
        let approvals = Mutex::new(Vec::new());
        let (review, request) = tokio::join!(
            wb.review_ai(
                "demo".into(),
                vec![row(1)],
                vec![row(0), row(1)],
                None,
                |event| { lock(&approvals).push(event.approval) }
            ),
            answer_once(listener, r#"[{"row":0,"category":"style","after":null}]"#),
        );
        let review = review.unwrap();
        assert_eq!(review.findings.len(), 1);
        assert!(request.contains("menu.01") && !request.contains("menu.00"));
        assert_eq!(shell.asked(), 0);
        assert!(lock(&approvals).is_empty());
    }

    #[tokio::test]
    async fn paid_reviews_ask_once_per_queue_and_again_for_another_model_or_a_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shell = Prompts::new(true);
        let wb = native(&root, shell.clone());
        wb.save_settings(Settings {
            ui_locale: "en".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        flagged_job(&wb, &root.join("pack"), 30);
        let queue: Vec<_> = (0..30).map(row).collect();
        let whole = || queue.iter().cloned().collect::<HashSet<_>>();
        let tokens = Mutex::new(Vec::new());
        let emit = |event: AiReviewApproval| lock(&tokens).push(event.approval);
        let last = || *lock(&tokens).last().unwrap();
        let plus = wb.resolve_model("dashscope/qwen-plus").unwrap();

        // The first request asks once, with the whole queue's numbers.
        wb.approve_queue("demo", &plus, &queue[..24], whole(), None, &emit)
            .await
            .unwrap();
        assert_eq!(
            lock(&shell.asked)[0].1,
            "Review 30 lines with qwen-plus?\ndashscope/qwen-plus · 2 requests · Price unknown"
        );
        // The rest of the queue goes on the token without asking.
        wb.approve_queue("demo", &plus, &queue[24..], whole(), Some(last()), &emit)
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (1, 1));
        // The approval covers each row once.
        wb.0.review_approvals.sent("demo", &queue[..24]);
        wb.approve_queue("demo", &plus, &queue[..1], whole(), Some(last()), &emit)
            .await
            .unwrap();
        assert_eq!(shell.asked(), 2);
        // A new queue asks again.
        wb.approve_queue("demo", &plus, &queue[..1], whole(), None, &emit)
            .await
            .unwrap();
        assert_eq!(shell.asked(), 3);
        // So does another model, even with the queue's token.
        let max = wb.resolve_model("dashscope/qwen-max").unwrap();
        wb.approve_queue("demo", &max, &queue[..1], whole(), Some(last()), &emit)
            .await
            .unwrap();
        assert_eq!(shell.asked(), 4);
        // A restart forgets every approval.
        let restarted = native(&root, shell.clone());
        restarted
            .approve_queue("demo", &max, &queue[..1], whole(), Some(last()), &emit)
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (5, 5));
        // Local models never ask.
        let local = Model::unlisted("lm-studio", "reviewer", Protocol::OpenAiCompletions, "");
        restarted
            .approve_queue("demo", &local, &queue[..1], whole(), None, &emit)
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (5, 5));
    }

    #[test]
    fn a_queue_is_priced_at_every_reply_cap() {
        let mut model = Model::unlisted("anthropic", "fixture", Protocol::AnthropicMessages, "");
        model.cost.rates.input = 3.0;
        model.cost.rates.output = 15.0;
        let rows: Vec<_> = (0..30)
            .map(|n| ReviewRow {
                id: row(n),
                source_text: "Hello %s".into(),
                translated_text: Some("안녕".into()),
                status: EntryStatus::Failed,
                errors: Vec::new(),
                revision: 0,
                reviewed: false,
                changed: false,
            })
            .collect();
        // 30 rows of 430 bytes in two requests, each with 2 KiB around its
        // rows and a 4,096-token reply: 16,996 tokens in, 8,192 out.
        let (title, message) = consent(Lang::Ko, &model, &rows);
        assert_eq!(title, "AI 검수");
        assert_eq!(
            message,
            "fixture 모델로 30줄을 검수할까요?\nanthropic/fixture · 호출 2회 · ≈ $0.1739"
        );
    }
}
