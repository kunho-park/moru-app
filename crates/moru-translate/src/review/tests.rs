use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use moru_core::glossary::{TermOrigin, TermRule};
use moru_core::lock::{self, Lock, Origin};
use moru_core::output::{self, OutputConfig};
use moru_core::world;
use serde_json::json;
use tempfile::TempDir;

use crate::job::{
    JobControl, JobOptions, JobState, LedgerCall, PauseReason, RESULT_FILE, source_digest,
};
use crate::lane::{EntryResult, TransportPolicy};
use crate::model::fallback::{ChainRole, FallbackModel, ModelSwitch, SwitchCause};
use crate::model::{BoxFuture, Reply, ScriptedModel, TranslationModel, user_fields};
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
    let answer = |link: &str| {
        let link = link.to_owned();
        ScriptedModel::new(MODEL, move |messages| {
            let entries: IndexMap<String, String> =
                serde_json::from_str(&user_fields(&messages.user)["entries"]).unwrap();
            assert_eq!(
                entries["pages[0].text"],
                "Das {{COLOR}}Netz{{RESET}} fängt [Drohnen](https://moru.gg/a)"
            );
            Reply::text(translations_answer(&IndexMap::from([(
                "pages[0].text".to_owned(),
                format!("La {{{{COLOR}}}}red{{{{RESET}}}}(nueva) atrapa [drones]({link})"),
            )])))
        })
    };
    let good = review
        .retranslate(&[id(&rows[0])], &answer("https://moru.gg/a"))
        .await
        .unwrap();
    assert_eq!(
        good.changes[0].after,
        "La $(item)red/$ (nueva) atrapa [drones](https://moru.gg/a)"
    );
    let bad = review
        .retranslate(&[id(&rows[0])], &answer("https://moru.gg/b"))
        .await
        .unwrap();
    assert!(bad.changes.is_empty());
    assert_eq!(
        bad.failures[0].errors[0],
        "markup https://moru.gg/a dropped (1x); it must appear exactly as in the source"
    );

    let reviewer = ScriptedModel::new(MODEL, |messages| {
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        assert_eq!(input["rows"][0]["status"], "failed");
        Reply::text(
            r#"[{"row":0,"category":"format","after":"La $(item)red$ atrapa [drones](https://moru.gg/b)"}]"#,
        )
    });
    let result = ai(&review, &[id(&rows[0])], alone(&reviewer)).await;
    // The suggestion kept in the job is judged the same way.
    for found in [&result, &review.ai_saved().unwrap().unwrap()] {
        let change = &found.preview.changes[0];
        assert_eq!(
            change.after,
            "La $(item)red/$ atrapa [drones](https://moru.gg/b)"
        );
        assert!(change.issues.iter().any(|issue| issue.blocking));
    }
}

