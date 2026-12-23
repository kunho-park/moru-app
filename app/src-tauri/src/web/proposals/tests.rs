use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;

use moru_core::glossary::{TermOrigin, TermRule};
use moru_translate::job::LedgerCall;
use moru_translate::terms::{LedgerEntry, LedgerOrigin};
use moru_translate::{JobOptions, JobRecord};
use moru_web_client::DesktopToken;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use url::Url;

use super::*;
use crate::web::Account;
use crate::{Environment, FolderPurpose, Settings, Shell, ToolPickKind};

/// Proposals never ask the person anything.
struct NoDialogs;

impl Shell for NoDialogs {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!("proposals pick no folder")
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        unreachable!("proposals pick no tool path")
    }

    fn confirm(&self, title: &str, _: &str) -> Result<bool, String> {
        unreachable!("proposals never ask: {title}")
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        unreachable!("proposals open no browser")
    }
}

/// What the fake moru.gg heard.
struct Heard {
    line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Heard {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

struct Fixture {
    _temp: TempDir,
    wb: Workbench,
    pack: PathBuf,
    origin: Url,
    replies: Arc<Mutex<VecDeque<(u16, Value)>>>,
    heard: mpsc::UnboundedReceiver<Heard>,
    site: Option<JoinHandle<()>>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(site) = self.site.take() {
            site.abort();
        }
    }
}

impl Fixture {
    /// A QA host whose moru.gg answers from `replies`, or one nothing
    /// listens on.
    async fn new(listening: bool) -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let pack = root.join("fixture");
        fs::create_dir(&pack).unwrap();
        fs::write(
            pack.join("manifest.json"),
            br#"{"manifestType":"minecraftModpack","name":"Fixture Pack","version":"1.2.0",
                "projectID":238222,"minecraft":{"version":"1.21.1","modLoaders":[]}}"#,
        )
        .unwrap();
        let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = Url::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
        let replies = Arc::new(Mutex::new(VecDeque::new()));
        let (sender, heard) = mpsc::unbounded_channel();
        let site = listening.then(|| tokio::spawn(serve(api, replies.clone(), sender)));
        let wb = Workbench::new(
            root.join("data"),
            Environment::Portable {
                fixture: pack.clone(),
                model_origin: None,
                web_origin: Some(origin.clone()),
            },
            Arc::new(NoDialogs),
        )
        .unwrap();
        Fixture {
            _temp: temp,
            wb,
            pack,
            origin,
            replies,
            heard,
            site,
        }
    }

    fn answer(&self, status: u16, body: Value) {
        lock(&self.replies).push_back((status, body));
    }

    fn heard(&mut self) -> Heard {
        self.heard.try_recv().expect("a request reached moru.gg")
    }

    fn silent(&mut self) {
        assert!(self.heard.try_recv().is_err(), "nothing reached moru.gg");
    }

    fn record(&self, job: &JobDir) -> Value {
        serde_json::from_slice(&fs::read(job.dir.join(FILE)).unwrap()).unwrap()
    }

    /// A finished job set to publish whose desk decided three terms; the
    /// job's glossary has moru.gg's reading of a fourth.
    fn finished_job(&self) -> JobDir {
        self.job(true)
    }

    /// A finished job, publishing or kept private.
    fn job(&self, auto_publish: bool) -> JobDir {
        let job = JobDir::create(
            &self.wb.jobs_dir(),
            JobRecord {
                id: "terms-job".into(),
                modpack: self.pack.to_str().unwrap().into(),
                source: "en_us".into(),
                target: "ko_kr".into(),
                model: "claude-code/claude-sonnet-4-6".into(),
                options: JobOptions {
                    auto_publish,
                    terms_model: Some("openai-codex/gpt-5.1".into()),
                    ..JobOptions::default()
                },
                state: JobState::Completed,
                pause: None,
                usage: Default::default(),
                created_ms: 1,
                updated_ms: 2,
            },
        )
        .unwrap();
        let entry = |source: &str, target: &str, origin| LedgerEntry {
            source: source.into(),
            rendering: Some(target.into()),
            key_scope: Vec::new(),
            note: None,
            origin,
            version: 1,
        };
        let pair = LangPair::new("en_us", "ko_kr");
        job.checkpoint
            .start(moru_translate::run::checkpoint_header(&job.record))
            .unwrap();
        job.checkpoint
            .record_ledger(
                &pair,
                LedgerCall::Curation,
                &[
                    entry("Sunken Shrine", "가라앉은 성지", LedgerOrigin::Curated),
                    entry("Gate Key", "관문 열쇠", LedgerOrigin::Curated),
                    entry("Brass Ingot", "황동 괴", LedgerOrigin::Curated),
                ],
            )
            .unwrap();
        job.checkpoint
            .record_ledger(
                &pair,
                LedgerCall::Answer,
                &[entry("Storm Hammer", "폭풍 망치", LedgerOrigin::Answer)],
            )
            .unwrap();
        job.save_glossary(
            &[
                TermRule::new("Brass Ingot", "황동 주괴", TermOrigin::Community),
                TermRule::new("Sunken Shrine", "가라앉은 성지", TermOrigin::Extracted),
            ],
            None,
        )
        .unwrap();
        let lang = "mods/create.jar!/assets/create/lang/en_us.json";
        let quests = "config/ftbquests/quests/chapters/intro.snbt";
        let rows = [
            (
                lang,
                "item.create.shrine_map",
                "Map to the Sunken Shrine",
                "침몰 신전 지도",
            ),
            (
                lang,
                "tooltip.create.shrine",
                "Found in a Sunken Shrine.",
                "가라앉은 성지에서 발견",
            ),
            (
                lang,
                "advancement.create.shrine",
                "Enter the Sunken Shrine",
                "가라앉은 성지 입장",
            ),
            (
                lang,
                "item.create.storm_hammer",
                "Storm Hammer",
                "폭풍 망치",
            ),
            (
                quests,
                "quest.intro.title",
                "Forge a Storm Hammer",
                "폭풍 망치 제작",
            ),
            (lang, "item.create.gate_key", "Gate Key", "관문 열쇠"),
            (
                lang,
                "tooltip.create.gate_key",
                "Opens with a Gate Key",
                "관문 열쇠로 열림",
            ),
            (lang, "item.create.brass_ingot", "Brass Ingot", "황동 주괴"),
            (
                lang,
                "tooltip.create.brass",
                "Brass Ingot, again",
                "황동 주괴, 다시",
            ),
            (
                quests,
                "quest.intro.brass",
                "Smelt a Brass Ingot",
                "황동 주괴 제련",
            ),
        ];
        job.write_result(&json!({
            "job": job.record.id,
            "entries": rows.iter().map(|(file, key, source, translated)| json!({
                "file": file, "key": key, "source_text": source, "translated_text": translated,
                "errors": [], "status": "passed",
            })).collect::<Vec<_>>(),
            "stats": moru_translate::Stats::default(),
        }))
        .unwrap();
        job
    }
}

