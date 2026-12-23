use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::process::{Command as Process, Stdio};

use moru_core::glossary::{GlossaryStore, LangPair};
use serde_json::json;

use super::*;

fn values(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(values) => values,
        _ => panic!("fixture must be an object"),
    }
}

fn spec(id: &str) -> &'static ToolSpec {
    catalog().iter().find(|spec| spec.id == id).unwrap()
}

fn option(id: &str, name: &str) -> &'static ToolField {
    spec(id)
        .fields
        .iter()
        .find(|field| field.name == name)
        .unwrap()
}

fn os_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(|&arg| arg.into()).collect()
}

#[test]
fn catalog_covers_every_actual_clap_leaf() {
    fn leaves(command: &clap::Command, prefix: &str, ids: &mut BTreeSet<String>) {
        for sub in command.get_subcommands() {
            let id = if prefix.is_empty() {
                sub.get_name().to_owned()
            } else {
                format!("{prefix} {}", sub.get_name())
            };
            if sub.get_subcommands().next().is_none() {
                assert!(ids.insert(id));
            } else {
                leaves(sub, &id, ids);
            }
        }
    }

    // The unbuilt CLI schema has no generated help commands; enumerate it
    // independently from the desktop traversal/allowlist.
    let mut actual = BTreeSet::new();
    leaves(&Cli::command(), "", &mut actual);
    let tools = catalog();
    // The app has screens of its own for these.
    for id in ["map scenes", "map patch", "map apply", "map fingerprint"] {
        assert!(actual.remove(id), "{id}");
    }
    assert_eq!(
        actual,
        tools
            .iter()
            .map(|tool| tool.id.clone())
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        tools
            .iter()
            .filter(|tool| is_live(&tool.id))
            .map(|tool| tool.id.as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "auth login",
            "auth logout",
            "auth status",
            "llm chat",
            "publish",
            "review retranslate",
            "translate",
        ]),
    );
    for tool in tools {
        let names: BTreeSet<_> = tool
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(
            names.len(),
            tool.fields.len(),
            "duplicated field in {}",
            tool.id
        );
        assert!(!names.contains("help") && !names.contains("version"));
    }
}

#[test]
fn generated_fields_round_trip_for_every_procedure() {
    let temp = tempfile::tempdir().unwrap();
    let absolute = json!(temp.path().canonicalize().unwrap());
    for tool in catalog() {
        let fields = tool
            .fields
            .iter()
            .map(|field| {
                let value = match field.kind {
                    ToolKind::Text => json!("fixture"),
                    ToolKind::MultiText => json!(["a.*", "b.*"]),
                    ToolKind::Number => json!(1),
                    ToolKind::Flag => json!(true),
                    ToolKind::Choice => json!(field.choices[0]),
                    _ => absolute.clone(),
                };
                (field.name.clone(), value)
            })
            .collect();
        let result = if is_live(&tool.id) {
            validate_fields(&tool.id, &fields)
        } else {
            argv(&tool.id, &fields).map(|_| ())
        };
        assert!(result.is_ok(), "{}: {result:?}", tool.id);
    }
}

#[test]
fn classifies_path_flags_choices_defaults_and_stdin() {
    assert_eq!(spec("placeholder restore").stdin, ToolStdin::Json);
    assert_eq!(spec("publish").stdin, ToolStdin::Secret);
    assert_eq!(spec("llm chat").stdin, ToolStdin::Secret);
    assert_eq!(spec("auth login").stdin, ToolStdin::Secret);
    assert_eq!(spec("review list").stdin, ToolStdin::None);
    for (id, name, kind) in [
        ("scan", "modpack_path", ToolKind::FileOrFolder),
        ("scan", "cache_dir", ToolKind::Folder),
        ("golden check", "dir", ToolKind::Folder),
        ("bench make-pack", "dir", ToolKind::OutputFolder),
        ("bench make-map", "dir", ToolKind::OutputFolder),
        ("agent run", "session", ToolKind::SaveFile),
        ("export", "modpack_root", ToolKind::FileOrFolder),
        ("export", "out", ToolKind::OutputFolder),
        ("export", "zip", ToolKind::SaveFile),
        ("lock show", "path", ToolKind::FileOrFolder),
        ("lock merge", "out", ToolKind::SaveFile),
        ("tm import-v1", "file", ToolKind::File),
        ("review apply", "rows", ToolKind::File),
        ("review retranslate", "data_dir", ToolKind::Folder),
        ("review export", "out", ToolKind::OutputFolder),
        ("glossary add", "scope", ToolKind::MultiText),
        ("review list", "filter", ToolKind::Choice),
        ("llm chat", "reasoning", ToolKind::Choice),
        ("translate", "max_concurrent", ToolKind::Number),
    ] {
        assert_eq!(option(id, name).kind, kind, "{id}: {name}");
    }
    assert!(option("export", "modpack_root").required);
    assert!(!option("review list", "modpack_root").required);
    assert!(option("tm import-v1", "file").required);
    assert_eq!(option("scan", "json").default.as_deref(), Some("false"));
    assert_eq!(
        option("review list", "filter").default.as_deref(),
        Some("all")
    );
    assert_eq!(
        option("translate", "speech_level").choices,
        ["auto", "polite", "banmal", "hage"]
    );
    assert!(
        option("llm chat", "reasoning")
            .choices
            .iter()
            .any(|choice| choice == "xhigh")
    );
    // Parser placement is internal and never part of the native IPC JSON.
    let serialized = serde_json::to_value(option("glossary add", "scope")).unwrap();
    assert_eq!(serialized["kind"], "multi_text");
    assert_eq!(serialized.as_object().unwrap().len(), 6);
}