/// 2.0.x saved edits without asking the file's writer. Such a row fails
/// again, so the queue reads it although a person had settled it.
#[test]
fn a_saved_edit_the_writer_refuses_is_back_in_the_queue() {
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
    assert!(review.plan_ai_review(None).is_err());
    let journal = fixture.job.dir.join("review.json");
    let saved = fs::read_to_string(&journal).unwrap();
    fs::write(
        &journal,
        saved.replace("[ayuda](https://moru.gg/hilfe)", "ayuda"),
    )
    .unwrap();
    assert_eq!(review.plan_ai_review(None).unwrap().calls().rows, 1);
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
async fn ai_reads_real_issues_once_then_checks_the_captured_revision_on_apply() {
    let rows = [
        row("menu.a", "Hallo %s", Some("Hola"), EntryStatus::Failed),
        row("menu.b", "Tür öffnen", Some("Abre"), EntryStatus::Warning),
        row(
            "menu.c",
            "Tür schließen",
            Some("Cierra"),
            EntryStatus::Warning,
        ),
        row("menu.d", "Warten", Some("Espera"), EntryStatus::Warning),
        row(
            "menu.private",
            "secret unselected text",
            None,
            EntryStatus::Pending,
        ),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows[..4].iter().map(id).collect();
    assert!(review.plan_ai_review(Some(&[id(&rows[4])])).is_err());
    let plan = review.plan_ai_review(Some(&selected)).unwrap();
    let model = ScriptedModel::new(MODEL, |messages| {
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        assert_eq!(input["rows"][0]["current"], "Hola");
        assert_eq!(input["rows"][0]["source"], "Hallo %s");
        assert_eq!(input["rows"][0]["status"], "failed");
        assert_eq!(input["source_language"], "de_de");
        assert!(!messages.user.contains("secret unselected"));
        Reply::text(
            r#"[{"row":1,"category":"style","after":null},{"row":0,"category":"format","after":"Hola %s"},{"row":2,"category":"translation","after":"Cierra"}]"#,
        )
    });
    let manual = review
        .propose_manual(&[edit(&rows[0], "Saludos %s")])
        .unwrap();
    review.commit(&manual, &[id(&rows[0])]).unwrap();
    let (result, end) = read(plan, alone(&model)).await;
    assert_eq!((end.reviewed, end.failed, end.left), (3, 1, 0));
    let requests = model.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].tools.is_none());
    assert_eq!(requests[0].max_tokens, Some(AiReviewPlan::OUTPUT_TOKENS));
    assert_eq!(result.model, MODEL);
    assert_eq!(result.findings.len(), 3);
    assert_eq!(result.findings[0].category, FindingCategory::Format);
    assert!(result.findings[0].changed);
    assert!(!result.findings[1].changed && !result.findings[2].changed);
    assert_eq!(select(&result.preview), [id(&rows[0])]);
    assert_eq!(result.preview.failures[0].id, id(&rows[3]));
    assert_eq!(result.preview.changes[0].before.as_deref(), Some("Hola"));
    assert!(matches!(
        review.commit(&result.preview, &[id(&rows[0])]),
        Err(ReviewError::Conflict { .. })
    ));
    assert_eq!(text(&review, "menu.a").as_deref(), Some("Saludos %s"));
    assert_eq!(review.batches().unwrap().len(), 1);
}

#[tokio::test]
async fn invalid_model_edits_cannot_commit_and_malformed_results_never_retry() {
    let entry = row("menu.a", "Hallo %s", Some("Hola"), EntryStatus::Failed);
    let fixture = Fixture::new(std::slice::from_ref(&entry));
    let review = Review::new(&fixture.job);
    let selected = [id(&entry)];
    for bad in [
        "not JSON",
        r#"[{"row":999,"category":"style","after":"bad"}]"#,
        r#"[{"row":0,"category":"format"}]"#,
        r#"[{"row":0,"category":"format","after":null},{"row":0,"category":"style","after":null}]"#,
    ] {
        let model = ScriptedModel::new(MODEL, move |_| Reply::text(bad));
        assert!(ai(&review, &selected, alone(&model)).await.rows.is_empty());
        assert_eq!(model.requests().len(), 1);
    }
    let model = ScriptedModel::new(MODEL, |_| {
        Reply::text(r#"[{"row":0,"category":"format","after":"Hola %d"}]"#)
    });
    let result = ai(&review, &selected, alone(&model)).await;
    assert!(result.preview.changes[0].issues.iter().any(|i| i.blocking));
    assert!(matches!(
        review.commit(&result.preview, &selected),
        Err(ReviewError::InvalidEdit { .. })
    ));
    assert!(review.batches().unwrap().is_empty());
    assert!(review.plan_ai_review(Some(&[])).is_err());
    let twice = [id(&entry), id(&entry)];
    assert!(review.plan_ai_review(Some(&twice)).is_err());
}

#[tokio::test]
async fn applying_chosen_ai_fixes_then_undoing_restores_exact_targets() {
    let rows = [
        row("menu.a", "Hallo %s", Some("Hola"), EntryStatus::Failed),
        row("menu.b", "Warten", None, EntryStatus::Failed),
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected = rows.iter().map(id).collect::<Vec<_>>();
    let model = ScriptedModel::new(MODEL, |messages| {
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        assert!(
            input["rows"][0]["issue_codes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "placeholder_count")
        );
        assert!(!messages.user.contains("original diagnostic"));
        Reply::text(
            r#"[{"row":0,"category":"format","after":"Hola %s"},{"row":1,"category":"translation","after":"Esperar"}]"#,
        )
    });
    for count in [1, 2] {
        let proposals = ai(&review, &selected, alone(&model)).await;
        assert_eq!(select(&proposals.preview), selected);
        assert_eq!(proposals.preview.changes[1].before, None);
        let batch = review
            .commit(&proposals.preview, &selected[..count])
            .unwrap();
        assert_eq!(batch.rows, count);
        assert_eq!(text(&review, "menu.a").as_deref(), Some("Hola %s"));
        assert_eq!(
            text(&review, "menu.b").as_deref(),
            (count == 2).then_some("Esperar")
        );
        review.undo(batch.id).unwrap();
        assert_eq!(text(&review, "menu.a").as_deref(), Some("Hola"));
        assert_eq!(text(&review, "menu.b"), None);
    }
}

/// One model reviews and merges, one call at a time.
fn alone(model: &dyn TranslationModel) -> ReviewModels<'_> {
    models(model, model, 1)
}

fn models<'a>(
    reviewer: &'a dyn TranslationModel,
    merger: &'a dyn TranslationModel,
    concurrency: usize,
) -> ReviewModels<'a> {
    ReviewModels {
        reviewer,
        merger,
        concurrency,
        timeout: Duration::from_secs(10),
        transport: TransportPolicy {
            backoff_base: Duration::from_millis(1),
            backoff_max: Duration::from_millis(1),
            ..TransportPolicy::default()
        },
    }
}