/// moru.gg as proposals see it: each request gets the next reply.
async fn serve(
    api: TcpListener,
    replies: Arc<Mutex<VecDeque<(u16, Value)>>>,
    heard: mpsc::UnboundedSender<Heard>,
) {
    loop {
        let (mut stream, _) = api.accept().await.unwrap();
        let (line, headers, body) = {
            let mut reader = tokio::io::BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let mut headers = Vec::new();
            let mut length = 0;
            loop {
                let mut header = String::new();
                assert_ne!(reader.read_line(&mut header).await.unwrap(), 0);
                if header == "\r\n" {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap();
                let (name, value) = (name.trim().to_ascii_lowercase(), value.trim().to_owned());
                if name == "content-length" {
                    length = value.parse().unwrap();
                }
                headers.push((name, value));
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await.unwrap();
            (line, headers, serde_json::from_slice(&body).unwrap())
        };
        let (status, reply) = lock(&replies)
            .pop_front()
            .expect("a reply for every request");
        heard
            .send(Heard {
                line,
                headers,
                body,
            })
            .unwrap();
        let reply = reply.to_string();
        let response = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }
}

fn summary(sent: usize, accepted: usize, waiting: usize) -> Option<ProposalSummary> {
    Some(ProposalSummary {
        sent,
        accepted,
        waiting,
    })
}

fn update(sent: usize, accepted: usize, waiting: usize) -> Vec<ProposalUpdate> {
    vec![ProposalUpdate {
        id: "terms-job".into(),
        term_proposals: summary(sent, accepted, waiting),
    }]
}

#[tokio::test]
async fn a_finished_jobs_recurring_terms_wait_out_a_rate_limit_and_go_once() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    fixture.wb.propose_finished(&job).unwrap();
    // Chosen when the batch is made, so nothing shows yet.
    assert_eq!(fixture.wb.term_proposals(&job), None);

    fixture.answer(429, json!({}));
    assert_eq!(
        fixture.wb.send_term_proposals().await.unwrap(),
        update(0, 0, 2)
    );
    let first = fixture.heard();
    assert_eq!(first.line, "POST /api/glossary/proposals HTTP/1.1\r\n");
    // Signed out, the app's marker stands in for an account.
    assert_eq!(
        first.header("x-moru-client"),
        Some(format!("moru-engine/{}", crate::VERSION).as_str())
    );
    assert_eq!(first.header("authorization"), None);
    let installation = lock(&fixture.wb.0.preferences).installation_id;
    let evidence = |keys: Value, mod_id: &str| json!({"modpack_curseforge_id": 238222, "modpack_version": "1.2.0", "mod_id": mod_id, "keys": keys});
    assert_eq!(
        first.body,
        json!({
            "installation_id": installation.to_string(),
            "source_lang": "en_us",
            "target_lang": "ko_kr",
            // The term model, rewritten from its subscription route to its maker.
            "model": "openai/gpt-5.1",
            "terms": [
                {"source": "Sunken Shrine", "target": "가라앉은 성지", "origin": "model",
                    "evidence": evidence(json!(["item.create.shrine_map", "tooltip.create.shrine", "advancement.create.shrine"]), "create")},
                {"source": "Storm Hammer", "target": "폭풍 망치", "origin": "model",
                    "evidence": evidence(json!(["item.create.storm_hammer", "quest.intro.title"]), "create")},
            ],
        })
    );
    // The batch waits in the job folder for the next round.
    assert_eq!(fixture.wb.term_proposals(&job), summary(0, 0, 2));

    fixture.answer(
        200,
        json!({"accepted": 1, "results": [
            {"status": "created", "term_id": "t1", "settled": false},
            {"status": "rejected", "error": "profanity"},
        ]}),
    );
    assert_eq!(
        fixture.wb.send_term_proposals().await.unwrap(),
        update(2, 1, 0)
    );
    assert_eq!(fixture.heard().body, first.body);
    // Nothing is left: no request at all.
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();

    let record = fixture.record(&job);
    assert!(record.get("pending").is_none() && record.get("picks_due").is_none());
    assert_eq!(record["sent"][0]["accepted"], 1);
    assert_eq!(record["sent"][0]["terms"][0]["status"], "created");
    assert_eq!(record["sent"][0]["terms"][1]["error"], "profanity");
    let view = fixture.wb.view(&job, false).unwrap();
    assert_eq!(view.term_proposals, summary(2, 1, 0));
}

#[tokio::test]
async fn review_fixes_go_as_the_persons_votes_once() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    let wb = fixture.wb.clone();
    // What a committed term replacement records, without rows.
    let fix = |source: &str, target: &str, scope: &[String]| {
        wb.record_fix(&job, source, target, scope, &[]).unwrap();
        wb.term_proposals(&job)
    };
    // Another reading than moru.gg's is the person's vote; twice is one.
    assert_eq!(fix("Brass Ingot", "황동 괴", &[]), summary(0, 0, 1));
    assert_eq!(fix("brass ingot", "황동 괴", &[]), summary(0, 0, 1));
    // Coming round to moru.gg's own reading takes the vote back.
    assert_eq!(fix("Brass Ingot", "황동 주괴", &[]), None);
    // moru.gg refuses these on sight.
    assert_eq!(fix("Gear %s", "기어 %s", &[]), None);
    assert_eq!(fix("Gear", "Gear", &[]), None);
    let scope = ["item.*".to_owned()];
    assert_eq!(fix("Mana Pool", "마나 웅덩이", &scope), summary(0, 0, 1));

    *lock(&fixture.wb.0.local_account) = Some((
        Account {
            name: "Fixture".into(),
        },
        DesktopToken::new("fixture-bearer").unwrap(),
    ));
    fixture.answer(
        200,
        json!({"accepted": 1, "results": [{"status": "created"}]}),
    );
    assert_eq!(
        fixture.wb.send_term_proposals().await.unwrap(),
        update(1, 1, 0)
    );
    let heard = fixture.heard();
    assert_eq!(heard.header("authorization"), Some("Bearer fixture-bearer"));
    assert_eq!(heard.header("x-moru-client"), None);
    // The person's vote alone carries no model.
    assert_eq!(
        heard.body,
        json!({
            "installation_id": lock(&fixture.wb.0.preferences).installation_id.to_string(),
            "source_lang": "en_us",
            "target_lang": "ko_kr",
            "terms": [{"source": "Mana Pool", "target": "마나 웅덩이", "key_scope": ["item.*"],
                "origin": "review", "evidence": {"modpack_curseforge_id": 238222, "modpack_version": "1.2.0"}}],
        })
    );
    // Sent once: the same fix again goes nowhere.
    assert_eq!(fix("Mana Pool", "마나 웅덩이", &scope), summary(1, 1, 0));
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();
}

