//! What a job leaves out: what the scan says about it, and that no run,
//! review or export of the job touches it until it is put back.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use moru_core::archive::{NewMember, write_zip};
use moru_core::scanner::{ScanResult, Scanner};
use moru_translate::job::{JobDir, JobRecord, JobState, now_ms};
use moru_translate::model::{echo, messages_of};
use moru_translate::prompt::{Messages, answer, asked};
use moru_translate::review::{ManualEdit, Review, ReviewFilter};
use moru_translate::scope::{self, Existing, Origin, Parted, Unit};
use moru_translate::{
    EntryStatus, JobControl, JobOptions, JobRun, LaneOutcome, Reply, Scope, ScriptedModel,
    StaticTerms, Stop, TextKind, TransportPolicy, lane_files, run_job,
};

const MODEL: &str = "test/echo";
/// A map's `level.dat` that says 1.20.1 and nothing else.
const LEVEL: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xe3\x62\x60\xe0\x62\x60\x71\x49\
    \x2c\x49\x64\x66\xe0\x06\x51\x61\xa9\x45\xc5\x99\xf9\x79\x0c\x0c\xbc\x9d\
    \xcc\x0c\xec\x65\x30\x9e\xd7\x5e\x2e\x06\x76\xa8\x1c\x07\x03\x8b\x5f\x62\
    \x6e\x2a\x03\x9b\xa1\x9e\x91\x81\x9e\x21\x03\x03\x03\x00\x2e\xd9\x74\x85\
    \x46\x00\x00\x00";

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn jar(path: &Path, members: &[(&str, &str)]) {
    let members: Vec<NewMember<'_>> = members
        .iter()
        .map(|(name, data)| NewMember {
            name,
            data: data.as_bytes(),
            deflate: false,
        })
        .collect();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, write_zip(&members).unwrap()).unwrap();
}

/// A forest mod with most of its lines translated, a gear mod with a book,
/// and quests, one chapter of them translated in place by an earlier patch.
fn pack(root: &Path) {
    forest(root, "twilightforest-1.0.jar");
    jar(
        &root.join("mods/create-6.0.jar"),
        &[
            (
                "META-INF/mods.toml",
                "[[mods]]\nmodId=\"create\"\ndisplayName=\"Create\"\n",
            ),
            (
                "assets/create/lang/en_us.json",
                r#"{"block.create.gear":"Gear Wheel","block.create.shaft":"Long Shaft"}"#,
            ),
            (
                "assets/create/patchouli_books/guide/en_us/entries/start.json",
                r#"{"name":"First Steps","pages":[{"type":"patchouli:text","text":"Turn the gear."}]}"#,
            ),
        ],
    );
    write(
        &root.join("kubejs/assets/create/lang/ko_kr.json"),
        r#"{"block.create.shaft":"긴 축"}"#,
    );
    write(
        &root.join("config/ftbquests/quests/chapters/one.snbt"),
        "{\n\ttitle: \"Punch a tree\"\n}\n",
    );
    write(
        &root.join("config/ftbquests/quests/chapters/two.snbt"),
        "{\n\ttitle: \"두 번째 장\"\n}\n",
    );
}

fn forest(root: &Path, file: &str) {
    jar(
        &root.join("mods").join(file),
        &[
            (
                "META-INF/mods.toml",
                "[[mods]]\nmodId=\"twilightforest\"\ndisplayName=\"The Twilight Forest\"\n",
            ),
            (
                "assets/twilightforest/lang/en_us.json",
                r#"{"boss.naga":"Forest Snake","boss.lich":"Undead Mage","boss.hydra":"Many Heads"}"#,
            ),
            (
                "assets/twilightforest/lang/ko_kr.json",
                r#"{"boss.naga":"숲뱀","boss.lich":"언데드 마법사"}"#,
            ),
        ],
    );
}

fn scan(root: &Path) -> ScanResult {
    Scanner::new("en_us", "ko_kr", &[]).scan(root).unwrap()
}