/// Reads the queue to its end and puts together what its runs found.
async fn read(plan: AiReviewPlan, models: ReviewModels<'_>) -> (AiReview, AiReviewEnd) {
    let found: Mutex<Vec<AiReview>> = Mutex::default();
    let end = plan
        .run(models, &JobControl::new(), &|event| {
            if let AiReviewEvent::Found { review } = event {
                found.lock().unwrap().push(review.clone());
            }
        })
        .await;
    let all = found.into_inner().unwrap().into_iter();
    let all = all.reduce(|mut all, run| {
        all.merge_model = run.merge_model.or(all.merge_model);
        all.merge_error = run.merge_error.or(all.merge_error);
        all.rows.extend(run.rows);
        all.preview.changes.extend(run.preview.changes);
        all.preview.failures.extend(run.preview.failures);
        all.findings.extend(run.findings);
        all.switches.extend(run.switches);
        all
    });
    (all.expect("a run ended"), end)
}

async fn ai(review: &Review<'_>, rows: &[RowId], models: ReviewModels<'_>) -> AiReview {
    read(review.plan_ai_review(Some(rows)).unwrap(), models)
        .await
        .0
}

/// Counts the calls in flight at once.
struct Gauge {
    model: ScriptedModel,
    now: AtomicUsize,
    peak: AtomicUsize,
}

impl Gauge {
    fn new(model: ScriptedModel) -> Self {
        Gauge {
            model,
            now: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }
}

impl TranslationModel for Gauge {
    fn id(&self) -> String {
        self.model.id()
    }

    fn complete<'a>(
        &'a self,
        request: &'a moru_llm::Request,
    ) -> BoxFuture<'a, moru_llm::AssistantMessage> {
        Box::pin(async move {
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(30)).await;
            let message = self.model.complete(request).await;
            self.now.fetch_sub(1, Ordering::SeqCst);
            message
        })
    }
}

/// 30 failed rows naming one mod: two reviewer chunks of 24 and 6.
fn blockz() -> Vec<EntryResult> {
    (0..30)
        .map(|n| {
            row(
                &format!("quest.{n:02}"),
                &format!("Better Blockz: Stufe {n}"),
                Some(&format!("Better Blockz: Nivel {n}")),
                EntryStatus::Failed,
            )
        })
        .collect()
}

/// Each chunk renders the mod's name its own way, as separate calls do.
fn review_reply(messages: &crate::prompt::Messages) -> Reply {
    let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
    let rows = input["rows"].as_array().unwrap();
    let name = if rows.len() == 24 {
        "Mejores Bloques"
    } else {
        "Bloques Mejores"
    };
    let answers: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let level = row["source"].as_str().unwrap().rsplit(' ').next().unwrap();
            json!({"row": index, "category": "terminology", "after": format!("{name}: Nivel {level}")})
        })
        .collect();
    Reply::text(serde_json::to_string(&answers).unwrap())
}

fn reviewer() -> ScriptedModel {
    ScriptedModel::new(MODEL, review_reply)
}

