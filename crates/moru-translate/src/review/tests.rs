use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexMap;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::lock::{self, Lock, Origin};
use moru_core::output::{self, OutputConfig};
use serde_json::json;
use tempfile::TempDir;

use crate::job::{JobOptions, JobState, RESULT_FILE, source_digest};
use crate::lane::EntryResult;
use crate::model::{Reply, ScriptedModel};
use crate::prompt::{answer, asked, target_of};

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

#[test]
fn a_job_stopped_before_its_first_row_has_nothing_to_review() {
    let fixture = Fixture::new(&[]);
    fs::remove_file(fixture.job.dir.join(RESULT_FILE)).unwrap();
    let review = Review::new(&fixture.job);
    assert!(review.list(ReviewFilter::All).unwrap().is_empty());
    // An export still needs the result: missing, it fails rather than ships nothing.
    assert!(review.file_outputs(&[]).is_err());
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
        .propose_replace(ReviewFilter::All, "antigua", "nueva", None)
        .unwrap();
    assert_eq!(preview.changes.len(), 3);
    assert_eq!(
        preview.changes[0].before.as_deref(),
        Some("Pantalla antigua")
    );
    assert_eq!(preview.changes[0].after, "Pantalla nueva");
    let selected = review
        .propose_replace(ReviewFilter::All, "antigua", "nueva", Some(&[id(&rows[1])]))
        .unwrap();
    assert_eq!(select(&selected), [id(&rows[1])]);
    assert_eq!(selected.changes[0].after, "Ventana nueva");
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
        .propose_replace(ReviewFilter::All, "Abrir", "Lanzar", None)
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
fn invalid_placeholders_block_the_batch_but_per_key_terms_only_warn() {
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
    assert!(preview.changes[0].issues.iter().any(|issue| issue.blocking));
    assert!(
        preview.changes[1]
            .issues
            .iter()
            .all(|issue| !issue.blocking)
    );
    // The effect row misses its own reading, not the entity's: reported, never refused.
    let term = preview.changes[2]
        .issues
        .iter()
        .find(|issue| issue.code == "glossary_term_mismatch")
        .unwrap();
    assert!(!term.blocking && term.message.contains("Marchitez"));
    for change in &mut preview.changes {
        change.issues.clear(); // A caller's serialization cannot bypass validation.
    }
    assert!(matches!(
        review.commit(&preview, &[id(&rows[1]), id(&rows[0])]),
        Err(ReviewError::InvalidEdit { .. })
    ));
    assert!(review.batches().unwrap().is_empty());
    assert_eq!(text(&review, "entity.demo.wither"), None);
    review
        .commit(&preview, &[id(&rows[1]), id(&rows[2])])
        .unwrap();
    let effect = review
        .list(ReviewFilter::All)
        .unwrap()
        .into_iter()
        .find(|row| row.id.key == "effect.demo.wither")
        .unwrap();
    assert_eq!(effect.translated_text.as_deref(), Some("Esqueleto activo"));
    assert_eq!(effect.status, EntryStatus::Warning);
    assert!(
        effect
            .errors
            .iter()
            .any(|error| error.contains("Marchitez"))
    );
}

#[test]
fn a_missed_glossary_term_never_keeps_a_row_from_being_filled_or_unified() {
    // A bundled term flags a good fill of a failed row, and a label head is
    // unified on a row that already missed a term: both land as warnings.
    let rows = [
        row(
            "key.controls",
            "Halte [%1$s] für Steuerung",
            None,
            EntryStatus::Failed,
        ),
        row(
            "group.chisel_planks",
            "Meißel: Bambusbretter",
            Some("Meißel: tablas de bambú"),
            EntryStatus::Warning,
        ),
        row(
            "group.chisel_count",
            "Meißel: %s Blöcke",
            Some("Meißel: bloques"),
            EntryStatus::Failed,
        ),
    ];
    let fixture = Fixture::new(&rows);
    fixture
        .job
        .save_glossary(
            &[
                TermRule::new("Halte", "Mantén", TermOrigin::Manual),
                TermRule::new("Bambusbretter", "Tablones de bambú", TermOrigin::Manual),
            ],
            None,
        )
        .unwrap();
    let review = Review::new(&fixture.job);
    let preview = review
        .propose_manual(&[
            edit(&rows[0], "Pulsa [%1$s] para ver los controles"),
            edit(&rows[1], "Cincel: tablas de bambú"),
            edit(&rows[2], "Cincel: bloques"),
        ])
        .unwrap();
    for change in &preview.changes[..2] {
        assert!(
            change
                .issues
                .iter()
                .any(|issue| issue.code == "glossary_term_mismatch")
        );
        assert!(change.issues.iter().all(|issue| !issue.blocking));
    }
    // A placeholder the row already dropped still blocks.
    assert!(preview.changes[2].issues.iter().any(|issue| issue.blocking));
    assert!(matches!(
        review.commit(&preview, &[id(&rows[2])]),
        Err(ReviewError::InvalidEdit { .. })
    ));
    review.commit(&preview, &select(&preview)[..2]).unwrap();
    assert_eq!(
        text(&review, "key.controls").as_deref(),
        Some("Pulsa [%1$s] para ver los controles")
    );
    assert_eq!(
        text(&review, "group.chisel_planks").as_deref(),
        Some("Cincel: tablas de bambú")
    );
    assert_eq!(
        text(&review, "group.chisel_count").as_deref(),
        Some("Meißel: bloques")
    );
}

#[test]
fn what_a_person_wrote_holds_whatever_a_run_makes_of_the_row() {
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

    assert_eq!(text(&review, "menu.row").as_deref(), Some("Estado abierto"));
    // A change prepared over the row as it was is not one for the new row.
    assert!(matches!(
        review.commit(&preview, &select(&preview)),
        Err(ReviewError::Conflict { .. })
    ));

    // The pack says something else now: the edit waits for its own source.
    let was = rows.clone();
    rows[0].source_text = "Offener Marktstand".to_owned();
    rows[0].translated_text = Some("Puesto de mercado".to_owned());
    fixture.write_result(&rows);
    let now = review.list(ReviewFilter::All).unwrap().remove(0);
    assert_eq!(now.translated_text.as_deref(), Some("Puesto de mercado"));
    assert!(!now.reviewed);

    fixture.write_result(&was);
    assert_eq!(text(&review, "menu.row").as_deref(), Some("Estado abierto"));
    review.undo(batch.id).unwrap();
    assert_eq!(text(&review, "menu.row").as_deref(), Some("Puesto abierto"));
}

fn corrected(row: &EntryResult, text: &str) -> Edit {
    let base = BaseRow {
        source: row.source_text.clone(),
        translated: row.translated_text.clone(),
        status: row.status,
        errors: row.errors.clone(),
        rule: moru_core::output::RowRule::of(&row.file),
        text: None,
    };
    Edit {
        id: id(row),
        baseline: Baseline::of(&base),
        text: text.to_owned(),
        warnings: Vec::new(),
        category: Some(FindingCategory::Translation),
        reason: Some("dice otra cosa".to_owned()),
    }
}

#[test]
fn undoing_the_reviewers_batch_keeps_what_a_person_changed_since() {
    let mut rows = [
        row("menu.a", "Licht", Some("Ligero"), EntryStatus::Passed),
        row("menu.b", "Truhe", None, EntryStatus::Failed),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let ai = {
        let mut journal = Journal::load(&fixture.job, &fixture.job.record).unwrap();
        let edits = vec![corrected(&rows[0], "Luz"), corrected(&rows[1], "Cofre")];
        let by = storage::Reviewers {
            model: "test/reviewer".to_owned(),
            pass: "one".to_owned(),
        };
        let batch = journal.commit(edits, Some(by)).unwrap();
        assert!(journal.has_pass("one") && !journal.has_pass("two"));
        batch
    };
    assert_eq!((ai.rows, ai.by), (2, ReviewedBy::Ai));

    let listed = review.list(ReviewFilter::All).unwrap();
    assert!(listed.iter().all(|row| row.changed && !row.reviewed));
    let correction = listed[1].corrected.as_ref().unwrap();
    assert_eq!(correction.before, None);
    assert_eq!(correction.model, "test/reviewer");
    assert_eq!(correction.reason.as_deref(), Some("dice otra cosa"));

    let preview = review.propose_manual(&[edit(&rows[0], "Lámpara")]).unwrap();
    assert_eq!(preview.changes[0].before.as_deref(), Some("Luz"));
    let person = review.commit(&preview, &select(&preview)).unwrap();
    let listed = review.list(ReviewFilter::All).unwrap();
    assert!(listed[0].reviewed && listed[0].corrected.is_none());

    // The person's row stays; what nobody touched goes back.
    let undone = review.undo(ai.id).unwrap();
    assert_eq!((undone.rows, undone.undone), (1, true));
    assert_eq!(text(&review, "menu.a").as_deref(), Some("Lámpara"));
    assert_eq!(text(&review, "menu.b"), None);
    assert!(matches!(
        review.undo(ai.id),
        Err(ReviewError::AlreadyUndone(_))
    ));
    review.undo(person.id).unwrap();
    assert_eq!(text(&review, "menu.a").as_deref(), Some("Ligero"));

    // A correction corrected one translation: it goes with that.
    let mut journal = Journal::load(&fixture.job, &fixture.job.record).unwrap();
    let by = storage::Reviewers {
        model: "test/reviewer".to_owned(),
        pass: "two".to_owned(),
    };
    journal
        .commit(vec![corrected(&rows[0], "Luz")], Some(by))
        .unwrap();
    assert_eq!(text(&review, "menu.a").as_deref(), Some("Luz"));
    rows[0].translated_text = Some("Iluminación".to_owned());
    fixture.write_result(&rows);
    assert_eq!(text(&review, "menu.a").as_deref(), Some("Iluminación"));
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
    assert!(generated.left_out.is_empty(), "{:?}", generated.left_out);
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

    // A line the pack rewrote is never put against its new text; the rest goes.
    let mut changed_scan = files.clone();
    changed_scan[0]
        .source
        .insert("menu.first".to_owned(), "Ein neuer Bildschirm".to_owned());
    let (outputs, withheld) = review.file_outputs(&changed_scan).unwrap();
    assert_eq!(outputs[0].fresh.len(), 2);
    assert_eq!(
        withheld.rows,
        [WithheldRow {
            id: id(&rows[0]),
            status: EntryStatus::Failed,
            reasons: vec!["the source text changed after the translation".to_owned()],
        }]
    );
    review.materialize(&config, &changed_scan).unwrap();
    let lock = Lock::read(Path::new(&lock_path)).unwrap();
    let kept = lock.files()[&resource_id].entries();
    assert!(!kept.contains_key("menu.first") && kept.contains_key("menu.tm"));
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
fn publication_withholds_unfinished_rows_exactly_like_an_export() {
    let rows = [
        row("menu.pending", "Erste Option", None, EntryStatus::Pending),
        row("menu.failed", "Zweite Option", None, EntryStatus::Failed),
        row(
            "menu.warning",
            "Letzte Option",
            Some("Última opción"),
            EntryStatus::Warning,
        ),
        row("menu.empty", "Leere Option", Some(""), EntryStatus::Passed),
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
    let delivery = review.publication_outputs(&files).unwrap();
    let (outputs, withheld) = &delivery;
    assert_eq!(
        (withheld.failed(), withheld.pending(), withheld.count()),
        (1, 2, 3)
    );
    assert_eq!(withheld.rows[1].id, id(&rows[1]));
    assert_eq!(withheld.rows[1].reasons, ["original diagnostic"]);
    assert_eq!(
        outputs[0].fresh.keys().collect::<Vec<_>>(),
        ["menu.warning"]
    );
    assert_eq!(review.file_outputs(&files).unwrap(), delivery);

    let preview = review
        .propose_manual(&[
            edit(&rows[0], "Primera opción"),
            edit(&rows[1], "Segunda opción"),
        ])
        .unwrap();
    let batch = review.commit(&preview, &select(&preview)).unwrap();
    let (fixed, withheld) = review.publication_outputs(&files).unwrap();
    assert_eq!((withheld.failed(), withheld.pending()), (0, 1));
    assert_eq!(fixed[0].fresh.len(), 3);
    assert_eq!(fixed[0].origins["menu.pending"], (Origin::Review, None));
    assert_eq!(fixed[0].fresh["menu.pending"], "Primera opción");
    let mut updated = files.clone();
    updated[0]
        .source
        .insert("menu.new".into(), "Neue Option".into());
    assert!(matches!(
        review.publication_outputs(&updated),
        Err(ReviewError::NotPublishable(
            "source files or keys changed; translate the updated pack before publishing"
        ))
    ));
    review.undo(batch.id).unwrap();
    assert_eq!(review.publication_outputs(&files).unwrap().1.count(), 3);

    // A withheld row still belongs to the approved source. An export never
    // checks the rows it leaves out.
    let mut changed = files.clone();
    changed[0].source["menu.failed"] = "Andere Option".into();
    assert!(matches!(
        review.publication_outputs(&changed),
        Err(ReviewError::Conflict { id: stale, .. }) if stale == id(&rows[1])
    ));
    assert_eq!(review.file_outputs(&changed).unwrap(), delivery);

    let skipped = [row(
        "menu.skip",
        "key.name",
        Some("key.name"),
        EntryStatus::Skipped,
    )];
    for only in [&rows[..2], &skipped[..]] {
        fixture.write_result(only);
        let scan = fixture.write_sources(only);
        assert!(matches!(
            review.publication_outputs(&scan),
            Err(ReviewError::NothingToDeliver(_))
        ));
    }
}

#[test]
fn publication_validates_even_skipped_rows_that_produce_no_text() {
    let translated = row("menu.ok", "Fertig", Some("Listo"), EntryStatus::Passed);
    let mut skipped = row("menu.skip", "{0}", None, EntryStatus::Skipped);
    skipped.file = OVERRIDE.to_owned();
    let rows = [translated, skipped];
    let fixture = Fixture::new(&rows);
    let mut job = fixture.reopen();
    job.record.state = JobState::Completed;
    job.save().unwrap();
    let review = Review::new(&job);
    let files = fixture.write_sources(&rows);
    assert!(review.publication_outputs(&files).is_ok());

    let missing = &files[..1];
    let mut changed = files.clone();
    changed[1].source["menu.skip"] = "{1}".into();
    let mut renamed = files.clone();
    renamed[1].source.clear();
    renamed[1].source.insert("menu.other".into(), "{0}".into());
    for scan in [missing, &changed, &renamed] {
        assert!(matches!(
            review.publication_outputs(scan),
            Err(ReviewError::Conflict { id: stale, .. }) if stale == id(&rows[1])
        ));
        assert!(review.file_outputs(scan).is_ok());
    }
}

#[test]
fn a_nonportable_creator_path_stays_out_of_a_publication_and_nothing_else_does() {
    const CON: &str = "mods/demo.jar!/assets/CON/lang/de_de.json";
    let mut unsafe_row = row("menu.con", "Fertig", Some("Listo"), EntryStatus::Passed);
    let fine = row("menu.ok", "Weiter", Some("Siguiente"), EntryStatus::Passed);
    let fixture = Fixture::new(&[]);
    let mut files = fixture.write_sources(std::slice::from_ref(&fine));
    unsafe_row.file = CON.into();
    files.push(LaneFile {
        path: CON.into(),
        source: IndexMap::from([("menu.con".to_owned(), "Fertig".to_owned())]),
        ..files[0].clone()
    });
    fixture.write_result(&[fine, unsafe_row.clone()]);
    let mut job = fixture.reopen();
    job.record.state = JobState::Completed;
    job.save().unwrap();
    let review = Review::new(&job);
    let (outputs, withheld) = review.publication_outputs(&files).unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].source_path, LANG);
    assert_eq!(
        withheld.files,
        [WithheldFile {
            file: CON.to_owned(),
            reason: "the file's path is not allowed on every system".to_owned(),
            rows: 1,
        }]
    );
    // A local export writes where this system can.
    assert_eq!(review.file_outputs(&files).unwrap().0.len(), 2);

    fixture.write_result(&[unsafe_row]);
    let error = review.publication_outputs(&files[1..]).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "no translated rows can be delivered: {CON}: the file's path is not allowed on every system"
        )
    );
}

