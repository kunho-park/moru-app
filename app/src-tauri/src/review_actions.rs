use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use moru_llm::{AssistantMessage, Effort, Model, Request, Usage, cost::calculate_usage_cost};
use moru_translate::model::BoxFuture;
use moru_translate::model::fallback::{self, ChainRole, FallbackModel};
use moru_translate::review::{
    AiReview, AiReviewCalls, AiReviewPlan, Review, ReviewModels, ReviewPreview, ReviewTerm, RowId,
};
use moru_translate::{JobOptions, JobRecord, TranslationModel, TransportPolicy};
use serde::Serialize;
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::models::{ApprovedClient, Role, fallbacks, is_local_provider, plan::is_plan, rated};
use crate::prompts::{Lang, count, price, unpriced, usd};
use crate::{Settings, Workbench, blocking, detail, lock, signin};

/// The instructions, style notes and JSON around one request's rows.
const REQUEST_OVERHEAD: u64 = 2 * 1024;
/// One review or merge call, from the request to its last word.
const CALL_TIMEOUT: Duration = Duration::from_secs(180);

/// Sent once the person approves a review queue. The rest of the queue
/// passes it back and goes without asking.
#[derive(Serialize)]
pub struct AiReviewApproval {
    approval: Uuid,
}

/// A job's approved review queue: these rows, each sent once, to the paid
/// models its question named. Kept in memory only, so a restart asks again.
struct Approval {
    token: Uuid,
    /// `provider/model` of each paid model the question named.
    models: HashSet<String>,
    rows: HashSet<RowId>,
}

#[derive(Default)]
pub(crate) struct ReviewApprovals(Mutex<HashMap<String, Approval>>);