#[tokio::test]
async fn ai_review_reads_chunks_in_parallel_then_merges_what_they_disagree_on() {
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let reviewer = Gauge::new(reviewer());
    let merged = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&merged);
    let merger = ScriptedModel::new("anthropic/merger", move |messages| {
        calls.fetch_add(1, Ordering::SeqCst);
        assert!(messages.system.starts_with("Several reviewers"));
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        let suggestions = input["rows"].as_array().unwrap();
        // Every suggestion, from both chunks, with its source.
        assert_eq!(suggestions.len(), 30);
        assert_eq!(suggestions[29]["suggestion"], "Bloques Mejores: Nivel 29");
        assert_eq!(suggestions[29]["source"], "Better Blockz: Stufe 29");
        assert!(suggestions.iter().all(|row| row.get("current").is_none()));
        // One rendering for every row, and one suggestion dropped.
        let mut answers: Vec<_> = (24..29)
            .map(|row| json!({"row": row, "category": "terminology", "after": format!("Mejores Bloques: Nivel {row}")}))
            .collect();
        answers.push(json!({"row": 29, "category": "terminology", "after": null}));
        Reply::text(serde_json::to_string(&answers).unwrap())
    });
    let result = ai(&review, &selected, models(&reviewer, &merger, 4)).await;
    assert_eq!(reviewer.model.requests().len(), 2);
    assert_eq!(reviewer.peak.load(Ordering::SeqCst), 2);
    assert_eq!(merged.load(Ordering::SeqCst), 1);
    assert_eq!(result.model, MODEL);
    assert_eq!(result.merge_model.as_deref(), Some("anthropic/merger"));
    assert_eq!(result.merge_error, None);
    assert_eq!(result.rows, selected);
    let texts: Vec<_> = result
        .preview
        .changes
        .iter()
        .map(|change| change.after.as_str())
        .collect();
    assert_eq!(texts.len(), 29);
    assert!(
        texts
            .iter()
            .all(|text| text.starts_with("Mejores Bloques: "))
    );
    assert!(!result.findings[29].changed);
    // The merged proposals carry their rows' revision and apply like any.
    let batch = review.commit(&result.preview, &selected[..29]).unwrap();
    assert_eq!(batch.rows, 29);
    assert_eq!(
        text(&review, "quest.28").as_deref(),
        Some("Mejores Bloques: Nivel 28")
    );
}

#[tokio::test]
async fn a_local_route_reviews_one_chunk_at_a_time_and_one_chunk_needs_no_merge() {
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let reviewer = Gauge::new(reviewer());
    let merger = ScriptedModel::new("ollama/merger", |_| Reply::text("[]"));
    let models = |concurrency| models(&reviewer, &merger, concurrency);
    ai(&review, &selected, models(1)).await;
    assert_eq!(reviewer.peak.load(Ordering::SeqCst), 1);
    assert_eq!(merger.requests().len(), 1);
    // Suggestions from one call were made together: nothing to reconcile.
    let result = ai(&review, &selected[..24], models(4)).await;
    assert_eq!(merger.requests().len(), 1);
    assert_eq!(result.merge_model, None);
    assert_eq!(result.preview.changes.len(), 24);
}

#[tokio::test]
async fn a_failed_chunk_leaves_its_rows_unreviewed_and_a_failed_merge_keeps_the_suggestions() {
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let flaky = ScriptedModel::new(MODEL, |messages| {
        if messages.user.contains("quest.29") {
            Reply::error(Some(500), "Internal server error")
        } else {
            review_reply(messages)
        }
    });
    let merger = ScriptedModel::new("anthropic/merger", |_| Reply::text("not JSON"));
    let result = ai(&review, &selected, models(&flaky, &merger, 2)).await;
    // The first chunk's 24 suggestions stand; the second chunk's rows failed.
    assert_eq!(result.preview.changes.len(), 24);
    assert_eq!(result.preview.failures.len(), 6);
    assert_eq!(result.preview.failures[0].errors, ["Internal server error"]);
    // One chunk's suggestions: no merge was needed.
    assert!(merger.requests().is_empty());

    let result = ai(&review, &selected, models(&reviewer(), &merger, 2)).await;
    assert_eq!(merger.requests().len(), 1);
    assert!(
        result
            .merge_error
            .as_deref()
            .is_some_and(|error| error.starts_with("Invalid AI review response"))
    );
    assert_eq!(result.preview.changes.len(), 30);
    assert_eq!(
        result.preview.changes[29].after,
        "Bloques Mejores: Nivel 29"
    );
}