fn parted(root: &Path, options: &mut JobOptions) -> Parted {
    let scan = scan(root);
    let (files, unsupported) = lane_files(&scan, None);
    scope::part(&scan.mods, "ko_kr", options, files, unsupported)
}

fn leaving_out(mods: &[&str]) -> Scope {
    Scope {
        mods: mods.iter().map(|id| (*id).to_owned()).collect(),
        ..Scope::default()
    }
    .normalized()
}

fn new_job(jobs: &Path, root: &Path, scope: Scope) -> JobDir {
    JobDir::create(
        jobs,
        JobRecord {
            id: "scoped".to_owned(),
            modpack: root.to_string_lossy().into_owned(),
            source: "en_us".to_owned(),
            target: "ko_kr".to_owned(),
            model: MODEL.to_owned(),
            options: JobOptions {
                use_graph: false,
                max_refine: 0,
                scope: Some(scope),
                ..JobOptions::default()
            },
            state: JobState::Running,
            pause: None,
            usage: Default::default(),
            created_ms: now_ms(),
            updated_ms: now_ms(),
        },
    )
    .unwrap()
}

async fn run(job: &mut JobDir, root: &Path, model: &ScriptedModel) -> LaneOutcome {
    let parted = parted(root, &mut job.record.options);
    run_job(
        job,
        JobRun {
            files: &parted.files,
            model,
            terms: &StaticTerms::default(),
            memory: None,
            control: &JobControl::new(),
            events: &|_| {},
            transport: TransportPolicy::default(),
        },
    )
    .await
    .unwrap()
}

/// The source texts `model` was sent, over all its requests.
fn sent(model: &ScriptedModel) -> BTreeSet<String> {
    model
        .requests()
        .iter()
        .flat_map(|request| asked(&messages_of(request).user))
        .map(|row| row.text)
        .collect()
}

fn unit<'a>(units: &'a [Unit], root: &str) -> &'a Unit {
    units.iter().find(|unit| unit.root == root).unwrap()
}

fn lines(unit: &Unit) -> Vec<(&str, TextKind, usize, usize)> {
    unit.files
        .iter()
        .map(|file| {
            (
                file.path.as_str(),
                file.kind,
                file.work.lines,
                file.work.existing,
            )
        })
        .collect()
}

#[test]
fn the_scan_says_what_is_work_and_where_the_rest_comes_from() {
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path());
    jar(
        &dir.path().join("resourcepacks/Patch.zip"),
        &[(
            "assets/create/lang/ko_kr.json",
            r#"{"block.create.gear":"톱니바퀴"}"#,
        )],
    );
    write(
        &dir.path().join("options.txt"),
        "resourcePacks:[\"vanilla\",\"file/Patch.zip\"]\n",
    );
    let scan = scan(dir.path());
    let (files, _) = lane_files(&scan, None);
    let units = scope::units(&scan, &files, &|| false).unwrap();

    let forest = unit(&units, "mods/twilightforest-1.0.jar!/");
    assert_eq!(forest.ids, ["twilightforest"]);
    assert_eq!(forest.name.as_deref(), Some("The Twilight Forest"));
    assert_eq!(
        lines(forest),
        [(
            "assets/twilightforest/lang/en_us.json",
            TextKind::Language,
            1,
            2
        )]
    );
    let from = |origin, lines| Existing { origin, lines };
    assert_eq!(forest.existing, [from(Origin::Shipped, 2)]);

    let create = unit(&units, "mods/create-6.0.jar!/");
    assert_eq!(
        lines(create),
        [
            ("assets/create/lang/en_us.json", TextKind::Language, 0, 2),
            (
                "assets/create/patchouli_books/guide/en_us/entries/start.json",
                TextKind::Books,
                2,
                0
            ),
        ]
    );
    assert_eq!(
        create.existing,
        [
            from(Origin::Pack("Patch.zip".to_owned()), 1),
            from(Origin::Folder("kubejs".to_owned()), 1),
        ]
    );

    // An earlier patch wrote over the second chapter: it is not work again.
    let config = unit(&units, "config/");
    assert!(config.ids.is_empty());
    assert_eq!(
        lines(config),
        [
            ("ftbquests/quests/chapters/one.snbt", TextKind::Quests, 1, 0),
            ("ftbquests/quests/chapters/two.snbt", TextKind::Quests, 0, 1),
        ]
    );
    assert_eq!(config.existing, [from(Origin::InPlace, 1)]);
}