#[test]
fn encodes_scoped_fields_and_quotes_values_without_a_shell() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let fields = values(json!({
        "replacement": "", "find": "--data-dir", "filter": "warning",
        "modpack_root": root, "data_dir": root, "job": "fixture",
    }));
    let args = argv("review replace", &fields).unwrap();
    let expected = OsString::from(format!("--data-dir={}", root.display()));
    let selected = OsString::from(format!("--modpack-root={}", root.display()));
    assert_eq!(
        args,
        vec![
            "review".into(),
            expected,
            selected,
            "fixture".into(),
            "replace".into(),
            "--filter=warning".into(),
            "--".into(),
            "--data-dir".into(),
            "".into(),
        ]
    );
    let parsed = parse_args(&mut command(), args).unwrap();
    let review = parsed.subcommand_matches("review").unwrap();
    let replace = review.subcommand_matches("replace").unwrap();
    assert_eq!(review.get_one::<String>("job").unwrap(), "fixture");
    assert_eq!(replace.get_one::<PathBuf>("data_dir").unwrap(), &root);
    assert_eq!(replace.get_one::<String>("find").unwrap(), "--data-dir");
    assert_eq!(replace.get_one::<String>("replacement").unwrap(), "");
    assert_eq!(
        replace.get_one::<ReviewFilter>("filter"),
        Some(&ReviewFilter::Warning)
    );

    let args = argv(
        "glossary add",
        &values(json!({
            "source_term": "--help", "target_term": "새 이름", "scope": ["item.*", "--no-vanilla"],
        })),
    )
    .unwrap();
    let parsed = parse_args(&mut command(), args).unwrap();
    let add = parsed
        .subcommand_matches("glossary")
        .unwrap()
        .subcommand_matches("add")
        .unwrap();
    assert_eq!(add.get_one::<String>("source_term").unwrap(), "--help");
    assert_eq!(
        add.get_many::<String>("scope")
            .unwrap()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["item.*", "--no-vanilla"]
    );
    let args = argv(
        "batch",
        &values(json!({
            "batch_size": 2, "max_batch_chars": "150", "no_dedup": false,
        })),
    )
    .unwrap();
    assert_eq!(
        args,
        os_args(&["batch", "--batch-size=2", "--max-batch-chars=150"])
    );
    assert_eq!(argv("batch", &Map::new()).unwrap(), os_args(&["batch"]));
}

#[test]
fn rejects_wrong_shapes_paths_and_nonprocedures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for (id, value) in [
        ("scan", json!({"modpack_path": "relative", "json": true})),
        ("batch", json!({"no_dedup": "false"})),
        ("batch", json!({"batch_size": -1})),
        ("batch", json!({"batch_size": 1.5})),
        ("batch", json!({"batch_size": "18446744073709551616"})),
        ("batch", json!({"no_dedup": null})),
        ("batch", json!({"--out": "bogus"})),
        (
            "review list",
            json!({"job": "--help", "modpack_root": root}),
        ),
        (
            "review list",
            json!({"job": "fixture", "modpack_root": root, "filter": "bogus"}),
        ),
        (
            "glossary add",
            json!({"source_term": "a", "target_term": "b", "scope": [1]}),
        ),
        (
            "glossary add",
            json!({"source_term": "a\0b", "target_term": "b"}),
        ),
    ] {
        assert!(argv(id, &values(value)).is_err(), "{id}");
    }
    assert!(
        worker(os_args(&["scan", "--", "relative"]))
            .unwrap_err()
            .contains("native-resolved path")
    );
    for input in [
        &["help"][..],
        &["--help"],
        &["--version"],
        &["future", "operation"],
        &["review", "fixture", "help"],
    ] {
        assert!(worker(os_args(input)).is_err(), "{input:?}");
    }
}