/// The 검수 model and one fallback, chained as the app chains them.
fn chained(primary: &Arc<ScriptedModel>, fallback: &Arc<ScriptedModel>) -> FallbackModel {
    FallbackModel::new(
        ChainRole::Review,
        Box::new(Arc::clone(primary)),
        vec![Box::new(Arc::clone(fallback))],
        Duration::from_secs(120),
    )
}

#[tokio::test]
async fn a_reviewer_out_of_quota_hands_the_rest_of_the_run_to_its_fallback() {
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let primary = Arc::new(ScriptedModel::new(MODEL, |_| {
        Reply::error(Some(429), "You exceeded your daily quota")
    }));
    let fallback = Arc::new(ScriptedModel::new("anthropic/fallback", review_reply));
    let reviewer = chained(&primary, &fallback);
    let result = ai(&review, &selected, alone(&reviewer)).await;
    // The first chunk's call moved; the second chunk and the merge went to
    // the fallback straight away.
    assert_eq!(primary.requests().len(), 1);
    assert_eq!(fallback.requests().len(), 3);
    assert_eq!(result.preview.changes.len(), 30);
    assert!(result.preview.failures.is_empty());
    assert_eq!(result.model, MODEL);
    assert_eq!(
        result.switches,
        [ModelSwitch {
            role: ChainRole::Review,
            from: MODEL.into(),
            to: "anthropic/fallback".into(),
            cause: SwitchCause::Quota,
        }]
    );
}

#[tokio::test]
async fn a_refused_chunk_fails_alone_and_never_moves_the_reviewer() {
    const REFUSED: &str = "Your request was flagged by moderation (content_policy_violation)";
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let primary = Arc::new(ScriptedModel::new(MODEL, |messages| {
        if messages.user.contains("quest.29") {
            Reply::error(Some(403), REFUSED)
        } else {
            review_reply(messages)
        }
    }));
    let fallback = Arc::new(ScriptedModel::new("anthropic/fallback", review_reply));
    let reviewer = chained(&primary, &fallback);
    let result = ai(&review, &selected, alone(&reviewer)).await;
    assert!(fallback.requests().is_empty());
    assert!(result.switches.is_empty());
    assert_eq!(result.preview.changes.len(), 24);
    assert_eq!(result.preview.failures.len(), 6);
    assert_eq!(result.preview.failures[0].errors, [REFUSED]);
}

#[tokio::test]
async fn a_term_decision_after_the_review_makes_its_proposals_stale() {
    let entry = row("menu.a", "Tür öffnen", Some("Abre"), EntryStatus::Failed);
    let fixture = Fixture::new(std::slice::from_ref(&entry));
    let review = Review::new(&fixture.job);
    let model = ScriptedModel::new(MODEL, |_| {
        Reply::text(r#"[{"row":0,"category":"translation","after":"Abrir la puerta"}]"#)
    });
    let result = ai(&review, &[id(&entry)], alone(&model)).await;
    let pair = LangPair::new("de_de", "es_mx");
    fixture
        .job
        .checkpoint
        .record_ledger(
            &pair,
            LedgerCall::Answer,
            &[crate::terms::LedgerEntry {
                source: "Tür".into(),
                rendering: Some("Portón".into()),
                key_scope: Vec::new(),
                origin: crate::terms::ledger::LedgerOrigin::Answer,
                version: 1,
            }],
        )
        .unwrap();
    assert!(matches!(
        review.commit(&result.preview, &[id(&entry)]),
        Err(ReviewError::Conflict { reason, .. }) if reason.contains("terms changed")
    ));
    // A review planned under the new ledger applies.
    let fresh = ai(&review, &[id(&entry)], alone(&model)).await;
    review.commit(&fresh.preview, &[id(&entry)]).unwrap();
}

/// `count` flagged rows, one of them already right.
fn flagged(count: usize) -> Vec<EntryResult> {
    let mut rows: Vec<_> = (0..count)
        .map(|n| {
            row(
                &format!("quest.{n:03}"),
                &format!("Stufe {n}"),
                Some(&format!("Nivel {n}")),
                EntryStatus::Warning,
            )
        })
        .collect();
    rows.push(row("menu.ok", "Ja", Some("Sí"), EntryStatus::Passed));
    rows
}

/// Suggests the same fix for every row it is asked about.
fn fix_all(messages: &crate::prompt::Messages) -> Reply {
    let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
    let rows = input["rows"].as_array().unwrap();
    // Nothing to reconcile in a merge.
    let answers: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.get("suggestion").is_none())
        .map(|(n, row)| {
            let after = row["current"].as_str().unwrap().replace("Nivel", "Etapa");
            json!({"row": n, "category": "terminology", "after": after})
        })
        .collect();
    Reply::text(serde_json::to_string(&answers).unwrap())
}