#[tokio::test]
async fn a_term_replacement_applied_in_review_is_the_persons_fix() {
    let fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    let term = ReviewTerm {
        source: "Sunken Shrine".into(),
        target: "가라앉은 성지".into(),
        key_scope: Vec::new(),
    };
    let preview = fixture
        .wb
        .review_term_replace("terms-job".into(), term.clone(), "침몰 신전".into(), None)
        .await
        .unwrap();
    assert_eq!(preview.term.as_ref(), Some(&term));
    let rows: Vec<RowId> = preview
        .changes
        .iter()
        .map(|change| change.id.clone())
        .collect();
    assert_eq!(rows.len(), 1);

    // A reading the job's glossary doesn't have can't ride on a preview.
    let mut forged = preview.clone();
    forged.term = Some(ReviewTerm {
        target: "침몰 신전".into(),
        ..term.clone()
    });
    let refused = fixture
        .wb
        .review_commit("terms-job".into(), forged, rows.clone())
        .await
        .unwrap_err();
    assert!(refused.contains("this job's glossary"), "{refused}");
    assert_eq!(fixture.wb.term_proposals(&job), None);

    fixture
        .wb
        .review_commit("terms-job".into(), preview, rows)
        .await
        .unwrap();
    assert_eq!(fixture.wb.term_proposals(&job), summary(0, 0, 1));
    assert_eq!(
        fixture.record(&job)["fixes"],
        json!([{"source": "Sunken Shrine", "target": "가라앉은 성지", "origin": "review",
            "uses": 1, "files": 1, "keys": ["item.create.shrine_map"], "mod_id": "create"}])
    );
}