/// Many mods ship `assets/minecraft/lang/en_us.json`: an edit in one of them
/// used to stop every publication of the job.
#[test]
fn a_reviewed_row_in_a_lang_path_two_mods_share_is_delivered_with_both() {
    let shared = |jar: &str, key: &str, source: &str, text: &str| {
        let mut entry = row(key, source, Some(text), EntryStatus::Passed);
        entry.file = format!("mods/{jar}.jar!/assets/minecraft/lang/de_de.json");
        entry
    };
    let rows = [
        shared("a", "item.a", "Hammer", "Martillo"),
        shared("b", "item.b", "Zange", "Alicates"),
        shared("b", "item.b.tip", "Sehr stabil", "Muy firme"),
    ];
    let fixture = Fixture::new(&rows);
    let files: Vec<LaneFile> = [&rows[..1], &rows[1..]]
        .into_iter()
        .map(|rows| LaneFile {
            path: rows[0].file.clone(),
            handler: "language".to_owned(),
            namespace: "minecraft".to_owned(),
            source: rows
                .iter()
                .map(|row| (row.key.clone(), row.source_text.clone()))
                .collect(),
            existing: IndexMap::new(),
        })
        .collect();
    let mut job = fixture.reopen();
    job.record.state = JobState::Completed;
    job.save().unwrap();
    let review = Review::new(&job);
    let preview = review
        .propose_manual(&[edit(&rows[2], "Muy resistente")])
        .unwrap();
    review.commit(&preview, &select(&preview)).unwrap();
    let (outputs, withheld) = review.publication_outputs(&files).unwrap();
    assert!(withheld.is_empty());
    // The lock keeps one source file for each path: the reviewed one.
    assert_eq!(outputs[0].source_path, rows[1].file);
    assert_eq!(outputs[0].fresh["item.b.tip"], "Muy resistente");
    assert_eq!(outputs[1].fresh["item.a"], "Martillo");
}

