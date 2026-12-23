use moru_translate::EntryStatus;

use super::*;

fn row(file: &str, key: &str, source: &str, text: Option<&str>) -> ReviewRow {
    ReviewRow {
        id: RowId {
            file: file.into(),
            key: key.into(),
            source_digest: String::new(),
        },
        source_text: source.into(),
        translated_text: text.map(str::to_owned),
        status: EntryStatus::Passed,
        errors: Vec::new(),
        revision: 0,
        reviewed: false,
        changed: false,
        corrected: None,
    }
}

#[test]
fn the_lines_it_shows_are_whole_and_of_different_kinds() {
    const QUESTS: &str = "config/ftbquests/quests/chapters/one.snbt";
    const LANG: &str = "mods/blades-1.0.jar!/assets/blades/lang/en_us.json";
    let quest = "Bring the ember core to the forge and wake the blade that sleeps there.";
    let rows = vec![
        row(
            QUESTS,
            "a",
            "Hold %s in your hand and press the right button.",
            Some("손에 들어요."),
        ),
        row(
            QUESTS,
            "b",
            quest,
            Some("잔불 핵을 대장간으로 가져가 잠든 검을 깨우세요."),
        ),
        row(QUESTS, "c", "The storm is near, so look for shelter.", None),
        row(
            LANG,
            "item.blades.watcher",
            "Watcher Claymore",
            Some("감시자의 클레이모어"),
        ),
        row(
            LANG,
            "item.blades.watcher.desc",
            "Sees what comes.",
            Some("다가오는 것을 봐요."),
        ),
        row(LANG, "gui.blades.ok", "OK", Some("OK")),
    ];
    let shown = samples(rows);
    let kinds: Vec<_> = shown
        .iter()
        .map(|line| (line.kind, line.key.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (SampleKind::Quest, "b"),
            (SampleKind::Name, "item.blades.watcher")
        ]
    );
}