#[test]
fn a_queue_counts_its_reviewer_calls_and_merges_run_by_run() {
    let rows = flagged(100);
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let queue: Vec<_> = rows.iter().map(id).collect();
    let calls = review.plan_ai_review(Some(&queue)).unwrap().calls();
    // 100 flagged rows: a run of four calls and a merge, then one call.
    assert_eq!(calls.rows, 100);
    assert_eq!(calls.reviews.len(), 5);
    assert_eq!(calls.merges.len(), 1);
    assert!(
        calls
            .reviews
            .iter()
            .all(|&bytes| bytes > 0 && bytes <= 32 * 1024)
    );
    assert_eq!(review.plan_ai_review(None).unwrap().calls(), calls);
    // A row whose source changed since the desk read it is left out.
    let mut stale = queue;
    stale[0].source_digest = source_digest("Stufe 0, before");
    let calls = review.plan_ai_review(Some(&stale)).unwrap().calls();
    assert_eq!(calls.rows, 99);
}

#[tokio::test]
async fn a_queue_goes_on_past_a_failed_call_and_a_second_one_takes_only_the_rest() {
    let rows = flagged(500);
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let model = ScriptedModel::new(MODEL, |messages| {
        if messages.user.contains("quest.100") {
            Reply::text("not JSON")
        } else {
            fix_all(messages)
        }
    });
    let control = JobControl::new();
    let last = Mutex::new((0, 0));
    let events = |event: AiReviewEvent<'_>| {
        if let AiReviewEvent::Progress { done, total, .. } = event {
            *last.lock().unwrap() = (done, total);
            if done >= 200 {
                control.pause();
            }
        }
    };
    let plan = review.plan_ai_review(None).unwrap();
    let end = plan.run(models(&model, &model, 4), &control, &events).await;
    assert_eq!(end.failed, 24);
    assert!(end.stopped.is_none() && end.left > 0);
    assert_eq!(end.reviewed + end.failed + end.left, 500);
    let done = *last.lock().unwrap();
    assert_eq!(done, (end.reviewed + end.failed, 500));

    // Everything answered is there after a restart.
    let reopened = fixture.reopen();
    let review = Review::new(&reopened);
    let kept = review.ai_saved().unwrap().unwrap();
    assert_eq!(kept.rows.len(), end.reviewed);
    assert_eq!(kept.preview.changes.len(), end.reviewed);
    let rest = ScriptedModel::new(MODEL, fix_all);
    let again = review.plan_ai_review(None).unwrap();
    assert_eq!(again.calls().rows, 500 - end.reviewed);
    let end = again
        .run(models(&rest, &rest, 4), &JobControl::new(), &|_| {})
        .await;
    assert_eq!((end.failed, end.left), (0, 0));
    let sent: String = rest
        .requests()
        .iter()
        .map(|request| format!("{:?}", request.messages))
        .collect();
    assert!(kept.rows.iter().all(|id| !sent.contains(&id.key)));

    // The suggestions of both apply together, and then none is left.
    let all = review.ai_saved().unwrap().unwrap();
    let queue: Vec<_> = rows[..500].iter().map(id).collect();
    assert_eq!(review.commit(&all.preview, &queue).unwrap().rows, 500);
    assert!(review.ai_saved().unwrap().is_none());
    assert!(matches!(
        review.plan_ai_review(None),
        Err(ReviewError::InvalidSelection(_))
    ));
}

