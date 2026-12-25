//! Places a text can be in that few maps have one in, each read and written.

use super::*;

const WINTER: (i32, &str) = (4189, "1.21.4");
/// The first with dialogs, and JSON to the letter.
const DIALOGS: (i32, &str) = (4435, "1.21.6");

/// A map of `version` with these files in its data pack.
fn packed((version, release): (i32, &str), files: &[(&str, &str)]) -> World {
    let world = World::new(version, release, "");
    for (path, contents) in files {
        world.file(&format!("datapacks/p/data/p/{path}"), contents);
    }
    world
}

/// The texts of a map's rows, and what `path` in the data pack is in a copy
/// that says all of them loud.
fn copied(world: &World, path: &str) -> (Vec<String>, String) {
    let found = rows(&scan(&world.root));
    let out = tempfile::tempdir().unwrap();
    let copy = copy_to(&world.root, out.path(), "copy", |_, text| Some(loud(text)));
    assert!(copy.refused.is_empty(), "{:?}", copy.refused);
    let file = std::fs::read_to_string(copy.path.join("datapacks/p/data/p").join(path)).unwrap();
    (found.into_iter().map(|(_, text)| text).collect(), file)
}

#[test]
fn a_file_written_by_hand_is_read_as_the_game_did() {
    let table = "\u{feff}// What the smith leaves\n\
        {pools: [{'rolls': 1; entries: [{type: 'item', name: 'iron_sword', functions: [\n\
          {function: set_name, name: {text: Excalibur}}, # no quotes at all\n\
          {function = 'set_lore', lore: ['It\\'s \"sharp\"', {\"text\": \"Handle\nwith care\"},]},\n\
          /* and a tag */ {function: set_components, components: {custom_name: '\"Old blade\"'}}\n\
        ]}]}]}}";
    let path = "loot_table/smith.json";
    let world = packed(WINTER, &[(path, table)]);
    let (texts, file) = copied(&world, path);
    let lore = ["It's \"sharp\"", "Handle\nwith care"];
    assert_eq!(texts, ["Excalibur", "Old blade", lore[0], lore[1]]);
    let written = table
        .replace("text: Excalibur", "text: EXCALIBUR")
        .replace("It\\'s \"sharp\"", "IT\\'S \"SHARP\"")
        .replace("Handle\nwith care", "HANDLE\\nWITH CARE")
        .replace("Old blade", "OLD BLADE");
    assert_eq!(file, written);

    // A newer game doesn't load such a file, so nobody reads what it says.
    let world = packed(DIALOGS, &[(path, table)]);
    assert!(rows(&scan(&world.root)).is_empty());
}