const BOOK: &str = "patchouli_books/drones/de_de/entries/filter.json";
const FILTER: &str = "$(li)$(#800)'Emil'/$ (oder $(#800)\"Emil\"/$) findet $(item)Drohnen/$";

/// A finished job's guidebook page: one page for each `(source, text, status, errors)`.
fn book(
    pages: &[(&str, &str, EntryStatus, &[&str])],
) -> (Fixture, Vec<EntryResult>, Vec<LaneFile>) {
    let rows: Vec<EntryResult> = pages
        .iter()
        .enumerate()
        .map(|(at, (source, text, status, errors))| EntryResult {
            file: BOOK.to_owned(),
            key: format!("pages[{at}].text"),
            source_text: (*source).to_owned(),
            translated_text: Some((*text).to_owned()),
            status: *status,
            errors: errors.iter().map(|error| (*error).to_owned()).collect(),
        })
        .collect();
    let mut fixture = Fixture::new(&rows);
    let page = json!({"pages": pages.iter().map(|(source, ..)| json!({"text": source})).collect::<Vec<_>>()});
    let path = Path::new(&fixture.job.record.modpack).join(BOOK);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, page.to_string()).unwrap();
    fixture.job.record.state = JobState::Completed;
    fixture.job.save().unwrap();
    let files = vec![LaneFile {
        path: BOOK.to_owned(),
        handler: "patchouli".to_owned(),
        namespace: "drones".to_owned(),
        source: rows
            .iter()
            .map(|row| (row.key.clone(), row.source_text.clone()))
            .collect(),
        existing: IndexMap::new(),
    }];
    (fixture, rows, files)
}