#[tokio::test]
async fn a_map_is_left_out_list_by_list_and_keeps_the_name_a_person_gave() {
    let dir = tempfile::tempdir().unwrap();
    let (root, jobs) = (dir.path().join("Keys"), dir.path().join("jobs"));
    let key = |name: &str| format!("paper{{display:{{Name:'{{\"text\":\"{name}\"}}'}}}}");
    write(
        &root.join("datapacks/keys/data/keys/functions/give.mcfunction"),
        &format!(
            "give @p {}\ngive @p {}\nclear @p {}\ntellraw @a {{\"text\":\"Open the map\"}}\n",
            key("Red Key"),
            key("Crimson Key"),
            key("Red Key"),
        ),
    );
    fs::write(root.join("level.dat"), LEVEL).unwrap();
    let scanned = scan(&root);
    let (files, _) = lane_files(&scanned, None);
    let units = scope::units(&scanned, &files, &|| false).unwrap();
    let lists: Vec<_> = units
        .iter()
        .map(|unit| (unit.root.as_str(), lines(unit)))
        .collect();
    assert_eq!(
        lists,
        [
            ("level.dat!/names", vec![("", TextKind::World, 2, 0)]),
            (
                "level.dat!/functions/",
                vec![("keys/keys", TextKind::World, 1, 0)]
            ),
        ]
    );

    // Both keys come back as one name, which the command can't tell apart.
    let alike = || {
        ScriptedModel::new(MODEL, |messages: &Messages| {
            let rows = asked(&messages.user).into_iter();
            Reply::text(answer(rows.map(|row| match row.text.as_str() {
                "Open the map" => (row.id, "지도 열기"),
                _ => (row.id, "빨간 열쇠"),
            })))
        })
    };
    let functions = Scope {
        files: BTreeSet::from(["level.dat!/functions/".to_owned()]),
        ..Scope::default()
    };
    let mut job = new_job(&jobs, &root, functions);
    job.record.options.map = true;
    let model = alike();
    let outcome = run(&mut job, &root, &model).await;
    assert!(!sent(&model).contains("Open the map"));
    assert_eq!(outcome.stats.left_out_entries, 1);
    assert_eq!(outcome.stats.failed_entries, 2);

    let review = Review::new(&job);
    let failed = review.list(ReviewFilter::Failed).unwrap();
    let red = failed
        .iter()
        .find(|row| row.source_text == "Red Key")
        .unwrap();
    let edit = ManualEdit {
        id: red.id.clone(),
        text: "빨간 열쇠".to_owned(),
    };
    let preview = review.propose_manual(&[edit]).unwrap();
    review
        .commit(&preview, std::slice::from_ref(&red.id))
        .unwrap();

    // The next run brings the same clash: the other name gives way.
    job.record.options.scope = Some(Scope::default());
    let model = alike();
    run(&mut job, &root, &model).await;
    assert!(sent(&model).contains("Open the map"));
    let rows = Review::new(&job).list(ReviewFilter::All).unwrap();
    let row = |text: &str| rows.iter().find(|row| row.source_text == text).unwrap();
    assert_eq!(
        (row("Red Key").status, row("Red Key").reviewed),
        (EntryStatus::Passed, true)
    );
    let crimson = row("Crimson Key");
    assert_eq!(crimson.status, EntryStatus::Failed);
    assert!(crimson.errors[0].starts_with("another name in this map"));
}

