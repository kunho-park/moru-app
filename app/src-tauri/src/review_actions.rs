//! What a person asks of a model in the review desk: a term's rows, and
//! selected rows translated again.

use moru_llm::{AssistantMessage, Client, Effort, Model, Request};
use moru_translate::budget::Metered;
use moru_translate::model::BoxFuture;
use moru_translate::model::fallback::{self, ChainRole, FallbackModel};
use moru_translate::review::{ReviewPreview, ReviewTerm, RowId};
use moru_translate::{JobControl, JobRecord, TranslationModel, TransportPolicy};
use tokio::sync::OnceCell;

use crate::models::{ApprovedClient, Role, fallbacks, plan::is_plan};
use crate::{Settings, Workbench};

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
    /// calls it, at the reasoning level `settings` gives it. Every call is
    /// held to `control`'s budget.
    pub(crate) fn lazy_chain(
        &self,
        role: ChainRole,
        models: Vec<Model>,
        settings: &Settings,
        control: &JobControl,
    ) -> FallbackModel {
        let mut members = models
            .into_iter()
            .map(|model| -> Box<dyn TranslationModel> {
                let id = format!("{}/{}", model.provider, model.id);
                let effort = settings.model_efforts.get(&id).copied();
                let lazy = Lazy {
                    wb: self.clone(),
                    bill: Client::with_http_client(
                        model.clone(),
                        None,
                        self.0.model_transport.clone(),
                    )
                    .with_default_effort(effort),
                    effort,
                    model,
                    client: OnceCell::new(),
                };
                Box::new(Metered::new(lazy, control.budget(), control.meter()))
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

/// The chain a retranslation of `job`'s rows runs on, `provider/model` with
/// its own model first: the 검수 model and its fallbacks, else the job's own
/// model and the fallbacks it started with, as the job itself runs.
pub(crate) fn retranslate_chain(settings: &Settings, job: &JobRecord) -> (ChainRole, Vec<String>) {
    match role_chain(settings, Role::ReviewModel) {
        Some(chain) => (ChainRole::Review, chain),
        None => (ChainRole::Translate, job_chain(job)),
    }
}

/// A model of a retranslation chain that connects when the chain first calls
/// it: one the run never reaches reads no key and refreshes no sign-in, and
/// one that will not connect answers unsent, so the chain passes over it.
struct Lazy {
    wb: Workbench,
    model: Model,
    effort: Option<Effort>,
    /// Prices a call before anything connects.
    bill: Client,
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
                Err(reason) => fallback::unconnected(&self.id(), reason),
            }
        })
    }

    fn ceiling_usd(&self, request: &Request) -> f64 {
        if is_plan(&self.model) {
            0.0
        } else {
            self.bill.ceiling_usd(request)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use moru_llm::Protocol;
    use moru_translate::job::{Fallback, source_digest};
    use moru_translate::model::fallback::{ModelSwitch, SwitchCause};
    use moru_translate::review::Review;
    use moru_translate::{JobDir, JobOptions, JobState};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use url::Url;

    use super::*;
    use crate::jobs::SeenPrice;
    use crate::{Environment, FolderPurpose, Shell, ToolPickKind};

    /// Nothing here asks a native question.
    struct Silent;

    impl Shell for Silent {
        fn confirm(&self, title: &str, _: &str) -> Result<bool, String> {
            panic!("asked natively: {title}")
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
    async fn a_paid_retranslation_shows_its_price_first_and_sends_nothing_without_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let wb = Workbench::new(
            root.join("data"),
            Environment::Native {
                example: root.join("example"),
            },
            Arc::new(Silent),
        )
        .unwrap();
        for (model, unpriced) in [
            ("anthropic/claude-haiku-4-5", None),
            ("dashscope/qwen-plus", Some("dashscope/qwen-plus")),
        ] {
            wb.save_settings(Settings {
                review_model: model.into(),
                ..Settings::default()
            })
            .await
            .unwrap();
            let job = flagged_job(&wb, &root.join("pack"), 1);
            let quote = wb
                .retranslate_quote("demo".into(), vec![row(0)])
                .await
                .unwrap();
            assert_eq!(quote.unpriced.as_deref(), unpriced);
            assert_eq!(quote.cap_usd.is_some(), unpriced.is_none());
            let error = wb
                .review_retranslate("demo".into(), vec![row(0)], SeenPrice::default(), |_| {
                    panic!("nothing was agreed to")
                })
                .await
                .unwrap_err();
            assert!(error.starts_with("price-unseen: "), "{error}");
            assert!(Review::new(&job).batches().unwrap().is_empty());
            std::fs::remove_dir_all(&job.dir).unwrap();
        }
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
            Arc::new(Silent),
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
            &JobControl::new(),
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