#[tokio::test]
async fn an_account_out_of_quota_ends_the_queue_and_keeps_what_was_read() {
    let rows = flagged(200);
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let calls = AtomicUsize::new(0);
    let model = ScriptedModel::new(MODEL, move |messages| {
        if calls.fetch_add(1, Ordering::SeqCst) < 6 {
            fix_all(messages)
        } else {
            Reply::error(
                Some(429),
                "You have hit your usage limit. Try again in 180 min.",
            )
        }
    });
    let (found, end) = read(review.plan_ai_review(None).unwrap(), alone(&model)).await;
    // Four chunks, their merge, one more chunk, and the refusal: no other
    // call goes out.
    assert_eq!(model.requests().len(), 7);
    let stopped = end.stopped.unwrap();
    assert_eq!(stopped.reason, PauseReason::Quota);
    assert!(stopped.resume_at_ms.is_some());
    assert_eq!((end.reviewed, end.failed, end.left), (120, 0, 80));
    assert_eq!(found.rows.len(), 120);
    assert_eq!(review.ai_saved().unwrap().unwrap().rows.len(), 120);
}

#[tokio::test]
async fn a_busy_provider_slows_the_queue_down_and_fails_no_row() {
    let rows = flagged(60);
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let calls = AtomicUsize::new(0);
    let model = ScriptedModel::new(MODEL, move |messages| {
        match calls.fetch_add(1, Ordering::SeqCst) {
            0 | 2 => Reply::error(Some(429), "Rate limit reached. Please try again in 5ms."),
            1 => Reply::error(Some(503), "overloaded, try again later"),
            _ => fix_all(messages),
        }
    });
    let (_, end) = read(review.plan_ai_review(None).unwrap(), alone(&model)).await;
    assert_eq!((end.reviewed, end.failed, end.left), (60, 0, 0));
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
            Reply::text(r#"{"translations":{"menu.a":"Abrir la puerta"}}"#)
        }
    });
    let preview = review.retranslate(&[id(&entry)], &model).await.unwrap();
    assert_eq!(preview.stopped, None);
    assert_eq!(preview.changes[0].after, "Abrir la puerta");
}

#[tokio::test]
async fn a_suggestion_goes_once_its_row_changes_or_the_person_drops_it() {
    let rows = flagged(3);
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let model = ScriptedModel::new(MODEL, fix_all);
    read(review.plan_ai_review(None).unwrap(), alone(&model)).await;
    let suggested = || {
        let saved = review.ai_saved().unwrap();
        saved.map_or(Vec::new(), |saved| select(&saved.preview))
    };
    let ids: Vec<_> = rows[..3].iter().map(id).collect();
    assert_eq!(suggested(), ids);
    let manual = review
        .propose_manual(&[edit(&rows[0], "Primera etapa")])
        .unwrap();
    review.commit(&manual, &ids[..1]).unwrap();
    assert_eq!(suggested(), ids[1..]);
    review.dismiss_ai(&ids[1..2]).unwrap();
    assert_eq!(suggested(), ids[2..]);
    // Dropped is still read: only the person's own pick asks again.
    assert!(review.plan_ai_review(None).is_err());
    assert_eq!(
        review.plan_ai_review(Some(&ids)).unwrap().calls().rows,
        2,
        "the settled row is no longer flagged"
    );
}

#[tokio::test]
async fn a_row_no_request_can_carry_fails_alone() {
    let mut rows = blockz();
    rows.truncate(3);
    rows.insert(
        2,
        row(
            "quest.long",
            &"Lange Geschichte. ".repeat(2_000),
            None,
            EntryStatus::Failed,
        ),
    );
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let plan = review.plan_ai_review(None).unwrap();
    assert_eq!(plan.calls().rows, 3);
    let (found, end) = read(plan, alone(&reviewer())).await;
    assert_eq!((end.reviewed, end.failed, end.left), (3, 1, 0));
    assert_eq!(found.preview.failures[0].id, id(&rows[2]));
    assert!(found.preview.failures[0].errors[0].contains("too large"));
}

