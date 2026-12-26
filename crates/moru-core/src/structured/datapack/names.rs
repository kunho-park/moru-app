//! Names and messages that a modpack writes into the files of a mod, each at a
//! known place.

use super::value::{Kind, Parse, Value};

/// The way to each kind of text from the top of the file, by the names of the
/// fields. `*` is every one there.
pub(super) type Places = &'static [&'static [&'static str]];

/// What a bounty gives or asks for, where the modpack has a name for it, and
/// the name of a decree.
pub(super) const BOUNTIFUL: Places = &[&["content", "*", "name"], &["name"]];

/// The configs of mods, by how their names begin and end. The last says
/// whether players set something in the same file.
const CONFIGS: [(&str, &str, Places, bool); 4] = [
    // KeyFlow: the keys in its wheel
    (
        "config/keyflow/pack-profile",
        ".json",
        &[&["displayNameOverrides", "*"]],
        false,
    ),
    // First Join Message
    (
        "config/firstjoinmessage",
        ".json5",
        &[&["firstJoinMessage"], &["serverBroadcastMessage"]],
        false,
    ),
    // ChatPlus: the tabs over the chat, beside where its window is and how big
    (
        "config/chatplus/chatplus-v",
        ".json",
        &[&["chatWindows", "*", "tabSettings", "tabs", "*", "name"]],
        true,
    ),
    // REI: groups in the list of items, beside the ones a player has put away
    (
        "config/roughlyenoughitems/collapsible",
        ".json5",
        &[&["customGroups", "*", "name"]],
        true,
    ),
];

pub(super) fn in_config(path: &str) -> Option<(Places, bool)> {
    let path = path.strip_prefix('/').unwrap_or(path);
    CONFIGS
        .iter()
        .find(|(begin, end, ..)| {
            path.strip_prefix(begin)
                .and_then(|rest| rest.strip_suffix(end))
                .is_some_and(|version| !version.contains('/'))
        })
        .map(|&(.., places, has_settings)| (places, has_settings))
}

/// The texts at `places` with their keys, in the order of the file.
pub(super) fn find<'a>(root: Value<'a>, places: Places) -> Parse<Vec<(String, Value<'a>)>> {
    let mut found = Vec::new();
    for way in places {
        follow(root, way, "", &mut found)?;
    }
    found.sort_unstable_by_key(|(_, value)| value.start);
    Ok(found)
}

fn follow<'a>(
    value: Value<'a>,
    way: &[&str],
    key: &str,
    found: &mut Vec<(String, Value<'a>)>,
) -> Parse<()> {
    let Some((&step, rest)) = way.split_first() else {
        if value.kind == Kind::String {
            found.push((key.to_owned(), value));
        }
        return Ok(());
    };
    let dot = if key.is_empty() { "" } else { "." };
    if step == "*" && value.kind == Kind::List {
        let mut index = 0;
        return value.items(|item| {
            index += 1;
            follow(item, rest, &format!("{key}{dot}{}", index - 1), found)
        });
    }
    value.members(|name, member| {
        if step == "*" || name == step {
            follow(member, rest, &format!("{key}{dot}{name}"), found)?;
        }
        Ok(())
    })
}
