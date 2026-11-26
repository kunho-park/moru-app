use std::path::PathBuf;

use super::{closest_older, same_name};

fn found(versions: &[&str]) -> impl Iterator<Item = (PathBuf, String)> {
    versions
        .iter()
        .map(|version| {
            (
                PathBuf::from(format!("/instances/{version}")),
                (*version).to_owned(),
            )
        })
        .collect::<Vec<_>>()
        .into_iter()
}

#[test]
fn the_newest_older_folder_is_compared() {
    let chosen = closest_older(found(&["1.2.0", "1.9.1", "2.1.0", "1.10.0"]), "2.0.0");
    assert_eq!(
        chosen.map(|(_, version)| version).as_deref(),
        Some("1.10.0")
    );
    // Only newer folders: nothing to update from.
    assert_eq!(closest_older(found(&["2.1.0"]), "2.0.0"), None);
    // Versions without numbers cannot be ordered: the first one found.
    let chosen = closest_older(found(&["beta", "alpha"]), "release-b");
    assert_eq!(chosen.map(|(_, version)| version).as_deref(), Some("beta"));
}

#[test]
fn pack_names_match_however_they_are_cased() {
    assert!(same_name("All the Mods 9", " all the mods 9 "));
    assert!(!same_name("All the Mods 9", "All the Mods 10"));
    assert!(!same_name(" ", " "));
}
