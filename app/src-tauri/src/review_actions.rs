use std::time::Duration;

use moru_llm::{Model, Usage, cost::calculate_usage_cost};
use moru_translate::review::{AiReview, AiReviewPlan, Review, ReviewPreview, ReviewTerm, RowId};

use crate::{Workbench, blocking, detail, models};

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

    pub async fn review_ai(&self, id: String, rows: Vec<RowId>) -> Result<AiReview, String> {
        let _lease = self.lease(&id, None)?;
        let this = self.clone();
        let count = rows.len();
        let (plan, original_model) = blocking(move || {
            let job = this.open_job(&id)?;
            if this.is_mock(&job) {
                return Err("A scripted test job cannot send review rows to a live model.".into());
            }
            let plan = Review::new(&job).plan_ai_review(&rows).map_err(detail)?;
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
        let (title, message) = consent(&settings.ui_locale, &model, count, plan.prompt_bytes());
        self.approve(title, message).await?;
        // No credential access, OAuth refresh or provider request before the
        // user has approved this exact prompt, count and destination model.
        let model = self.connect_model(model).await?;
        tokio::time::timeout(Duration::from_secs(180), plan.run(&model))
            .await
            .map_err(|_| "AI review timed out. The provider may count the request.".to_owned())?
    }
}

fn consent(locale: &str, model: &Model, count: usize, bytes: usize) -> (&'static str, String) {
    let (title, scope, plan, local, unknown, estimate) = match locale {
        "en" => (
            "AI review",
            format!(
                "Flagged rows: {count} · 1 request · preview only\nSends the source, current translation and matching glossary terms."
            ),
            "Uses the connected ChatGPT plan or credits.",
            "Local model server; upstream charges may apply.",
            "API price unavailable; charges may apply.",
            "Conservative estimate, not a cap",
        ),
        "ja" => (
            "AI 校正",
            format!(
                "要確認 {count} 行 · 1 リクエスト · プレビューのみ\n原文・現在の訳文・該当する用語を送信します。"
            ),
            "接続中の ChatGPT プランまたはクレジットを使用します。",
            "ローカルサーバーの接続先によっては料金が発生します。",
            "API 料金は不明です。課金される場合があります。",
            "余裕を見た見積もり（上限ではありません）",
        ),
        "zh-CN" => (
            "AI 校对",
            format!("{count} 行待校对 · 1 次请求 · 仅预览\n发送原文、当前译文及匹配的术语。"),
            "使用已连接的 ChatGPT 套餐或额度。",
            "本地服务器的上游服务可能收费。",
            "API 价格未知，可能收费。",
            "保守估算，并非费用上限",
        ),
        _ => (
            "AI 검수",
            format!(
                "검수할 {count}줄 · 요청 1회 · 미리보기\n원문과 현재 번역, 해당하는 용어를 보내요."
            ),
            "연결한 ChatGPT 요금제의 사용량이나 크레딧을 써요.",
            "내 컴퓨터의 모델 서버예요. 연결된 API에 따라 요금이 생길 수 있어요.",
            "API 단가를 확인할 수 없어요. 요금이 생길 수 있어요.",
            "여유 있게 잡은 예상 비용 · 상한 아님",
        ),
    };
    let billing = if models::is_chatgpt(model) {
        plan.to_owned()
    } else if models::is_local_provider(&model.provider) {
        local.to_owned()
    } else if models::rated(model) {
        // One input token per UTF-8 byte plus framing; reserve the full reply.
        // Actual tokenization, provider pricing and caching may differ.
        let mut usage = Usage {
            input: bytes as u64 + 128,
            output: AiReviewPlan::OUTPUT_TOKENS,
            ..Usage::default()
        };
        let cost = calculate_usage_cost(&model.cost, &mut usage, None).total;
        format!("{estimate}: ${cost:.4}")
    } else {
        unknown.to_owned()
    };
    (
        title,
        format!("{}/{}\n{scope}\n{billing}", model.provider, model.id),
    )
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, net::TcpListener, path::PathBuf, sync::Arc};

    use moru_translate::{JobDir, JobOptions, JobRecord, JobState, job::source_digest};
    use serde_json::json;
    use url::Url;

    use super::*;
    use crate::{Environment, FolderPurpose, Settings, Shell, ToolPickKind};

    struct Decline;

    impl Shell for Decline {
        fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
            assert_eq!(title, "AI review");
            assert!(message.contains("ollama/reviewer"));
            assert!(message.contains("Flagged rows: 1 · 1 request"));
            Ok(false)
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

    #[tokio::test]
    async fn declining_the_selected_model_sends_no_rows_and_writes_no_review() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("pack");
        std::fs::create_dir(&source).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let wb = Workbench::new(
            temp.path().join("data"),
            Environment::Portable {
                fixture: source.clone(),
                model_origin: Some(
                    Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap(),
                ),
                web_origin: None,
            },
            Arc::new(Decline),
        )
        .unwrap();
        wb.save_settings(Settings {
            ui_locale: "en".into(),
            review_model: "ollama/reviewer".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
        let job = JobDir::create(
            &wb.jobs_dir(),
            JobRecord {
                id: "demo".into(),
                modpack: source.to_string_lossy().into_owned(),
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
        job.write_result(&json!({"job":"demo","entries":[{"file":"demo.json","key":"menu.a","source_text":"Hello %s","translated_text":"안녕","status":"failed","errors":["Missing argument"]}]})).unwrap();
        let row = RowId {
            file: "demo.json".into(),
            key: "menu.a".into(),
            source_digest: source_digest("Hello %s"),
        };
        let error = wb.review_ai("demo".into(), vec![row]).await.unwrap_err();
        assert_eq!(error, "Cancelled by the user.");
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert!(Review::new(&job).batches().unwrap().is_empty());
    }
}