#[test]
fn live_requests_validate_but_never_enter_cli_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let rows = dir.path().join("rows.json");
    let rows = rows.to_str().unwrap();
    for (id, value, args) in [
        (
            "auth login",
            json!({"provider": "openai", "api_key": true}),
            vec!["auth", "login", "--api-key", "openai"],
        ),
        (
            "auth logout",
            json!({"provider": "openai"}),
            vec!["auth", "logout", "openai"],
        ),
        ("auth status", json!({}), vec!["auth", "status"]),
        (
            "llm chat",
            json!({"provider": "custom", "model": "fixture", "prompt": "--help", "reasoning": "high"}),
            vec![
                "llm",
                "chat",
                "--provider=custom",
                "--model=fixture",
                "--",
                "--help",
            ],
        ),
        (
            "translate",
            json!({"resume": "fixture"}),
            vec!["translate", "--resume=fixture"],
        ),
        (
            "review retranslate",
            json!({"job": "fixture", "rows": rows}),
            vec!["review", "fixture", "retranslate", rows],
        ),
        (
            "publish",
            json!({"job": "fixture", "name": "Fixture"}),
            vec!["publish", "--name=Fixture", "fixture"],
        ),
    ] {
        let values = values(value);
        assert!(validate_fields(id, &values).is_ok(), "{id}");
        assert!(argv(id, &values).is_err(), "{id}");
        assert_eq!(
            worker(os_args(&args)).unwrap_err(),
            "procedure is not available in the local worker",
            "{id}"
        );
    }
}

#[test]
fn worker_uses_real_glossary_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let fields = values(json!({
        "data_dir": root, "source": "en_us", "target": "ko_kr", "source_term": "Moss",
        "target_term": "이끼", "scope": ["block.fixture.*", "item.fixture.*"],
    }));
    let store = GlossaryStore::new(root.join("glossaries"));
    let pair = LangPair::new("en_us", "ko_kr");
    assert_eq!(
        run_worker(argv("glossary add", &fields).unwrap()),
        ExitCode::SUCCESS
    );
    let rules = store.load(&pair);
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].source, "Moss");
    assert_eq!(rules[0].target, "이끼");
    assert_eq!(rules[0].key_scope, ["block.fixture.*", "item.fixture.*"]);
    let mut remove = fields;
    remove.remove("target_term");
    assert_eq!(
        run_worker(argv("glossary remove", &remove).unwrap()),
        ExitCode::SUCCESS
    );
    assert!(store.load(&pair).is_empty());
}

#[test]
fn worker_json_uses_original_batch_output() {
    const CHILD: &str = "MORU_TEST_BATCH_WORKER_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            run_worker(os_args(&["batch", "--batch-size=1"])),
            ExitCode::SUCCESS
        );
        return;
    }
    // The test binary gives the real worker fresh stdio without installing a
    // worker mode on the standalone CLI or mutating test-process stdin.
    let mut process = Process::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "desktop::tests::worker_json_uses_original_batch_output",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"item.a":"Moss","item.b":"Moss","item.c":"Wool"}"#)
        .unwrap();
    let output = process.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json_start = stdout.find('{').unwrap();
    let reply = serde_json::Deserializer::from_str(&stdout[json_start..])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(reply["aliases"], json!({"item.b": "item.a"}));
    assert_eq!(
        reply["batches"],
        json!([{"item.a": "Moss"}, {"item.c": "Wool"}])
    );
}

#[test]
fn worker_json_input_is_bounded() {
    assert_eq!(
        read_worker_json(&br#"["one","%s"]"#[..]).unwrap(),
        json!(["one", "%s"])
    );
    assert!(
        read_worker_json(&b"invalid JSON"[..])
            .unwrap_err()
            .contains("not JSON")
    );
    let big = io::repeat(b' ').take(MAX_JSON_BYTES + 1);
    assert_eq!(
        read_worker_json(big).unwrap_err(),
        "procedure JSON exceeds 4 MiB"
    );
}

#[test]
fn desktop_export_cannot_derive_the_picker_grant_from_json() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let entries = root.join("entries.json");
    let selected = root.join("pack");
    fs::create_dir(&selected).unwrap();
    fs::write(
        &entries,
        json!({"modpack_root": root.join("not-selected"), "files": []}).to_string(),
    )
    .unwrap();
    let out = root.join("export");
    assert!(argv("export", &values(json!({"entries": entries, "out": out}))).is_err());
    assert!(
        worker(os_args(&[
            "export",
            "--entries",
            entries.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]))
        .is_err()
    );
    assert!(!out.exists());
    let output = argv(
        "export",
        &values(json!({"entries": entries, "out": out, "modpack_root": selected})),
    )
    .unwrap();
    assert_eq!(run_worker(output), ExitCode::SUCCESS);
    assert!(out.is_dir());
}