#[test]
fn unpacked_packs_are_places_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let lang = r#"{"key.one":"First Line"}"#;
    for place in [
        "openloader/data/Tips/data/tips/lang",
        "config/openloader/resources/Menu/assets/menu/lang",
        "resourcepacks/Extra/assets/extra/lang",
        "kubejs/assets/items/lang",
    ] {
        write(&dir.path().join(place).join("en_us.json"), lang);
    }
    let scan = scan(dir.path());
    let (files, _) = lane_files(&scan, None);
    let units = scope::units(&scan, &files, &|| false).unwrap();
    let roots: BTreeSet<&str> = units.iter().map(|unit| unit.root.as_str()).collect();
    assert_eq!(
        roots,
        BTreeSet::from([
            "config/openloader/resources/Menu/",
            "kubejs/",
            "openloader/data/Tips/",
            "resourcepacks/Extra/",
        ])
    );
}

#[test]
fn mods_kinds_files_and_folders_leave_out_what_they_name() {
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path());
    let left = |scope: Scope| {
        let mut options = JobOptions {
            scope: Some(scope),
            ..JobOptions::default()
        };
        let parted = parted(dir.path(), &mut options);
        assert_eq!(parted.left.len(), options.left_out.files);
        for file in &parted.left {
            assert!(options.leaves_out(&file.path), "{}", file.path);
        }
        for file in &parted.files {
            assert!(!options.leaves_out(&file.path), "{}", file.path);
        }
        (parted.left.len(), options.left_out.lines)
    };
    assert_eq!(left(Scope::default()), (0, 0));
    // However the mod's name is spelled.
    assert_eq!(left(leaving_out(&["Twilight Forest"])), (1, 1));
    assert_eq!(left(leaving_out(&["create", "twilightforest"])), (3, 4));
    let pictures = JobOptions {
        scope: Some(Scope {
            kinds: BTreeSet::from([TextKind::Pictures]),
            ..Scope::default()
        }),
        ..JobOptions::default()
    };
    for path in [
        "level.dat!/pictures",
        "mods/a.jar!/assets/a/textures/gui/a.PNG",
    ] {
        assert!(pictures.leaves_out(path), "{path}");
    }
    assert!(!pictures.leaves_out("level.dat!/signs/overworld"));
    assert_eq!(
        left(Scope {
            kinds: BTreeSet::from([TextKind::Quests, TextKind::Books]),
            ..Scope::default()
        }),
        (3, 3)
    );
    let path = |path: &str| Scope {
        files: BTreeSet::from([path.to_owned()]),
        ..Scope::default()
    };
    assert_eq!(
        left(path("config/ftbquests/quests/chapters/one.snbt")),
        (1, 1)
    );
    assert_eq!(left(path("config/")), (2, 1));
    // A name is not a folder: nothing below it goes.
    assert_eq!(left(path("config")), (0, 0));
}

#[test]
fn a_scope_that_puts_something_back_is_wider() {
    let forest = leaving_out(&["twilightforest"]);
    let both = leaving_out(&["twilightforest", "create"]);
    assert!(both.within(&forest));
    assert!(both.within(&both));
    assert!(!forest.within(&both));
    let file = Scope {
        files: BTreeSet::from(["config/a.json".to_owned()]),
        ..Scope::default()
    };
    let folder = Scope {
        files: BTreeSet::from(["config/".to_owned()]),
        ..Scope::default()
    };
    assert!(folder.within(&file));
    assert!(!file.within(&folder));
    assert!(!Scope::default().within(&file));
}

#[tokio::test]
async fn what_is_left_out_is_not_sent_until_it_is_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let (root, jobs) = (dir.path().join("pack"), dir.path().join("jobs"));
    pack(&root);
    let mut job = new_job(&jobs, &root, leaving_out(&["create", "twilightforest"]));
    let model = ScriptedModel::new(MODEL, echo);
    let outcome = run(&mut job, &root, &model).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert_eq!(sent(&model), BTreeSet::from(["Punch a tree".to_owned()]));
    // One of the pack's five missing lines.
    assert_eq!(outcome.stats.left_out_entries, 4);
    assert!((outcome.stats.coverage_percent - 20.0).abs() < 1e-9);

    // The choice is the job's: a restart and an updated jar keep it.
    fs::remove_file(root.join("mods/twilightforest-1.0.jar")).unwrap();
    forest(&root, "twilightforest-2.0.jar");
    let mut job = JobDir::open(&jobs, "scoped").unwrap();
    assert_eq!(
        job.record.options.scope,
        Some(leaving_out(&["create", "twilightforest"]))
    );
    let again = ScriptedModel::new(MODEL, echo);
    run(&mut job, &root, &again).await;
    assert!(sent(&again).is_empty());
    assert!(
        job.record
            .options
            .left_out
            .jars
            .contains("mods/twilightforest-2.0.jar!/")
    );

    // Put back, only its missing line goes out; the paid one does not.
    job.record.options.scope = Some(leaving_out(&["create"]));
    let back = ScriptedModel::new(MODEL, echo);
    let outcome = run(&mut job, &root, &back).await;
    assert_eq!(sent(&back), BTreeSet::from(["Many Heads".to_owned()]));
    assert_eq!(outcome.stats.translated_entries, 2);
    assert!((outcome.stats.coverage_percent - 40.0).abs() < 1e-9);
}