/// Jobs finished before the review judged rows by the writer's rule.
#[test]
fn opening_an_old_job_fails_what_the_writer_refuses_and_mends_what_it_can() {
    let (fixture, rows, files) = book(&[
        // The reset's space and slash went missing: both come back.
        (
            FILTER,
            "$(li)$(#800)'Emil'/$(o $(#800)\"Emil\"/$) encuentra $(item)drones$",
            EntryStatus::Warning,
            &["Translation is much longer than source (ratio: 3.2x)"],
        ),
        // A macro is really gone.
        (
            "Das $(item)Netz/$ fängt",
            "La red atrapa",
            EntryStatus::Warning,
            &["Translation is much shorter than source (ratio: 0.1x)"],
        ),
        // Percentage points were taken for a format specifier.
        (
            "Schaden plus 0.2%",
            "0.2%p más de daño",
            EntryStatus::Failed,
            &["Extra java_format placeholders in translation"],
        ),
        // A specifier is really gone.
        (
            "Schaden %s",
            "Daño",
            EntryStatus::Failed,
            &["Placeholder count mismatch for java_format: source=1, translated=0"],
        ),
    ]);
    let review = Review::new(&fixture.job);
    let listed = review.list(ReviewFilter::All).unwrap();
    assert_eq!(
        listed.iter().map(|row| row.status).collect::<Vec<_>>(),
        [
            EntryStatus::Warning,
            EntryStatus::Failed,
            EntryStatus::Passed,
            EntryStatus::Failed,
        ]
    );
    assert_eq!(
        listed[0].translated_text.as_deref(),
        Some("$(li)$(#800)'Emil'/$ (o $(#800)\"Emil\"/$) encuentra $(item)drones/$")
    );
    assert!(!listed[0].reviewed && !listed[0].changed);
    assert_eq!(
        listed[1].errors[..2],
        [
            "markup /$ dropped (1x); it must appear exactly as in the source",
            "markup $(item) dropped (1x); it must appear exactly as in the source",
        ]
    );
    assert!(listed[2].errors.is_empty());

    for (outputs, withheld) in [
        review.file_outputs(&files).unwrap(),
        review.publication_outputs(&files).unwrap(),
    ] {
        assert_eq!(
            outputs[0].fresh.keys().collect::<Vec<_>>(),
            ["pages[0].text", "pages[2].text"]
        );
        assert!(outputs[0].fresh["pages[0].text"].contains("'Emil'/$ (o "));
        let kept: Vec<_> = withheld.rows.iter().map(|row| row.id.clone()).collect();
        assert_eq!(kept, [id(&rows[1]), id(&rows[3])]);
        assert_eq!(withheld.rows[0].reasons, listed[1].errors);
    }
}