#[tokio::test]
async fn a_refused_batch_is_kept_as_sent_and_an_offline_one_waits() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    fixture.wb.propose_finished(&job).unwrap();
    fixture.answer(400, json!({"error": "invalid installation_id"}));
    assert_eq!(
        fixture.wb.send_term_proposals().await.unwrap(),
        update(2, 0, 0)
    );
    fixture.heard();
    assert_eq!(fixture.record(&job)["sent"][0]["refused"], "http 400");

    let mut offline = Fixture::new(false).await;
    let job = offline.finished_job();
    offline.wb.propose_finished(&job).unwrap();
    assert_eq!(
        offline.wb.send_term_proposals().await.unwrap(),
        update(0, 0, 2)
    );
    assert_eq!(
        offline.wb.send_term_proposals().await.unwrap(),
        update(0, 0, 2)
    );
    offline.silent();
    assert!(offline.record(&job)["pending"]["terms"].is_array());
}

#[tokio::test]
async fn nothing_is_offered_or_looked_up_with_the_setting_off() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    let off = Settings {
        propose_terms: false,
        ..Settings::default()
    };
    fixture.wb.save_settings(off.clone()).await.unwrap();
    fixture.wb.propose_finished(&job).unwrap();
    assert!(!job.dir.join(FILE).exists());
    fixture
        .wb
        .record_fix(&job, "Mana Pool", "마나 웅덩이", &[], &[])
        .unwrap();
    assert_eq!(fixture.wb.term_proposals(&job), None);
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    let asked = fixture
        .wb
        .term_candidates("terms-job".into(), vec!["Sunken Shrine".into()]);
    assert_eq!(asked.await.unwrap(), []);
    fixture.silent();

    // What waited before the switch went off stays until it is on again.
    fixture.wb.save_settings(Settings::default()).await.unwrap();
    fixture.wb.propose_finished(&job).unwrap();
    fixture.wb.save_settings(off).await.unwrap();
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();
}

#[tokio::test]
async fn sharing_switched_off_and_on_again_leaves_an_earlier_jobs_terms_here() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.finished_job();
    for auto_upload in [false, true] {
        let settings = Settings {
            auto_upload,
            ..Settings::default()
        };
        fixture.wb.save_settings(settings).await.unwrap();
    }
    fixture.wb.propose_finished(&job).unwrap();
    assert!(!job.dir.join(FILE).exists());
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();
}