impl ReviewApprovals {
    /// Whether `token` is the job's approval, of `rows` and of every one of
    /// the paid `models`.
    fn covers<'a>(
        &self,
        job: &str,
        token: Uuid,
        mut models: impl Iterator<Item = &'a String>,
        rows: &[RowId],
    ) -> bool {
        lock(&self.0).get(job).is_some_and(|approval| {
            approval.token == token
                && models.all(|model| approval.models.contains(model))
                && rows.iter().all(|row| approval.rows.contains(row))
        })
    }

    /// A new queue replaces the job's earlier approval.
    fn grant(&self, job: &str, models: HashSet<String>, rows: HashSet<RowId>) -> Uuid {
        let token = Uuid::new_v4();
        lock(&self.0).insert(
            job.to_owned(),
            Approval {
                token,
                models,
                rows,
            },
        );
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

    /// One run of a review queue: `queue` is what is left of it, in the
    /// order its runs take the rows, and `rows` its start, the first of
    /// which one run takes; `approval` the token an earlier run of the queue
    /// returned. The result names the rows the run reviewed.
    pub async fn review_ai(
        &self,
        id: String,
        rows: Vec<RowId>,
        queue: Vec<RowId>,
        approval: Option<Uuid>,
        emit: impl Fn(AiReviewApproval) + Send + Sync,
    ) -> Result<AiReview, String> {
        let _lease = self.lease(&id, None)?;
        // The approval counts the queue's runs from its start; this run is
        // the first of them.
        if !queue.starts_with(&rows) {
            return Err("The rows are not the start of the review queue.".into());
        }
        let this = self.clone();
        let (job, selected) = (id.clone(), rows.clone());
        let (plan, record) = blocking(move || {
            let job = this.open_job(&job)?;
            if this.is_mock(&job) {
                return Err("A scripted test job cannot send review rows to a live model.".into());
            }
            let plan = Review::new(&job)
                .plan_ai_review(&selected)
                .map_err(detail)?;
            Ok((plan, job.record))
        })
        .await?;
        // The run's chains as the settings have them now, each model at its
        // reasoning level then; a change reaches the next run.
        let settings = self.settings();
        let [reviewer, merger] = review_chains(&settings, &record);
        let same = reviewer == merger;
        let reviewer = self.resolve_chain(&reviewer)?;
        // The reviewer's own chain merges unless 검수 정리 has one.
        let merger = if same {
            None
        } else {
            Some(self.resolve_chain(&merger)?)
        };
        let merges = plan.may_merge();
        let chains = [&reviewer[..], merger.as_deref().unwrap_or(&reviewer)];
        self.approve_queue(&id, chains, merges, &rows, queue, approval, &emit)
            .await?;
        let paid = chains
            .into_iter()
            .flatten()
            .any(|model| !is_local_provider(&model.provider));
        // A local model's chain is local too.
        let concurrency = if is_local_provider(&reviewer[0].provider) {
            1
        } else {
            settings
                .translation
                .max_concurrent
                .unwrap_or(JobOptions::default().max_concurrent)
        };
        // No credential access, OAuth refresh or provider request before the
        // person has approved this queue, its count and destination models:
        // each model connects when its chain first calls it.
        let reviewer = self.lazy_chain(ChainRole::Review, reviewer, &settings);
        // A run of one chunk never calls the merge model: it gets no chain.
        let merger = merger
            .filter(|_| merges)
            .map(|merger| self.lazy_chain(ChainRole::ReviewMerge, merger, &settings));
        let review = plan
            .run(ReviewModels {
                reviewer: &reviewer,
                merger: merger
                    .as_ref()
                    .map_or(&reviewer as &dyn TranslationModel, |merger| merger),
                concurrency,
                timeout: CALL_TIMEOUT,
            })
            .await?;
        if paid {
            self.0.review_approvals.sent(&id, &review.rows);
        }
        Ok(review)
    }

    /// Paid models ask once per review queue, with the whole queue's calls
    /// and every model of the chains it calls; later runs carry the token
    /// that approval returned. A new queue, a paid model the question did
    /// not name, or a restart asks again. Only a paid model the queue calls
    /// asks: local chains never do, nor a paid merge chain behind a local
    /// reviewer while the queue needs no merge. `merges`: this run may call
    /// the merge chain.
    #[allow(clippy::too_many_arguments)]
    async fn approve_queue(
        &self,
        job: &str,
        [reviewer, merger]: [&[Model]; 2],
        merges: bool,
        rows: &[RowId],
        queue: Vec<RowId>,
        token: Option<Uuid>,
        emit: &(impl Fn(AiReviewApproval) + Sync),
    ) -> Result<(), String> {
        let paid = |chain: &[Model]| -> Vec<String> {
            chain
                .iter()
                .filter(|model| !is_local_provider(&model.provider))
                .map(|model| format!("{}/{}", model.provider, model.id))
                .collect()
        };
        let (mut named, merge) = (paid(reviewer), paid(merger));
        if named.is_empty() && merge.is_empty() {
            return Ok(());
        }
        let approvals = &self.0.review_approvals;
        // What this run may call: the reviewer's chain, and the merge chain
        // when it merges.
        let needed = named.iter().chain(if merges { &merge[..] } else { &[] });
        if token.is_some_and(|token| approvals.covers(job, token, needed, rows)) {
            return Ok(());
        }
        let this = self.clone();
        let id = job.to_owned();
        // In the order the window sends the queue: the order its runs take it.
        let (queue, calls) = blocking(move || {
            let job = this.open_job(&id)?;
            let calls = Review::new(&job).ai_review_calls(&queue).map_err(detail)?;
            Ok((queue, calls))
        })
        .await?;
        if named.is_empty() && calls.merges.is_empty() {
            return Ok(());
        }
        let (title, message) = consent(
            Lang::of(&self.settings().ui_locale),
            [reviewer, merger],
            &calls,
        );
        self.approve(title, message).await?;
        // The question names the merge chain only when the queue merges.
        if !calls.merges.is_empty() {
            named.extend(merge);
        }
        let token = approvals.grant(
            job,
            named.into_iter().collect(),
            queue.into_iter().collect(),
        );
        emit(AiReviewApproval { approval: token });
        Ok(())
    }

    /// A chain's models, its own first: that one must resolve, and a
    /// fallback that left the catalog is no stand-in.
    pub(crate) fn resolve_chain(&self, chain: &[String]) -> Result<Vec<Model>, String> {
        let (model, fallbacks) = chain.split_first().expect("a chain has its model");
        let mut models = vec![self.resolve_model(model)?];
        models.extend(
            fallbacks
                .iter()
                .filter_map(|id| self.resolve_model(id).ok()),
        );
        Ok(models)
    }

    /// `models` as `role`'s chain, each connecting when the chain first
    /// calls it, at the reasoning level `settings` gives it.
    pub(crate) fn lazy_chain(
        &self,
        role: ChainRole,
        models: Vec<Model>,
        settings: &Settings,
    ) -> FallbackModel {
        let mut members = models
            .into_iter()
            .map(|model| -> Box<dyn TranslationModel> {
                let id = format!("{}/{}", model.provider, model.id);
                Box::new(Lazy {
                    wb: self.clone(),
                    effort: settings.model_efforts.get(&id).copied(),
                    model,
                    client: OnceCell::new(),
                })
            });
        let model = members.next().expect("a chain has its model");
        FallbackModel::new(
            role,
            model,
            members.collect(),
            TransportPolicy::default().capacity_give_up,
        )
    }
}