#[test]
fn an_edit_a_replacement_or_an_approval_the_writer_refuses_is_blocked() {
    let (fixture, rows, _) = book(&[
        (
            FILTER,
            FILTER,
            EntryStatus::Warning,
            &["original diagnostic"],
        ),
        (
            "Siehe [Hilfe](https://moru.gg/hilfe)",
            "Mira la [ayuda](https://moru.gg/hilfe)",
            EntryStatus::Passed,
            &[],
        ),
    ]);
    let review = Review::new(&fixture.job);
    let blocked = |preview: &ReviewPreview| -> Vec<String> {
        preview.changes[0]
            .issues
            .iter()
            .filter(|issue| issue.blocking && issue.code == "file_format")
            .map(|issue| issue.message.clone())
            .collect()
    };
    let manual = review
        .propose_manual(&[edit(&rows[1], "Mira la [ayuda](https://moru.gg/ayuda)")])
        .unwrap();
    assert_eq!(
        blocked(&manual),
        [
            "markup https://moru.gg/hilfe dropped (1x); it must appear exactly as in the source",
            "markup https://moru.gg/ayuda added or duplicated (1x); do not invent markup",
        ]
    );
    assert!(matches!(
        review.commit(&manual, &select(&manual)),
        Err(ReviewError::InvalidEdit { .. })
    ));
    let replaced = review
        .propose_replace(ReviewFilter::All, "hilfe", "ayuda", None)
        .unwrap();
    assert_eq!(blocked(&replaced), blocked(&manual));

    // What a person types is mended like a model's answer.
    let typed = review
        .propose_manual(&[edit(
            &rows[0],
            "$(li)$(#800)'Emil'/$(o $(#800)\"Emil\"/$) encuentra $(item)drones/$",
        )])
        .unwrap();
    assert!(typed.changes[0].after.contains("'Emil'/$ (o "));
    review.commit(&typed, &select(&typed)).unwrap();
}

