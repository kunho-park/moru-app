use std::fs;
use std::io;
use std::path::Path;

use indexmap::IndexMap;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::lock::{self, Lock, Origin};
use moru_core::output::{self, OutputConfig};
use serde_json::json;
use tempfile::TempDir;

use crate::job::{JobOptions, JobState, RESULT_FILE, source_digest};
use crate::lane::EntryResult;
use crate::model::{Reply, ScriptedModel, user_fields};
use crate::prompt::translations_answer;

use super::*;

const LANG: &str = "assets/demo/lang/de_de.json";
const OVERRIDE: &str = "config/demo/lang/de_de.json";
const MODEL: &str = "openai/test-model";

struct Fixture {
    temp: TempDir,
    job: JobDir,
}

impl Fixture {
    fn new(entries: &[EntryResult]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path().join("pack");
        fs::create_dir(&pack).unwrap();
        let job = JobDir::create(
            &temp.path().join("jobs"),
            JobRecord {
                id: "demo".to_owned(),
                modpack: pack.to_string_lossy().into_owned(),
                source: "de_de".to_owned(),
                target: "es_mx".to_owned(),
                model: MODEL.to_owned(),
                options: JobOptions {
                    max_refine: 0,
                    ..JobOptions::default()
                },
                state: JobState::Paused,
                pause: None,
                usage: Default::default(),
                created_ms: 1,
                updated_ms: 2,
            },
        )
        .unwrap();
        let fixture = Fixture { temp, job };
        fixture.write_result(entries);
        fixture
    }

    fn write_result(&self, entries: &[EntryResult]) {
        self.job
            .write_result(&json!({ "job": self.job.record.id, "entries": entries }))
            .unwrap();
    }

    fn reopen(&self) -> JobDir {
        JobDir::open(&self.temp.path().join("jobs"), "demo").unwrap()
    }

    fn write_sources(&self, entries: &[EntryResult]) -> Vec<LaneFile> {
        let mut sources: IndexMap<&str, IndexMap<String, String>> = IndexMap::new();
        for row in entries {
            sources
                .entry(row.file.as_str())
                .or_default()
                .insert(row.key.clone(), row.source_text.clone());
        }
        sources
            .into_iter()
            .map(|(path, source)| {
                let file = Path::new(&self.job.record.modpack).join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, serde_json::to_vec(&source).unwrap()).unwrap();
                LaneFile {
                    path: path.to_owned(),
                    handler: "language".to_owned(),
                    namespace: "demo".to_owned(),
                    source,
                    existing: IndexMap::new(),
                }
            })
            .collect()
    }

    fn output_config(&self) -> OutputConfig {
        let mut config = OutputConfig::new(
            &self.job.record.modpack,
            &self.temp.path().join("out").to_string_lossy(),
        );
        config.source_locale.clone_from(&self.job.record.source);
        config.target_locale.clone_from(&self.job.record.target);
        config.model = Some(self.job.record.model.clone());
        config
    }
}

fn row(key: &str, source: &str, text: Option<&str>, status: EntryStatus) -> EntryResult {
    EntryResult {
        file: LANG.to_owned(),
        key: key.to_owned(),
        source_text: source.to_owned(),
        translated_text: text.map(str::to_owned),
        status,
        errors: match status {
            EntryStatus::Failed | EntryStatus::Warning => vec!["original diagnostic".to_owned()],
            _ => Vec::new(),
        },
    }
}

fn id(row: &EntryResult) -> RowId {
    RowId {
        file: row.file.clone(),
        key: row.key.clone(),
        source_digest: source_digest(&row.source_text),
    }
}

fn edit(row: &EntryResult, text: &str) -> ManualEdit {
    ManualEdit {
        id: id(row),
        text: text.to_owned(),
    }
}

fn select(preview: &ReviewPreview) -> Vec<RowId> {
    preview
        .changes
        .iter()
        .map(|change| change.id.clone())
        .collect()
}

fn text(review: &Review<'_>, key: &str) -> Option<String> {
    review
        .list(ReviewFilter::All)
        .unwrap()
        .into_iter()
        .find(|row| row.id.key == key)
        .unwrap()
        .translated_text
}

