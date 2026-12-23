//! A job's rows as scenes: what a player reads together goes to one
//! translator and one reviewer, with what the rows don't say themselves.

use std::collections::HashSet;

use indexmap::IndexMap;
use moru_core::handlers::Handler;
use moru_core::scene::{RowRef, Scene, SceneKind};

use crate::graph;
use crate::lane::LaneFile;

const MAX_ROWS: usize = 40;

/// Every row of `files` in one scene: `known`, which a map's scan made, and
/// for the rest scenes read from the files.
pub fn scenes(files: &[LaneFile], known: &[Scene]) -> Vec<Scene> {
    let mut scenes = known.to_vec();
    let taken: HashSet<&RowRef> = known.iter().flat_map(|scene| &scene.rows).collect();
    for file in files {
        let mut groups: IndexMap<String, Vec<RowRef>> = IndexMap::new();
        for key in file.source.keys() {
            let row = RowRef {
                file: file.path.clone(),
                key: key.clone(),
            };
            if !taken.contains(&row) {
                groups.entry(graph::stem(key)).or_default().push(row);
            }
        }
        let mut rows = Vec::new();
        for group in groups.into_values() {
            if !rows.is_empty() && rows.len() + group.len() > MAX_ROWS {
                scenes.push(scene(file, std::mem::take(&mut rows)));
            }
            rows.extend(group);
        }
        if !rows.is_empty() {
            scenes.push(scene(file, rows));
        }
    }
    scenes
}

fn scene(file: &LaneFile, rows: Vec<RowRef>) -> Scene {
    let handler = Handler::REGISTRY
        .into_iter()
        .find(|handler| handler.name() == file.handler);
    Scene {
        id: format!("{}#{}", file.path, rows[0].key),
        kind: match handler {
            Some(Handler::World) => SceneKind::World,
            Some(
                Handler::FtbQuests
                | Handler::TheVaultQuest
                | Handler::BetterQuesting
                | Handler::Heracles,
            ) => SceneKind::Quest,
            Some(Handler::Guide | Handler::Patchouli | Handler::TConstruct) => SceneKind::Book,
            _ => SceneKind::Interface,
        },
        rows,
        about: format!("{} ({})", file.path, file.handler),
        notes: Vec::new(),
        shown: Vec::new(),
    }
}