#[tokio::test]
async fn model_proposals_go_through_the_writers_rule() {
    let source = "Das $(item)Netz/$ fängt [Drohnen](https://moru.gg/a)";
    let (fixture, rows, _) = book(&[(
        source,
        "La red atrapa",
        EntryStatus::Warning,
        &["original diagnostic"],
    )]);
    let review = Review::new(&fixture.job);
    let linking = |link: &str| {
        let link = link.to_owned();
        ScriptedModel::new(MODEL, move |messages| {
            let rows = asked(&messages.user);
            assert_eq!(
                rows[0].text,
                "Das {{COLOR}}Netz{{RESET}} fängt [Drohnen](https://moru.gg/a)"
            );
            Reply::text(answer([(
                &rows[0].id,
                format!("La {{{{COLOR}}}}red{{{{RESET}}}}(nueva) atrapa [drones]({link})"),
            )]))
        })
    };
    let good = review
        .retranslate(&[id(&rows[0])], &linking("https://moru.gg/a"))
        .await
        .unwrap();
    assert_eq!(
        good.changes[0].after,
        "La $(item)red/$ (nueva) atrapa [drones](https://moru.gg/a)"
    );
    let bad = review
        .retranslate(&[id(&rows[0])], &linking("https://moru.gg/b"))
        .await
        .unwrap();
    assert!(bad.changes.is_empty());
    assert_eq!(
        bad.failures[0].errors[0],
        "markup https://moru.gg/a dropped (1x); it must appear exactly as in the source"
    );
}

/// 2.0.x saved edits without asking the file's writer. Such a row fails
/// again, for the person who settled it to see.
#[test]
fn a_saved_edit_the_writer_refuses_fails_again() {
    let (fixture, rows, _) = book(&[(
        "Siehe [Hilfe](https://moru.gg/hilfe)",
        "Mira la ayuda",
        EntryStatus::Warning,
        &["original diagnostic"],
    )]);
    let review = Review::new(&fixture.job);
    let mended = review
        .propose_manual(&[edit(&rows[0], "Mira la [ayuda](https://moru.gg/hilfe)")])
        .unwrap();
    review.commit(&mended, &select(&mended)).unwrap();
    assert!(review.list(ReviewFilter::Failed).unwrap().is_empty());
    let journal = fixture.job.dir.join("review.json");
    let saved = fs::read_to_string(&journal).unwrap();
    fs::write(
        &journal,
        saved.replace("[ayuda](https://moru.gg/hilfe)", "ayuda"),
    )
    .unwrap();
    let failed = review.list(ReviewFilter::Failed).unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].reviewed);
}

/// A mod that is gone, or a file that can't be opened, takes only its own
/// rows with it. An updated pack is another matter: its rows no longer match.
#[test]
fn a_source_file_that_cannot_be_read_is_left_out_of_every_delivery() {
    let mut gone = row("item.gone", "Zange", Some("Alicates"), EntryStatus::Passed);
    gone.file = "mods/gone.jar!/assets/gone/lang/de_de.json".to_owned();
    let mut unfinished = row("item.later", "Hammer", None, EntryStatus::Pending);
    unfinished.file.clone_from(&gone.file);
    let fine = row("menu.ok", "Weiter", Some("Siguiente"), EntryStatus::Passed);
    let rows = [fine, gone.clone(), unfinished];
    let fixture = Fixture::new(&rows);
    let files = fixture.write_sources(&rows[..1]);
    let mut job = fixture.reopen();
    job.record.state = JobState::Completed;
    job.save().unwrap();
    let review = Review::new(&job);
    let left_out = |reason: &str| Withheld {
        rows: Vec::new(),
        files: vec![WithheldFile {
            file: gone.file.clone(),
            reason: reason.to_owned(),
            rows: 1,
        }],
    };
    for (outputs, withheld) in [
        review.file_outputs(&files).unwrap(),
        review.publication_outputs(&files).unwrap(),
    ] {
        assert_eq!(outputs.len(), 1);
        assert_eq!(withheld, left_out("not found"));
        assert_eq!((withheld.failed(), withheld.count()), (1, 1));
    }

    let jar = Path::new(&job.record.modpack).join("mods/gone.jar");
    fs::create_dir_all(jar.parent().unwrap()).unwrap();
    fs::write(&jar, "not a zip").unwrap();
    let (_, withheld) = review.publication_outputs(&files).unwrap();
    assert_eq!(withheld.files.len(), 1);

    // The jar opens but no longer holds the file: the mod was updated.
    fs::write(&jar, moru_core::archive::write_zip(&[]).unwrap()).unwrap();
    assert!(matches!(
        review.publication_outputs(&files),
        Err(ReviewError::Conflict { .. })
    ));
    let (_, withheld) = review.file_outputs(&files).unwrap();
    assert_eq!(withheld.failed(), 1);
}