#[test]
fn filters_and_bulk_subset_are_durable_and_do_not_rewrite_lane_results() {
    let rows = [
        row(
            "menu.one",
            "Ein erster Bildschirm",
            Some("Pantalla antigua"),
            EntryStatus::Passed,
        ),
        row(
            "menu.two",
            "Ein zweiter Bildschirm",
            Some("Ventana antigua"),
            EntryStatus::Warning,
        ),
        row(
            "menu.three",
            "Ein dritter Bildschirm",
            Some("Salida antigua"),
            EntryStatus::Failed,
        ),
        row(
            "menu.pending",
            "Der letzte Bildschirm",
            None,
            EntryStatus::Pending,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let original = fs::read(fixture.job.dir.join(RESULT_FILE)).unwrap();
    assert_eq!(
        review.list(ReviewFilter::Failed).unwrap()[0].id,
        id(&rows[2])
    );
    assert_eq!(
        review.list(ReviewFilter::Warning).unwrap()[0].id,
        id(&rows[1])
    );
    assert_eq!(
        review.list(ReviewFilter::Pending).unwrap()[0].id,
        id(&rows[3])
    );
    let preview = review
        .propose_replace(ReviewFilter::All, "antigua", "nueva")
        .unwrap();
    assert_eq!(preview.changes.len(), 3);
    assert_eq!(
        preview.changes[0].before.as_deref(),
        Some("Pantalla antigua")
    );
    assert_eq!(preview.changes[0].after, "Pantalla nueva");
    assert_eq!(
        text(&review, "menu.one").as_deref(),
        Some("Pantalla antigua")
    );
    let serialized = serde_json::to_string(&preview).unwrap();
    let preview: ReviewPreview = serde_json::from_str(&serialized).unwrap();

    let job = fixture.reopen();
    let reopened = Review::new(&job);
    let batch = reopened
        .commit(&preview, &[id(&rows[0]), id(&rows[2])])
        .unwrap();
    assert_eq!(batch.rows, 2);
    assert_eq!(
        text(&reopened, "menu.one").as_deref(),
        Some("Pantalla nueva")
    );
    assert_eq!(
        text(&reopened, "menu.two").as_deref(),
        Some("Ventana antigua")
    );
    assert!(reopened.list(ReviewFilter::Failed).unwrap().is_empty());
    assert_eq!(text(&reopened, "menu.pending"), None);
    assert_eq!(reopened.batches().unwrap(), [batch]);
    assert_eq!(
        fs::read(fixture.job.dir.join(RESULT_FILE)).unwrap(),
        original
    );
}

#[test]
fn stale_batch_is_atomic_and_undo_advances_the_row_revision() {
    let rows = [
        row(
            "menu.one",
            "Ersten Stand öffnen",
            Some("Abrir el primero"),
            EntryStatus::Passed,
        ),
        row(
            "menu.two",
            "Zweiten Stand öffnen",
            Some("Abrir el segundo"),
            EntryStatus::Passed,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let stale = review
        .propose_replace(ReviewFilter::All, "Abrir", "Lanzar")
        .unwrap();
    let saved = review
        .propose_manual(&[edit(&rows[1], "Mostrar el segundo")])
        .unwrap();
    let other = fixture.reopen();
    let newer = Review::new(&other).commit(&saved, &select(&saved)).unwrap();

    assert!(
        matches!(review.commit(&stale, &select(&stale)), Err(ReviewError::Conflict { id: changed, .. }) if changed == id(&rows[1]))
    );
    assert_eq!(
        text(&review, "menu.one").as_deref(),
        Some("Abrir el primero")
    );
    review.undo(newer.id).unwrap();
    assert_eq!(
        text(&review, "menu.two").as_deref(),
        Some("Abrir el segundo")
    );
    assert!(matches!(
        review.commit(&stale, &select(&stale)),
        Err(ReviewError::Conflict { .. })
    ));

    // The unrelated row did not change and can still be selected independently.
    review.commit(&stale, &[id(&rows[0])]).unwrap();
    assert_eq!(
        text(&review, "menu.one").as_deref(),
        Some("Lanzar el primero")
    );
}

#[test]
fn undo_keeps_unrelated_batches_and_refuses_to_overwrite_a_later_edit() {
    let rows = [
        row(
            "menu.one",
            "Status offen",
            Some("Estado abierto"),
            EntryStatus::Passed,
        ),
        row(
            "menu.two",
            "Status leer",
            Some("Estado vacío"),
            EntryStatus::Passed,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let first = review
        .propose_manual(&[edit(&rows[0], "Sitio abierto")])
        .unwrap();
    let first = review.commit(&first, &select(&first)).unwrap();
    let unrelated = review
        .propose_manual(&[edit(&rows[1], "Sitio vacío")])
        .unwrap();
    let unrelated = review.commit(&unrelated, &select(&unrelated)).unwrap();
    let overlap = review
        .propose_manual(&[edit(&rows[0], "Sitio disponible")])
        .unwrap();
    let overlap = review.commit(&overlap, &select(&overlap)).unwrap();
    let opened = fixture.reopen();
    let review = Review::new(&opened);

    assert!(
        matches!(review.undo(first.id), Err(ReviewError::Conflict { id: changed, .. }) if changed == id(&rows[0]))
    );
    assert_eq!(
        text(&review, "menu.one").as_deref(),
        Some("Sitio disponible")
    );
    review.undo(overlap.id).unwrap();
    assert_eq!(text(&review, "menu.one").as_deref(), Some("Sitio abierto"));
    assert!(review.undo(first.id).unwrap().undone);
    assert_eq!(text(&review, "menu.one").as_deref(), Some("Estado abierto"));
    assert_eq!(text(&review, "menu.two").as_deref(), Some("Sitio vacío"));
    assert_eq!(review.batches().unwrap()[1], unrelated);
    assert!(matches!(
        review.undo(first.id),
        Err(ReviewError::AlreadyUndone(_))
    ));
}

#[test]
fn invalid_placeholders_and_per_key_terms_block_the_selected_batch() {
    let rows = [
        row(
            "menu.player",
            "Komm herein, %s",
            Some("Adelante, %s"),
            EntryStatus::Passed,
        ),
        row(
            "entity.demo.wither",
            "Wither wartet",
            None,
            EntryStatus::Pending,
        ),
        row(
            "effect.demo.wither",
            "Wither wirkt",
            None,
            EntryStatus::Failed,
        ),
    ];
    let fixture = Fixture::new(&rows);
    fixture
        .job
        .save_glossary(
            &[
                TermRule::new("Wither", "Esqueleto", TermOrigin::Manual).with_scope(["entity.*"]),
                TermRule::new("Wither", "Marchitez", TermOrigin::Manual).with_scope(["effect.*"]),
            ],
            None,
        )
        .unwrap();
    let review = Review::new(&fixture.job);
    let mut preview = review
        .propose_manual(&[
            edit(&rows[0], "Pasa, %d"),
            edit(&rows[1], "Esqueleto esperando"),
            edit(&rows[2], "Esqueleto activo"),
        ])
        .unwrap();
    assert!(
        preview.changes[0]
            .issues
            .iter()
            .any(|issue| issue.blocking && issue.code == "placeholder_literal")
    );
    assert!(
        preview.changes[1]
            .issues
            .iter()
            .all(|issue| !issue.blocking)
    );
    assert!(
        preview.changes[2]
            .issues
            .iter()
            .any(|issue| issue.blocking && issue.code == "glossary_term_mismatch")
    );
    for change in &mut preview.changes {
        change.issues.clear(); // A caller's serialization cannot bypass validation.
    }
    assert!(matches!(
        review.commit(&preview, &[id(&rows[1]), id(&rows[0])]),
        Err(ReviewError::InvalidEdit { .. })
    ));
    assert!(matches!(
        review.commit(&preview, &[id(&rows[2])]),
        Err(ReviewError::InvalidEdit { .. })
    ));
    assert!(review.batches().unwrap().is_empty());
    assert_eq!(text(&review, "entity.demo.wither"), None);
    review.commit(&preview, &[id(&rows[1])]).unwrap();
}

#[test]
fn resumed_results_conflict_instead_of_overwriting_and_can_be_recovered_by_undo() {
    let mut rows = [row("menu.row", "Offener Stand", None, EntryStatus::Pending)];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let preview = review
        .propose_manual(&[edit(&rows[0], "Estado abierto")])
        .unwrap();
    let batch = review.commit(&preview, &select(&preview)).unwrap();
    rows[0].translated_text = Some("Puesto abierto".to_owned());
    rows[0].status = EntryStatus::Passed;
    fixture.write_result(&rows);

    assert!(matches!(
        review.list(ReviewFilter::All),
        Err(ReviewError::Conflict { .. })
    ));
    review.undo(batch.id).unwrap();
    assert_eq!(text(&review, "menu.row").as_deref(), Some("Puesto abierto"));
    assert!(matches!(
        review.commit(&preview, &select(&preview)),
        Err(ReviewError::Conflict { .. })
    ));
}

#[test]
fn materialization_writes_real_pack_and_override_with_accurate_origins() {
    let mut rows = [
        row(
            "menu.first",
            "Der erste Bildschirm",
            None,
            EntryStatus::Pending,
        ),
        row(
            "menu.model",
            "Das zweite Fenster",
            Some("Segunda ventana"),
            EntryStatus::Passed,
        ),
        row(
            "menu.tm",
            "Das dritte Fenster",
            Some("Tercera ventana"),
            EntryStatus::TmHit,
        ),
        row(
            "menu.override",
            "Die letzte Option",
            Some("Opción final"),
            EntryStatus::Warning,
        ),
    ];
    rows[3].file = OVERRIDE.to_owned();
    let fixture = Fixture::new(&rows);
    let files = fixture.write_sources(&rows);
    let config = fixture.output_config();
    let review = Review::new(&fixture.job);
    let preview = review
        .propose_manual(&[
            edit(&rows[0], "Primera pantalla"),
            edit(&rows[3], "Última opción"),
        ])
        .unwrap();
    let batch = review.commit(&preview, &select(&preview)).unwrap();
    let job = fixture.reopen();
    let review = Review::new(&job);
    let generated = review.materialize(&config, &files).unwrap();
    assert!(generated.errors.is_empty(), "{:?}", generated.errors);
    assert_eq!(generated.resourcepack_files.len(), 1);
    assert_eq!(generated.override_files.len(), 1);
    let lang: serde_json::Value =
        serde_json::from_slice(&fs::read(&generated.resourcepack_files[0]).unwrap()).unwrap();
    let overrides: serde_json::Value =
        serde_json::from_slice(&fs::read(&generated.override_files[0]).unwrap()).unwrap();
    assert_eq!(lang["menu.first"], "Primera pantalla");
    assert_eq!(overrides["menu.override"], "Última opción");
    let lock_path = generated.lock_path.unwrap();
    let lock = Lock::read(Path::new(&lock_path)).unwrap();
    let resource_id = output::file_id(&config, LANG, "demo").unwrap();
    let override_id = output::file_id(&config, OVERRIDE, "demo").unwrap();
    let entries = lock.files()[&resource_id].entries();
    assert_eq!(entries["menu.first"].origin(), Origin::Review);
    assert_eq!(entries["menu.first"].model(), None);
    assert_eq!(
        entries["menu.first"].source_hash(),
        lock::hash(rows[0].source_text.as_bytes())
    );
    assert_eq!(entries["menu.model"].origin(), Origin::Model);
    assert_eq!(entries["menu.tm"].origin(), Origin::Tm);
    assert_eq!(
        lock.files()[&override_id].entries()["menu.override"].origin(),
        Origin::Review
    );

    let mut changed_scan = files.clone();
    changed_scan[0]
        .source
        .insert("menu.first".to_owned(), "Ein neuer Bildschirm".to_owned());
    assert!(matches!(
        review.materialize(&config, &changed_scan),
        Err(ReviewError::Conflict { .. })
    ));
    review.undo(batch.id).unwrap();
    review.materialize(&config, &files).unwrap();
    let lock = Lock::read(Path::new(&lock_path)).unwrap();
    assert!(
        !lock.files()[&resource_id]
            .entries()
            .contains_key("menu.first")
    );
    assert_eq!(
        lock.files()[&override_id].entries()["menu.override"].origin(),
        Origin::Model
    );
}

#[test]
fn publication_requires_completed_checked_deliverable_rows() {
    let rows = [
        row("menu.pending", "Erste Option", None, EntryStatus::Pending),
        row("menu.failed", "Zweite Option", None, EntryStatus::Failed),
        row(
            "menu.warning",
            "Letzte Option",
            Some("Última opción"),
            EntryStatus::Warning,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let files = fixture.write_sources(&rows);
    let review = Review::new(&fixture.job);
    assert!(matches!(
        review.publication_outputs(&files),
        Err(ReviewError::NotPublishable(
            "only a completed job can be published"
        ))
    ));

    let mut reopened = fixture.reopen();
    reopened.record.state = JobState::Completed;
    reopened.save().unwrap();
    assert!(matches!(
        review.publication_outputs(&files),
        Err(ReviewError::NotPublishable(
            "resolve failed or pending rows before publishing"
        ))
    ));
    assert_eq!(review.file_outputs(&files).unwrap()[0].fresh.len(), 1);

    let preview = review
        .propose_manual(&[
            edit(&rows[0], "Primera opción"),
            edit(&rows[1], "Segunda opción"),
        ])
        .unwrap();
    let batch = review.commit(&preview, &select(&preview)).unwrap();
    let outputs = review.publication_outputs(&files).unwrap();
    assert_eq!(outputs[0].fresh.len(), 3);
    assert_eq!(outputs[0].origins["menu.pending"], (Origin::Review, None));
    let mut updated = files.clone();
    updated[0]
        .source
        .insert("menu.new".into(), "Neue Option".into());
    assert!(matches!(
        review.publication_outputs(&updated),
        Err(ReviewError::NotPublishable(_))
    ));
    review.undo(batch.id).unwrap();
    assert!(matches!(
        review.publication_outputs(&files),
        Err(ReviewError::NotPublishable(_))
    ));
    assert_eq!(outputs[0].fresh["menu.pending"], "Primera opción");

    fixture.write_result(&[row(
        "menu.skip",
        "key.name",
        Some("key.name"),
        EntryStatus::Skipped,
    )]);
    let skipped = fixture.write_sources(&[row(
        "menu.skip",
        "key.name",
        Some("key.name"),
        EntryStatus::Skipped,
    )]);
    assert!(matches!(
        review.publication_outputs(&skipped),
        Err(ReviewError::NotPublishable(
            "no translated rows can be delivered"
        ))
    ));
}

#[test]
fn contention_returns_busy_and_dropping_the_file_releases_the_lock() {
    let fixture = Fixture::new(&[]);
    let review = Review::new(&fixture.job);
    let lock = lock_job(&fixture.job).unwrap();
    assert!(
        matches!(review.list(ReviewFilter::All), Err(ReviewError::Job(JobError::Io(_, error))) if error.kind() == io::ErrorKind::WouldBlock)
    );
    drop(lock);
    assert!(review.list(ReviewFilter::All).unwrap().is_empty());
}

#[tokio::test]
async fn retranslation_protects_selected_sources_and_never_fills_missing_answers() {
    let rows = [
        row(
            "menu.player",
            "Hallo, %s",
            Some("old target not in the prompt"),
            EntryStatus::Warning,
        ),
        row("menu.clock", "Uhrzeit anzeigen", None, EntryStatus::Pending),
        row(
            "menu.unselected",
            "Andere Nachricht",
            Some("Otro mensaje"),
            EntryStatus::Passed,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let model = ScriptedModel::new(MODEL, |messages| {
        let fields = user_fields(&messages.user);
        assert_eq!(fields["source_lang"], "de_de");
        assert_eq!(fields["target_lang"], "es_mx");
        assert!(!messages.user.contains("old target not in the prompt"));
        let entries: IndexMap<String, String> = serde_json::from_str(&fields["entries"]).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(!entries.contains_key("menu.unselected"));
        assert_eq!(entries["menu.player"], "Hallo, {{ARG}}");
        Reply::text(translations_answer(&IndexMap::from([
            ("menu.player".to_owned(), "Hola, {{ARG}}".to_owned()),
            ("model.invented.key".to_owned(), "no".to_owned()),
        ])))
    });
    let preview = review
        .retranslate(&[id(&rows[0]), id(&rows[1])], &model)
        .await
        .unwrap();
    assert_eq!(model.requests().len(), 1);
    assert!(model.requests()[0].tools.is_none());
    assert_eq!(preview.changes.len(), 1);
    assert_eq!(preview.changes[0].after, "Hola, %s");
    assert_eq!(preview.failures[0].id, id(&rows[1]));
    assert_eq!(
        text(&review, "menu.player").as_deref(),
        Some("old target not in the prompt")
    );
    review.commit(&preview, &select(&preview)).unwrap();
    assert_eq!(text(&review, "menu.player").as_deref(), Some("Hola, %s"));
    assert_eq!(text(&review, "menu.clock"), None);
}