/// A role's model and its fallbacks, `provider/model`, when it has a model.
fn role_chain(settings: &Settings, role: Role) -> Option<Vec<String>> {
    let model = role.model(settings);
    (!model.is_empty()).then(|| {
        std::iter::once(model)
            .chain(fallbacks(settings, role).iter().map(String::as_str))
            .map(str::to_owned)
            .collect()
    })
}

/// A job's own model and the fallbacks it froze when it started.
fn job_chain(job: &JobRecord) -> Vec<String> {
    std::iter::once(&job.model)
        .chain(job.options.fallbacks.iter().map(|fallback| &fallback.model))
        .cloned()
        .collect()
}

/// The run's chains, `provider/model`, each chain's own model first. The
/// reviewer's: the 검수 model and its fallbacks, else the translation
/// model and its, else the job's own model and the fallbacks it started
/// with. The merger's: the 검수 정리 model and its fallbacks, else the
/// reviewer's.
fn review_chains(settings: &Settings, job: &JobRecord) -> [Vec<String>; 2] {
    let reviewer = role_chain(settings, Role::ReviewModel)
        .or_else(|| role_chain(settings, Role::TranslateModel))
        .unwrap_or_else(|| job_chain(job));
    let merger = role_chain(settings, Role::ReviewMergeModel).unwrap_or_else(|| reviewer.clone());
    [reviewer, merger]
}

/// The chain a retranslation of `job`'s rows runs on, `provider/model` with
/// its own model first: the 검수 model and its fallbacks, else the job's own
/// model and the fallbacks it started with, as the job itself runs.
pub(crate) fn retranslate_chain(settings: &Settings, job: &JobRecord) -> (ChainRole, Vec<String>) {
    match role_chain(settings, Role::ReviewModel) {
        Some(chain) => (ChainRole::Review, chain),
        None => (ChainRole::Translate, job_chain(job)),
    }
}

/// A model of a review or retranslation chain that connects when the chain
/// first calls it: one the run never reaches reads no key and refreshes no
/// sign-in, and one that will not connect answers unsent, so the chain
/// passes over it. Neither run holds a budget, so it only answers calls.
struct Lazy {
    wb: Workbench,
    model: Model,
    effort: Option<Effort>,
    client: OnceCell<Result<ApprovedClient, String>>,
}

impl TranslationModel for Lazy {
    fn id(&self) -> String {
        format!("{}/{}", self.model.provider, self.model.id)
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        Box::pin(async move {
            let client = self
                .client
                .get_or_init(|| {
                    self.wb
                        .connect_model_with_effort(self.model.clone(), self.effort)
                })
                .await;
            match client {
                Ok(client) => client.complete(request).await,
                Err(reason) => fallback::unconnected(&self.id(), signin::plain(reason)),
            }
        })
    }
}