#[test]
fn readers_share_a_job_and_a_run_keeps_it_from_them() {
    let fixture = Fixture::new(&[]);
    let review = Review::new(&fixture.job);
    let reading = super::storage::read_job(&fixture.job).unwrap();
    assert!(review.list(ReviewFilter::All).unwrap().is_empty());
    // Whoever changes it waits for a read to end.
    std::thread::scope(|threads| {
        let changing = threads.spawn(|| lock_job(&fixture.job).map(drop));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!changing.is_finished());
        drop(reading);
        changing.join().unwrap().unwrap();
    });

    let run = lock_job(&fixture.job).unwrap();
    assert!(
        matches!(review.list(ReviewFilter::All), Err(ReviewError::Job(JobError::Io(_, error))) if error.kind() == io::ErrorKind::WouldBlock)
    );
    drop(run);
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
        assert!(messages.system.contains("from German into Mexican Spanish"));
        assert_eq!(target_of(messages), Some("es_mx"));
        assert!(!messages.user.contains("old target not in the prompt"));
        let rows = asked(&messages.user);
        let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(texts, ["Hallo, {{ARG}}", "Uhrzeit anzeigen"]);
        Reply::text(answer([
            (rows[0].id.as_str(), "Hola, {{ARG}}"),
            ("9", "no"),
        ]))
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