#[tokio::test]
async fn a_run_merges_in_no_more_calls_than_its_queue_counted() {
    let rows = blockz();
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let selected: Vec<_> = rows.iter().map(id).collect();
    let counted = review.plan_ai_review(Some(&selected)).unwrap().calls();
    assert_eq!((counted.reviews.len(), counted.merges.len()), (2, 1));
    // Every suggestion is far longer than the text it replaces: by their own
    // length these 30 would fill two merge calls.
    let verbose = ScriptedModel::new(MODEL, |messages| {
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        let answers: Vec<_> = (0..input["rows"].as_array().unwrap().len())
            .map(|row| json!({"row": row, "category": "style", "after": format!("{row} {}", "Bloques mejores. ".repeat(120))}))
            .collect();
        Reply::text(serde_json::to_string(&answers).unwrap())
    });
    let merger = ScriptedModel::new("anthropic/merger", |_| Reply::text("[]"));
    let result = ai(&review, &selected, models(&verbose, &merger, 2)).await;
    assert_eq!(merger.requests().len(), counted.merges.len());
    assert_eq!(result.merge_model.as_deref(), Some("anthropic/merger"));
    assert_eq!(result.preview.changes.len(), 30);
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

/// Suggests `answers`, each for the key it names, and hands every row of the
/// request to `see`.
fn suggesting(
    answers: &'static [(&str, &str)],
    see: impl Fn(&serde_json::Value) + Send + Sync + 'static,
) -> ScriptedModel {
    ScriptedModel::new(MODEL, move |messages| {
        let input: serde_json::Value = serde_json::from_str(&messages.user).unwrap();
        let rows = input["rows"].as_array().unwrap();
        let reply = rows.iter().enumerate().map(|(index, row)| {
            see(row);
            let after = answers.iter().find(|(key, _)| row["key"] == *key);
            json!({"row": index, "category": "format", "after": after.map(|(_, text)| text)})
        });
        Reply::text(serde_json::Value::from_iter(reply).to_string())
    })
}

#[tokio::test]
async fn ai_review_hears_what_a_map_cant_take_and_gives_no_two_names_one_translation() {
    let name = |key: &str, source: &str| EntryResult {
        file: world::NAMES.to_owned(),
        errors: vec![world::Refusal::SameName.to_string()],
        ..row(key, source, Some("Llave roja"), EntryStatus::Failed)
    };
    let long = "Lee esto por favor ".repeat(6);
    let rows = [
        name("item.key", "Karminschlüssel"),
        name("item.red.compared", "Roter Schlüssel"),
        EntryResult {
            file: "level.dat!/signs/overworld".to_owned(),
            ..row("1_1_1.front", "Lies mich", Some(&long), EntryStatus::Failed)
        },
    ];
    let fixture = Fixture::new(&rows);
    let review = Review::new(&fixture.job);
    let blocked = |review: &AiReview| -> Vec<bool> {
        let changes = review.preview.changes.iter();
        changes
            .map(|change| change.issues.iter().any(|issue| issue.blocking))
            .collect()
    };

    let model = suggesting(
        &[("item.key", "Llave carmesí"), ("1_1_1.front", "Léeme")],
        |row| {
            let why = row["refused"][0].as_str().unwrap();
            let expected = match row["key"].as_str().unwrap() {
                "1_1_1.front" => "text is too long for a sign",
                _ => "another name in this map has the same translation",
            };
            assert!(why.starts_with(expected), "{why}");
        },
    );
    let first = ai(&review, &[id(&rows[0]), id(&rows[2])], alone(&model)).await;
    assert_eq!(blocked(&first), [false, false]);

    // Not applied yet, the first name is taken all the same.
    let model = suggesting(&[("item.red.compared", "Llave carmesí")], |_| {});
    let second = ai(&review, &[id(&rows[1])], alone(&model)).await;
    assert_eq!(blocked(&second), [true]);
    let saved = review.ai_saved().unwrap().unwrap();
    assert_eq!(blocked(&saved), [true, false, true]);

    // Without the one it clashed with, the other can be applied.
    review.dismiss_ai(&[id(&rows[1])]).unwrap();
    let saved = review.ai_saved().unwrap().unwrap();
    assert_eq!(blocked(&saved), [false, false]);
    review
        .commit(&saved.preview, &select(&saved.preview))
        .unwrap();
    assert_eq!(text(&review, "1_1_1.front").as_deref(), Some("Léeme"));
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