#[tokio::test]
async fn a_private_job_sends_nothing_until_it_is_published() {
    let mut fixture = Fixture::new(true).await;
    let job = fixture.job(false);
    fixture.wb.propose_finished(&job).unwrap();
    fixture
        .wb
        .record_fix(&job, "Mana Pool", "마나 웅덩이", &[], &[])
        .unwrap();
    assert!(!job.dir.join(FILE).exists());
    let asked = fixture
        .wb
        .term_candidates("terms-job".into(), vec!["Sunken Shrine".into()]);
    assert_eq!(asked.await.unwrap(), []);
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();

    // Published by hand later: its picks go then, once.
    let receipt = fixture
        .wb
        .validate_receipt(
            "fixture-pack".into(),
            &format!("{}ko/pack/fixture-pack", fixture.origin),
            Default::default(),
        )
        .unwrap();
    write_json(&job.dir.join("publication.json"), &receipt).unwrap();
    fixture.wb.propose_finished(&job).unwrap();
    fixture.answer(
        200,
        json!({"accepted": 2, "results": [{"status": "created"}, {"status": "voted"}]}),
    );
    assert_eq!(
        fixture.wb.send_term_proposals().await.unwrap(),
        update(2, 2, 0)
    );
    assert_eq!(fixture.heard().body["terms"].as_array().unwrap().len(), 2);
    // A new version of the same pack offers nothing again.
    fixture.wb.propose_finished(&job).unwrap();
    assert_eq!(fixture.wb.send_term_proposals().await.unwrap(), []);
    fixture.silent();

    // Its questions may now be looked up: contested groups only.
    fixture.answer(
        200,
        json!({"groups": [
            {"source": "Sunken Shrine", "key_scope": [], "state": "contested", "candidates": [
                {"target": "가라앉은 성지", "contributors": 3, "leading": true},
                {"target": "침몰 신전", "contributors": 2, "leading": false}]},
            {"source": "Storm Hammer", "key_scope": [], "state": "settled", "candidates": [
                {"target": "폭풍 망치", "contributors": 4, "leading": true}]},
        ]}),
    );
    let terms = vec!["Sunken Shrine".to_owned(), "Storm Hammer".to_owned()];
    let found = fixture
        .wb
        .term_candidates("terms-job".into(), terms.clone())
        .await
        .unwrap();
    assert_eq!(
        found
            .iter()
            .map(|group| (group.term.as_str(), group.candidates.len()))
            .collect::<Vec<_>>(),
        [("Sunken Shrine", 2)]
    );
    let heard = fixture.heard();
    assert_eq!(heard.line, "POST /api/glossary/candidates HTTP/1.1\r\n");
    assert_eq!(
        heard.body,
        json!({"source_lang": "en_us", "target_lang": "ko_kr", "sources": terms})
    );
    // Answered once per job: the same terms again ask nothing.
    let again = fixture.wb.term_candidates("terms-job".into(), terms);
    assert_eq!(again.await.unwrap(), found);
    fixture.silent();
}

#[test]
fn a_batch_near_the_size_limit_drops_evidence_keys_first() {
    let term = |n: usize| Proposal {
        source: format!("Term {n}"),
        target: format!("용어 {n}"),
        key_scope: Vec::new(),
        origin: ProposalOrigin::Model,
        uses: 3,
        files: 1,
        // Lang keys may hold any letter: three UTF-8 bytes each here.
        keys: (0..5)
            .map(|k| format!("quest.{n}.{k}.{}", "가".repeat(180)))
            .collect(),
        mod_id: Some("create".into()),
    };
    let made = Made {
        source: "en_us".into(),
        target: "ko_kr".into(),
        batch: Batch {
            made_ms: 1,
            model: Some("anthropic/claude-sonnet-4-6".into()),
            modpack_curseforge_id: None,
            modpack_version: None,
            terms: (0..200).map(term).collect(),
        },
    };
    let request = request(Uuid::nil(), &made);
    let body = serde_json::to_vec(&request).unwrap();
    assert!(body.len() <= BODY_LIMIT, "{}", body.len());
    let first = &request.terms[0];
    let evidence = first.evidence.as_ref().unwrap();
    assert!(evidence.keys.is_empty());
    assert_eq!(evidence.mod_id.as_deref(), Some("create"));
    assert_eq!(
        request.model.as_ref().map(PublicModel::as_str),
        Some("anthropic/claude-sonnet-4-6")
    );
}