#[test]
fn term_repair_respects_job_reading_source_alias_scope_and_selected_rows() {
    let rows = [
        row(
            "entity.a",
            "Wither wartet",
            Some("Sombra espera"),
            EntryStatus::Warning,
        ),
        row(
            "entity.b",
            "Boss espera",
            Some("Sombra"),
            EntryStatus::Warning,
        ),
        row(
            "effect.a",
            "Wither wirkt",
            Some("Sombra"),
            EntryStatus::Warning,
        ),
        row(
            "entity.c",
            "Withering",
            Some("Sombra"),
            EntryStatus::Warning,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let mut boss =
        TermRule::new("Wither", "Esqueleto", TermOrigin::Manual).with_scope(["entity.*"]);
    boss.aliases.push("Boss".into());
    fixture
        .job
        .save_glossary(
            &[
                boss,
                TermRule::new("Wither", "Marchitez", TermOrigin::Manual).with_scope(["effect.*"]),
            ],
            None,
        )
        .unwrap();
    let review = Review::new(&fixture.job);
    let terms = review.terms("esque").unwrap();
    assert_eq!(terms.len(), 1);
    let term = &terms[0];
    let all = review.propose_term_replace(term, "Sombra", None).unwrap();
    assert_eq!(select(&all), [id(&rows[0]), id(&rows[1])]);
    assert_eq!(all.changes[0].before.as_deref(), Some("Sombra espera"));
    assert_eq!(all.changes[0].after, "Esqueleto espera");
    let selected = [id(&rows[1]), id(&rows[2])];
    let subset = review
        .propose_term_replace(term, "Sombra", Some(&selected))
        .unwrap();
    assert_eq!(select(&subset), [id(&rows[1])]);
    let mut stale = id(&rows[0]);
    stale.source_digest = source_digest("changed");
    assert!(matches!(
        review.propose_term_replace(term, "Sombra", Some(&[stale])),
        Err(ReviewError::Conflict { .. })
    ));
    let mut fabricated = term.clone();
    fabricated.target = "Inventado".into();
    assert!(
        review
            .propose_term_replace(&fabricated, "Sombra", None)
            .is_err()
    );
    assert!(review.batches().unwrap().is_empty());

    let batch = review.commit(&all, &[id(&rows[1])]).unwrap();
    assert_eq!(batch.rows, 1);
    assert!(matches!(
        review.commit(&all, &select(&all)),
        Err(ReviewError::Conflict { .. })
    ));
    assert_eq!(text(&review, "entity.a").as_deref(), Some("Sombra espera"));
    review.undo(batch.id).unwrap();
    let all = review.propose_term_replace(term, "Sombra", None).unwrap();
    let batch = review.commit(&all, &select(&all)).unwrap();
    assert_eq!(batch.rows, 2);
    assert_eq!(
        review
            .list(ReviewFilter::All)
            .unwrap()
            .iter()
            .filter(|r| r.changed)
            .count(),
        2
    );
    review.undo(batch.id).unwrap();
    assert!(
        review
            .list(ReviewFilter::All)
            .unwrap()
            .iter()
            .all(|r| !r.changed)
    );
}

#[test]
fn approving_existing_text_is_not_a_changed_translation() {
    let entry = row("menu.a", "Weiter", Some("Siguiente"), EntryStatus::Passed);
    let fixture = Fixture::new(std::slice::from_ref(&entry));
    let review = Review::new(&fixture.job);
    let approval = review.propose_manual(&[edit(&entry, "Siguiente")]).unwrap();
    review.commit(&approval, &[id(&entry)]).unwrap();
    let row = review.list(ReviewFilter::All).unwrap().remove(0);
    assert!(row.reviewed && !row.changed);
}

#[tokio::test]
async fn a_busy_provider_only_slows_a_retranslation_down() {
    let entry = row("menu.a", "Tür öffnen", Some("Abre"), EntryStatus::Failed);
    let fixture = Fixture::new(std::slice::from_ref(&entry));
    let review = Review::new(&fixture.job);
    let calls = AtomicUsize::new(0);
    let model = ScriptedModel::new(MODEL, move |_| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::error(Some(429), "Rate limit reached. Please try again in 5ms.")
        } else {
            Reply::text(r#"{"1":"Abrir la puerta"}"#)
        }
    });
    let preview = review.retranslate(&[id(&entry)], &model).await.unwrap();
    assert_eq!(preview.stopped, None);
    assert_eq!(preview.changes[0].after, "Abrir la puerta");
}

#[test]
fn an_edit_a_map_cant_take_beside_its_other_rows_is_blocked() {
    let name = |key: &str, source: &str, text: Option<&str>, status| EntryResult {
        file: "level.dat!/names".to_owned(),
        ..row(key, source, text, status)
    };
    let rows = [
        name("item.brot", "Brot", Some("Pan"), EntryStatus::Passed),
        name(
            "item.karminschluessel",
            "Karminschlüssel",
            Some("Llave carmesí"),
            EntryStatus::Passed,
        ),
        name("item.laib", "Laib", Some("Hogaza"), EntryStatus::Passed),
        name(
            "item.roter_schluessel.compared",
            "Roter Schlüssel",
            Some("Llave roja"),
            EntryStatus::Passed,
        ),
        name("item.tor", "Tor", Some("Llave roja"), EntryStatus::Failed),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let blocked = |preview: &ReviewPreview| -> Vec<String> {
        preview
            .changes
            .iter()
            .flat_map(|change| &change.issues)
            .filter(|issue| issue.blocking)
            .map(|issue| issue.message.clone())
            .collect()
    };
    // Nothing compares bread, so two of them may share a word; the failed row
    // keeps its source in the copy and is no rival to the red key.
    let fine = review
        .propose_manual(&[edit(&rows[2], "Pan"), edit(&rows[3], "Llave encarnada")])
        .unwrap();
    assert_eq!(blocked(&fine), [""; 0]);
    review.commit(&fine, &select(&fine)).unwrap();

    let same = review
        .propose_manual(&[edit(&rows[1], "Llave encarnada")])
        .unwrap();
    assert!(blocked(&same)[0].starts_with("another name in this map has the same translation"));
    assert!(matches!(
        review.commit(&same, &select(&same)),
        Err(ReviewError::InvalidEdit { id: refused, .. }) if refused == id(&rows[1])
    ));
    // Trading the two names is no conflict, but half of the trade is.
    let trade = review
        .propose_manual(&[
            edit(&rows[1], "Llave encarnada"),
            edit(&rows[3], "Llave carmesí"),
        ])
        .unwrap();
    assert_eq!(blocked(&trade), [""; 0]);
    let selected = select(&trade);
    assert!(review.commit(&trade, &selected[..1]).is_err());
    review.commit(&trade, &selected).unwrap();
    assert_eq!(
        text(&review, "item.karminschluessel").as_deref(),
        Some("Llave encarnada")
    );
}

#[test]
fn rows_a_map_no_longer_has_are_listed_one_by_one() {
    let line = |file: &str, key: &str| EntryResult {
        file: file.to_owned(),
        ..row(key, "Lies mich", Some("Léeme"), EntryStatus::Passed)
    };
    let rows = [
        line("level.dat!/signs/overworld", "1_1_1.front"),
        line("level.dat!/signs/the_nether", "2_1_1.front"),
    ];
    let mut fixture = Fixture::new(&rows);
    fixture.job.record.options.map = true;
    fixture.job.save().unwrap();
    let scanned = fixture.write_sources(&rows[..1]);
    let (outputs, withheld) = Review::new(&fixture.job).file_outputs(&scanned).unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(withheld.files, []);
    assert_eq!(withheld.rows.len(), 1);
    assert_eq!(withheld.rows[0].id, id(&rows[1]));
    assert_eq!(
        withheld.rows[0].reasons,
        ["the source text changed after the translation"]
    );
}