#[tokio::test]
async fn review_sees_only_the_scope_and_its_fixes_survive_a_later_run() {
    let dir = tempfile::tempdir().unwrap();
    let (root, jobs) = (dir.path().join("pack"), dir.path().join("jobs"));
    pack(&root);
    let mut job = new_job(&jobs, &root, leaving_out(&["create"]));
    // The quest never gets a usable answer.
    let model = ScriptedModel::new(MODEL, |messages: &Messages| {
        if messages.user.contains("Punch a tree") {
            Reply::text("no")
        } else {
            echo(messages)
        }
    });
    run(&mut job, &root, &model).await;
    let review = Review::new(&job);
    let failed = review.list(ReviewFilter::Failed).unwrap();
    assert_eq!(failed.len(), 1);
    let fixed = ManualEdit {
        id: failed[0].id.clone(),
        text: "나무 캐기".to_owned(),
    };
    let preview = review.propose_manual(&[fixed]).unwrap();
    review
        .commit(&preview, std::slice::from_ref(&failed[0].id))
        .unwrap();

    // Adding the gear mod back does not ask for the fixed line again.
    job.record.options.scope = Some(Scope::default());
    let back = ScriptedModel::new(MODEL, echo);
    let outcome = run(&mut job, &root, &back).await;
    assert_eq!(outcome.stop, Stop::Completed);
    assert!(!sent(&back).contains("Punch a tree"));
    let review = Review::new(&job);
    let rows = review.list(ReviewFilter::All).unwrap();
    let quest = rows
        .iter()
        .find(|row| row.source_text == "Punch a tree")
        .unwrap();
    assert_eq!(quest.translated_text.as_deref(), Some("나무 캐기"));
    assert!(quest.reviewed && quest.status == EntryStatus::Passed);
    assert!(rows.iter().any(|row| row.id.file.contains("create")));

    // Left out now, its rows are neither listed nor exported, before any run.
    job.record.options.scope = Some(Scope {
        kinds: BTreeSet::from([TextKind::Quests]),
        ..leaving_out(&["create"])
    });
    let parted = parted(&root, &mut job.record.options);
    job.save().unwrap();
    let review = Review::new(&job);
    let rows = review.list(ReviewFilter::All).unwrap();
    assert!(
        rows.iter()
            .all(|row| row.id.file.contains("twilightforest"))
    );
    for (outputs, withheld) in [
        review.file_outputs(&parted.files).unwrap(),
        review.publication_outputs(&parted.files).unwrap(),
    ] {
        assert_eq!(outputs.len(), 1);
        assert!(outputs[0].source_path.contains("twilightforest"));
        assert!(withheld.is_empty());
    }
}