/// The approval of a review queue: its rows, then each chain's calls and
/// their cost with every reply priced at its token cap, an upper estimate
/// at the dearest of the chain's models, since any of them may take every
/// call. Each fallback follows its chain's line with its price, as on a
/// job's start question.
fn consent(
    lang: Lang,
    [reviewer, merger]: [&[Model]; 2],
    calls: &AiReviewCalls,
) -> (&'static str, String) {
    let title = lang.pick(["AI 검수", "AI review", "AI 校正", "AI 校对"]);
    let (name, rows) = (&reviewer[0].name, count(calls.rows));
    let question = match lang {
        Lang::Ko => format!("{name} 모델로 {rows}줄을 검수할까요?"),
        Lang::En => format!("Review {rows} lines with {name}?"),
        Lang::Ja => format!("{name} で {rows} 行を校正しますか？"),
        Lang::Zh => format!("使用 {name} 校对 {rows} 行吗？"),
    };
    let line = |chain: &[Model], requests: &[u64], overhead: u64, output: u64| {
        let n = count(requests.len());
        let calls = match lang {
            Lang::Ko => format!("호출 {n}회"),
            Lang::En => format!("{n} requests"),
            Lang::Ja => format!("リクエスト {n} 回"),
            Lang::Zh => format!("请求 {n} 次"),
        };
        let total = |model: &Model| -> f64 {
            requests
                .iter()
                .map(|&bytes| {
                    let mut usage = Usage {
                        input: bytes + overhead,
                        output,
                        ..Usage::default()
                    };
                    calculate_usage_cost(&model.cost, &mut usage, None).total
                })
                .sum()
        };
        let listed = |model: &&Model| !is_plan(model) && rated(model);
        // A paid model without list prices leaves the most unknown.
        let cost = if chain
            .iter()
            .any(|model| !is_local_provider(&model.provider) && !is_plan(model) && !rated(model))
        {
            unpriced(lang).to_owned()
        } else if let Some(most) = chain.iter().filter(listed).map(total).reduce(f64::max) {
            format!("≈ {}", usd(most))
        } else {
            price(lang, &chain[0])
        };
        format!("{}/{} · {calls} · {cost}", chain[0].provider, chain[0].id)
    };
    // Each after its chain's line, as a job's start question names them.
    let stand_ins = |label: &str, chain: &[Model]| -> String {
        chain[1..]
            .iter()
            .map(|model| {
                format!(
                    "\n{label} {}/{} · {}",
                    model.provider,
                    model.id,
                    price(lang, model)
                )
            })
            .collect()
    };
    let mut message = format!(
        "{question}\n{}",
        line(reviewer, &calls.reviews, 0, AiReviewPlan::OUTPUT_TOKENS)
    );
    message.push_str(&stand_ins(
        lang.pick(["대체", "Fallback", "代替", "备用"]),
        reviewer,
    ));
    if !calls.merges.is_empty() {
        let label = lang.pick(["검수 정리", "Merge reviews", "確認の統合", "合并审校"]);
        message.push_str(&format!(
            "\n{label} {}",
            line(
                merger,
                &calls.merges,
                REQUEST_OVERHEAD,
                AiReviewPlan::MERGE_OUTPUT_TOKENS
            )
        ));
        message.push_str(&stand_ins(
            lang.pick([
                "검수 정리 대체",
                "Merge reviews fallback",
                "確認の統合の代替",
                "合并审校备用",
            ]),
            merger,
        ));
    }
    (title, message)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use moru_llm::Protocol;
    use moru_translate::job::{Fallback, source_digest};
    use moru_translate::model::fallback::{ModelSwitch, SwitchCause};
    use moru_translate::{JobDir, JobOptions, JobRecord, JobState};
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

    /// Answers one model request the way Ollama does: `content` is the
    /// reply's text, or the error any other status than 200 comes with.
    /// Returns the request body.
    async fn answer_once(listener: &TcpListener, status: u16, content: &str) -> String {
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
        let (kind, reply) = if status == 200 {
            let reply = json!({"model": "reviewer", "message": {"role": "assistant", "content": content}, "done": true, "done_reason": "stop"});
            ("application/x-ndjson", format!("{reply}\n"))
        } else {
            ("application/json", json!({ "error": content }).to_string())
        };
        let response = format!(
            "HTTP/1.1 {status} Reply\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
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
        // A run is the start of its queue, the part the approval counts first.
        let error = wb
            .review_ai(
                "demo".into(),
                vec![row(1)],
                vec![row(0), row(1)],
                None,
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(error, "The rows are not the start of the review queue.");
        let (review, request) = tokio::join!(
            wb.review_ai(
                "demo".into(),
                vec![row(1)],
                vec![row(1), row(0)],
                None,
                |event| { lock(&approvals).push(event.approval) }
            ),
            answer_once(
                &listener,
                200,
                r#"[{"row":0,"category":"style","after":null}]"#
            ),
        );
        let review = review.unwrap();
        assert_eq!(review.findings.len(), 1);
        assert!(request.contains("menu.01") && !request.contains("menu.00"));
        assert_eq!(shell.asked(), 0);
        assert!(lock(&approvals).is_empty());
    }

    /// A chain of one model.
    fn one(model: &Model) -> &[Model] {
        std::slice::from_ref(model)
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
        let whole = || queue.clone();
        let tokens = Mutex::new(Vec::new());
        let emit = |event: AiReviewApproval| lock(&tokens).push(event.approval);
        let last = || *lock(&tokens).last().unwrap();
        let plus = wb.resolve_model("dashscope/qwen-plus").unwrap();
        let plus = one(&plus);

        // The first request asks once, with the whole queue's numbers: two
        // reviewer calls in one run, and the merge after them.
        wb.approve_queue("demo", [plus, plus], true, &queue, whole(), None, &emit)
            .await
            .unwrap();
        assert_eq!(
            lock(&shell.asked)[0].1,
            "Review 30 lines with qwen-plus?\ndashscope/qwen-plus · 2 requests · Price unknown\nMerge reviews dashscope/qwen-plus · 1 requests · Price unknown"
        );
        // The rest of the queue goes on the token without asking.
        wb.approve_queue(
            "demo",
            [plus, plus],
            false,
            &queue[24..],
            whole(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (1, 1));
        // The approval covers each row once.
        wb.0.review_approvals.sent("demo", &queue[..24]);
        wb.approve_queue(
            "demo",
            [plus, plus],
            false,
            &queue[..1],
            whole(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(shell.asked(), 2);
        // A new queue asks again.
        wb.approve_queue(
            "demo",
            [plus, plus],
            false,
            &queue[..1],
            whole(),
            None,
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(shell.asked(), 3);
        // So does another model, even with the queue's token, a merge
        // model included.
        let max = wb.resolve_model("dashscope/qwen-max").unwrap();
        let max = one(&max);
        wb.approve_queue(
            "demo",
            [plus, max],
            true,
            &queue,
            whole(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(shell.asked(), 4);
        assert!(
            lock(&shell.asked)[3]
                .1
                .ends_with("Merge reviews dashscope/qwen-max · 1 requests · Price unknown")
        );
        // A restart forgets every approval.
        let restarted = native(&root, shell.clone());
        restarted
            .approve_queue(
                "demo",
                [plus, max],
                true,
                &queue,
                whole(),
                Some(last()),
                &emit,
            )
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (5, 5));
        // Local models never ask; a paid merge model behind a local reviewer
        // asks when the queue needs a merge, and only then.
        let local = Model::unlisted("lm-studio", "reviewer", Protocol::OpenAiCompletions, "");
        let local = one(&local);
        restarted
            .approve_queue("demo", [local, local], true, &queue, whole(), None, &emit)
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (5, 5));
        restarted
            .approve_queue(
                "demo",
                [local, max],
                false,
                &queue[..1],
                queue[..3].to_vec(),
                None,
                &emit,
            )
            .await
            .unwrap();
        assert_eq!((shell.asked(), lock(&tokens).len()), (5, 5));
        restarted
            .approve_queue(
                "demo",
                [local, max],
                false,
                &queue[..1],
                whole(),
                None,
                &emit,
            )
            .await
            .unwrap();
        assert_eq!(shell.asked(), 6);
        assert!(
            lock(&shell.asked)[5]
                .1
                .contains("lm-studio/reviewer · 2 requests · Local · $0")
        );
    }

    #[tokio::test]
    async fn a_paid_model_the_question_did_not_name_asks_again() {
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
        // Between two halves of 20, a line no request can carry: two runs
        // of one call each, and no merge.
        let job = flagged_job(&wb, &root.join("pack"), 40);
        let huge = "Once upon a time. ".repeat(2_000);
        let mut entries: Vec<Value> = (0..40).map(|n| json!({"file":"demo.json","key":row(n).key,"source_text":"Hello %s","translated_text":"안녕","status":"failed","errors":["Missing argument"]})).collect();
        entries.insert(
            20,
            json!({"file":"demo.json","key":"menu.huge","source_text":huge,"translated_text":"옛날 옛적에","status":"failed","errors":[]}),
        );
        job.write_result(&json!({"job":"demo","entries":entries}))
            .unwrap();
        let mut queue: Vec<_> = (0..40).map(row).collect();
        queue.insert(
            20,
            RowId {
                key: "menu.huge".into(),
                source_digest: source_digest(&huge),
                ..row(0)
            },
        );
        let tokens = Mutex::new(Vec::new());
        let emit = |event: AiReviewApproval| lock(&tokens).push(event.approval);
        let last = || *lock(&tokens).last().unwrap();
        let [plus, max, turbo] = ["qwen-plus", "qwen-max", "qwen-turbo"]
            .map(|id| wb.resolve_model(&format!("dashscope/{id}")).unwrap());
        let (plus, turbo) = (one(&plus), one(&turbo));
        wb.approve_queue(
            "demo",
            [plus, turbo],
            false,
            &queue[..20],
            queue.clone(),
            None,
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(
            lock(&shell.asked)[0].1,
            "Review 41 lines with qwen-plus?\ndashscope/qwen-plus · 2 requests · Price unknown"
        );
        // The reviewer's chain gained a fallback since: that answer does not
        // cover it, and the next question names it with its price.
        let chain = [plus[0].clone(), max];
        wb.approve_queue(
            "demo",
            [&chain, turbo],
            false,
            &queue[..20],
            queue.clone(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(
            lock(&shell.asked)[1].1,
            "Review 41 lines with qwen-plus?\ndashscope/qwen-plus · 2 requests · Price unknown\nFallback dashscope/qwen-max · Price unknown"
        );
        // Named, it goes on the token.
        wb.approve_queue(
            "demo",
            [&chain, turbo],
            false,
            &queue[..20],
            queue.clone(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(shell.asked(), 2);
        // With the long line fixed, the 40 make one run that merges: the
        // merge model no question named asks first.
        queue.remove(20);
        wb.approve_queue(
            "demo",
            [&chain, turbo],
            true,
            &queue,
            queue.clone(),
            Some(last()),
            &emit,
        )
        .await
        .unwrap();
        assert_eq!(shell.asked(), 3);
        assert!(
            lock(&shell.asked)[2]
                .1
                .ends_with("\nMerge reviews dashscope/qwen-turbo · 1 requests · Price unknown")
        );
    }

    #[tokio::test]
    async fn the_question_names_the_fallbacks_the_settings_give() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shell = Prompts::new(false);
        let wb = native(&root, shell.clone());
        let mut settings = Settings {
            ui_locale: "en".into(),
            review_model: "dashscope/qwen-plus".into(),
            ..Settings::default()
        };
        settings
            .fallbacks
            .insert(Role::ReviewModel, vec!["dashscope/qwen-max".into()]);
        wb.save_settings(settings).await.unwrap();
        flagged_job(&wb, &root.join("pack"), 1);
        let error = wb
            .review_ai("demo".into(), vec![row(0)], vec![row(0)], None, |_| {})
            .await
            .unwrap_err();
        assert_eq!(error, "Cancelled by the user.");
        assert_eq!(
            lock(&shell.asked)[0].1,
            "Review 1 lines with qwen-plus?\ndashscope/qwen-plus · 1 requests · Price unknown\nFallback dashscope/qwen-max · Price unknown"
        );
    }

    #[tokio::test]
    async fn a_retranslation_question_names_each_fallback_with_its_price() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shell = Prompts::new(false);
        let wb = native(&root, shell.clone());
        let mut settings = Settings {
            ui_locale: "en".into(),
            review_model: "dashscope/qwen-plus".into(),
            ..Settings::default()
        };
        settings
            .fallbacks
            .insert(Role::ReviewModel, vec!["dashscope/qwen-max".into()]);
        wb.save_settings(settings).await.unwrap();
        let job = flagged_job(&wb, &root.join("pack"), 1);
        // Declined, nothing is sent and no model connects.
        let error = wb
            .review_retranslate("demo".into(), vec![row(0)], |_| {})
            .await
            .unwrap_err();
        assert_eq!(error, "Cancelled by the user.");
        assert_eq!(
            *lock(&shell.asked),
            [(
                "Retranslate lines".to_owned(),
                "Retranslate 1 lines with qwen-plus?\ndashscope/qwen-plus · Price unknown\nFallback dashscope/qwen-max · Price unknown"
                    .to_owned()
            )]
        );
        assert!(Review::new(&job).batches().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_reviewer_out_of_quota_hands_the_run_to_its_fallback() {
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
        let mut settings = Settings {
            review_model: "ollama/reviewer".into(),
            ..Settings::default()
        };
        settings
            .fallbacks
            .insert(Role::ReviewModel, vec!["ollama/standby".into()]);
        wb.save_settings(settings).await.unwrap();
        flagged_job(&wb, &pack, 1);
        let (review, (refused, answered)) = tokio::join!(
            wb.review_ai("demo".into(), vec![row(0)], vec![row(0)], None, |_| {}),
            async {
                let refused = answer_once(&listener, 402, "insufficient credit").await;
                let answered = answer_once(
                    &listener,
                    200,
                    r#"[{"row":0,"category":"style","after":"안녕 %s"}]"#,
                )
                .await;
                (refused, answered)
            },
        );
        let review = review.unwrap();
        assert!(refused.contains("\"reviewer\"") && answered.contains("\"standby\""));
        assert_eq!(review.model, "ollama/reviewer");
        assert_eq!(review.preview.changes[0].after, "안녕 %s");
        assert_eq!(
            review.switches,
            [ModelSwitch {
                role: ChainRole::Review,
                from: "ollama/reviewer".into(),
                to: "ollama/standby".into(),
                cause: SwitchCause::Quota,
            }]
        );
        assert_eq!(shell.asked(), 0);
    }

    #[tokio::test]
    async fn a_chain_passes_over_a_model_that_will_not_connect() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let wb = Workbench::new(
            root.join("data"),
            Environment::Portable {
                fixture: root.join("pack"),
                model_origin: Some(origin),
                web_origin: None,
            },
            Prompts::new(false),
        )
        .unwrap();
        // The QA host reads no provider key: this one cannot connect here.
        let keyless = Model::unlisted(
            "anthropic",
            "fixture",
            Protocol::AnthropicMessages,
            "https://api.anthropic.com",
        );
        let standby = wb.resolve_model("ollama/standby").unwrap();
        let chain = wb.lazy_chain(
            ChainRole::Review,
            vec![keyless, standby],
            &Settings::default(),
        );
        let messages = moru_translate::prompt::Messages {
            system: "Review.".into(),
            user: "[]".into(),
        };
        let request = moru_translate::model::request(&chain.id(), &messages, "demo");
        let (answer, _) = tokio::join!(chain.complete(&request), answer_once(&listener, 200, "[]"));
        assert_eq!(answer.text(), "[]");
        assert_eq!(
            chain.take_switches(),
            [ModelSwitch {
                role: ChainRole::Review,
                from: "anthropic/fixture".into(),
                to: "ollama/standby".into(),
                cause: SwitchCause::Unconnected,
            }]
        );
    }

    #[tokio::test]
    async fn a_queue_is_counted_in_the_order_it_is_sent() {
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
        let job = flagged_job(&wb, &root.join("pack"), 24);
        // Listed first: a row whose answer alone fills a reviewer call.
        let source = "Once upon a time. ".repeat(200);
        let mut entries = vec![
            json!({"file":"demo.json","key":"menu.long","source_text":source,"translated_text":"옛날 옛적에. ".repeat(500),"status":"failed","errors":[]}),
        ];
        entries.extend((0..24).map(|n| json!({"file":"demo.json","key":row(n).key,"source_text":"Hello %s","translated_text":"안녕","status":"failed","errors":["Missing argument"]})));
        job.write_result(&json!({"job":"demo","entries":entries}))
            .unwrap();
        let long = RowId {
            key: "menu.long".into(),
            source_digest: source_digest(&source),
            ..row(0)
        };
        // The window sends it between the others, so it splits their chunk.
        let mut queue: Vec<_> = (0..24).map(row).collect();
        queue.insert(12, long);
        let plus = wb.resolve_model("dashscope/qwen-plus").unwrap();
        let ignore = |_: AiReviewApproval| {};
        wb.approve_queue(
            "demo",
            [one(&plus), one(&plus)],
            true,
            &queue,
            queue.clone(),
            None,
            &ignore,
        )
        .await
        .unwrap();
        assert_eq!(
            lock(&shell.asked)[0].1,
            "Review 25 lines with qwen-plus?\ndashscope/qwen-plus · 3 requests · Price unknown\nMerge reviews dashscope/qwen-plus · 1 requests · Price unknown"
        );
    }

    #[test]
    fn a_queue_is_priced_at_every_reply_cap() {
        let mut model = Model::unlisted("anthropic", "fixture", Protocol::AnthropicMessages, "");
        model.cost.rates.input = 3.0;
        model.cost.rates.output = 15.0;
        let calls = AiReviewCalls {
            rows: 30,
            reviews: vec![10_000, 5_000],
            merges: vec![3_000],
        };
        // Reviews: 15,000 tokens in and two 4,096-token replies. The merge:
        // 3,000 plus 2 KiB around them in, an 8,192-token reply.
        let (title, message) = consent(Lang::Ko, [one(&model), one(&model)], &calls);
        assert_eq!(title, "AI 검수");
        assert_eq!(
            message,
            "fixture 모델로 30줄을 검수할까요?\nanthropic/fixture · 호출 2회 · ≈ $0.1679\n검수 정리 anthropic/fixture · 호출 1회 · ≈ $0.138"
        );
        // One run's calls need no merge.
        let one_run = AiReviewCalls {
            rows: 3,
            reviews: vec![2_000],
            merges: Vec::new(),
        };
        assert!(
            !consent(Lang::En, [one(&model), one(&model)], &one_run)
                .1
                .contains("Merge")
        );
    }

    #[test]
    fn a_chain_is_priced_at_its_dearest_model_and_names_each_fallback() {
        let priced = |provider: &str, id: &str, input: f64, output: f64| {
            let mut model = Model::unlisted(provider, id, Protocol::AnthropicMessages, "");
            model.cost.rates.input = input;
            model.cost.rates.output = output;
            model
        };
        let reviewer = [
            priced("anthropic", "fixture", 3.0, 15.0),
            priced("openai", "dearer", 5.0, 25.0),
        ];
        // A model without list prices leaves its chain's most unknown.
        let merger = [
            priced("anthropic", "fixture", 3.0, 15.0),
            priced("google", "unpriced", 0.0, 0.0),
        ];
        let calls = AiReviewCalls {
            rows: 30,
            reviews: vec![10_000, 5_000],
            merges: vec![3_000],
        };
        // At the dearer model: 15,000 tokens in, two 4,096-token replies.
        assert_eq!(
            consent(Lang::En, [&reviewer, &merger], &calls).1,
            "Review 30 lines with fixture?\nanthropic/fixture · 2 requests · ≈ $0.2798\nFallback openai/dearer · $5 in · $25 out per 1M tokens\nMerge reviews anthropic/fixture · 1 requests · Price unknown\nMerge reviews fallback google/unpriced · Price unknown"
        );
    }

    /// A job on `model` that froze `fallbacks` when it started.
    fn record(model: &str, fallbacks: &[&str]) -> JobRecord {
        JobRecord {
            id: "demo".into(),
            modpack: "pack".into(),
            source: "en_us".into(),
            target: "ko_kr".into(),
            model: model.into(),
            options: JobOptions {
                fallbacks: fallbacks
                    .iter()
                    .map(|id| Fallback {
                        model: (*id).into(),
                        effort: None,
                    })
                    .collect(),
                ..JobOptions::default()
            },
            state: JobState::Completed,
            pause: None,
            usage: Default::default(),
            created_ms: 1,
            updated_ms: 2,
        }
    }

    #[test]
    fn the_chains_follow_the_roles_and_the_merger_defaults_to_the_reviewers() {
        let job = record("ollama/job", &["ollama/standby"]);
        let mut settings = Settings {
            translate_model: "deepseek/deepseek-v4-flash".into(),
            ..Settings::default()
        };
        settings
            .fallbacks
            .insert(Role::TranslateModel, vec!["openai/gpt-6-luna".into()]);
        // The translation model reviews with its chain.
        let [reviewer, merger] = review_chains(&settings, &job);
        assert_eq!(
            reviewer,
            ["deepseek/deepseek-v4-flash", "openai/gpt-6-luna"]
        );
        assert_eq!(merger, reviewer);
        settings.review_model = "anthropic/claude-haiku-5-5".into();
        settings
            .fallbacks
            .insert(Role::ReviewModel, vec!["google/gemini-2.5-flash".into()]);
        settings.review_merge_model = "anthropic/claude-sonnet-5-5".into();
        let [reviewer, merger] = review_chains(&settings, &job);
        assert_eq!(
            reviewer,
            ["anthropic/claude-haiku-5-5", "google/gemini-2.5-flash"]
        );
        assert_eq!(merger, ["anthropic/claude-sonnet-5-5"]);
        settings
            .fallbacks
            .insert(Role::ReviewMergeModel, vec!["openai/gpt-6.1-terra".into()]);
        assert_eq!(
            review_chains(&settings, &job)[1],
            ["anthropic/claude-sonnet-5-5", "openai/gpt-6.1-terra"]
        );
        // With no model set, the job's own reviews and merges with the
        // fallbacks it started with.
        assert_eq!(
            review_chains(&Settings::default(), &job),
            [
                ["ollama/job", "ollama/standby"],
                ["ollama/job", "ollama/standby"]
            ]
        );
    }

    #[test]
    fn a_retranslation_runs_on_the_review_chain_else_on_the_jobs_own() {
        let job = record("ollama/job", &["ollama/standby"]);
        let mut settings = Settings {
            translate_model: "deepseek/deepseek-v4-flash".into(),
            ..Settings::default()
        };
        // The job's own model and the fallbacks it started with, not what
        // the translation role has now.
        let (role, chain) = retranslate_chain(&settings, &job);
        assert_eq!(role, ChainRole::Translate);
        assert_eq!(chain, ["ollama/job", "ollama/standby"]);
        settings.review_model = "anthropic/claude-haiku-5-5".into();
        settings
            .fallbacks
            .insert(Role::ReviewModel, vec!["openai/gpt-6-luna".into()]);
        let (role, chain) = retranslate_chain(&settings, &job);
        assert_eq!(role, ChainRole::Review);
        assert_eq!(chain, ["anthropic/claude-haiku-5-5", "openai/gpt-6-luna"]);
    }
}