#[test]
fn a_map_goes_one_way_or_the_other() {
    use moru_core::world::MapWay;
    use moru_translate::LaneFile;
    use moru_translate::scope::{usual_way, ways};
    let lane = |path: &str, source: &[(&str, &str)], existing: &[(&str, &str)]| {
        let entries = |rows: &[(&str, &str)]| {
            let rows = rows.iter();
            rows.map(|(key, text)| (key.to_string(), text.to_string()))
                .collect()
        };
        LaneFile {
            path: path.to_owned(),
            handler: String::new(),
            namespace: String::new(),
            source: entries(source),
            existing: entries(existing),
        }
    };
    let function = lane(
        "level.dat!/functions/p/p",
        &[("f#1.say", "Welcome to the keep")],
        &[],
    );
    // The map's own pack has one line in the language, and one as it was.
    let lines = [
        ("castle.gate", "The gate is open"),
        ("castle.bell", "The bell rings"),
        ("castle.moat", "Mind the moat"),
    ];
    let own = [
        ("castle.bell", "The bell rings"),
        ("castle.moat", "해자 조심"),
    ];
    let language = lane("resources.zip!/assets/castle/lang/en_us.json", &lines, &own);
    let files = vec![function.clone(), language.clone()];
    let all = |chosen, pictures: &[&str]| {
        let [pack, copy] = ways(&files, pictures.iter().copied(), "ko_kr", chosen);
        assert_eq!((copy.lines, copy.stays.len(), copy.blocked), (3, 0, None));
        let stays: Vec<(String, usize)> = pack.stays.into_iter().collect();
        (pack.lines, stays, pack.blocked)
    };
    let stays = |lists: &[(&str, usize)]| -> Vec<(String, usize)> {
        let lists = lists.iter();
        lists
            .map(|(list, lines)| (list.to_string(), *lines))
            .collect()
    };
    assert_eq!(
        all(false, &["level.dat!/pictures", "level.dat!/pictures"]),
        (
            1,
            stays(&[("functions", 1), ("languages", 1), ("pictures", 2)]),
            None
        )
    );
    // Above a pack a player chose there is room for another.
    assert_eq!(all(true, &[]), (2, stays(&[("functions", 1)]), None));

    let part = |way, map_pack: Option<&str>| {
        let mut options = JobOptions {
            scope: Some(Scope {
                way,
                ..Scope::default()
            }),
            map_pack: map_pack.map(str::to_owned),
            ..JobOptions::default()
        };
        let parted = scope::part(&[], "ko_kr", &mut options, files.clone(), Vec::new());
        (parted, options.left_out)
    };
    let (parted, left_out) = part(MapWay::Pack, None);
    let taken = [
        ("castle.gate", "The gate is open"),
        ("castle.moat", "Mind the moat"),
    ];
    let taken = lane("resources.zip!/assets/castle/lang/en_us.json", &taken, &own);
    assert_eq!(parted.files, [taken]);
    assert_eq!(parted.left, [function.clone(), language.clone()]);
    assert_eq!(
        (left_out.files, left_out.entries, left_out.lines),
        (2, 2, 2)
    );
    let (parted, left_out) = part(MapWay::Pack, Some("Castle.zip"));
    assert_eq!(parted.files, [language]);
    assert_eq!((left_out.files, left_out.lines), (1, 1));
    let (parted, left_out) = part(MapWay::Copy, None);
    assert_eq!((parted.files, left_out.is_empty()), (files.clone(), true));

    // One is within the other, never the other way round.
    let scope = |way| Scope {
        way,
        ..Scope::default()
    };
    assert!(scope(MapWay::Pack).within(&scope(MapWay::Copy)));
    assert!(!scope(MapWay::Copy).within(&scope(MapWay::Pack)));
    assert_eq!(serde_json::to_string(&scope(MapWay::Copy)).unwrap(), "{}");
    assert_eq!(
        serde_json::to_string(&scope(MapWay::Pack)).unwrap(),
        r#"{"way":"pack"}"#
    );

    // A pack where that is all, and never where it is nothing.
    let usual = |files: &[LaneFile]| {
        let ways = ways(files, [], "ko_kr", false);
        (usual_way(&ways), ways[0].blocked)
    };
    let gate = lane(
        "resources.zip!/assets/castle/lang/en_us.json",
        &lines[..1],
        &[],
    );
    assert_eq!(usual(&[gate]), (MapWay::Pack, None));
    assert_eq!(usual(&files), (MapWay::Copy, None));
    assert_eq!(usual(&files[..1]), (MapWay::Copy, Some("pack-empty")));
}
