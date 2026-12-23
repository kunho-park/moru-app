//! Rows a player reads together, and what the rows themselves don't say: who
//! speaks to whom, where it shows, and when. A line such as `Light` or `It is
//! open now` can only be translated by someone who knows that.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneKind {
    /// A list of names: items, blocks, mobs, places.
    Names,
    /// Buttons, labels, settings and messages of the interface.
    Interface,
    /// A thing with the lines that explain it.
    Tooltip,
    Advancement,
    Quest,
    Book,
    Dialogue,
    /// Text in a map's world: signs, displays, named mobs, commands.
    World,
}

/// A row as a job names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RowRef {
    pub file: String,
    pub key: String,
}

/// One place a map shows a row, each part only where the map says it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    /// Index into the scene's rows.
    pub row: usize,
    /// What holds it, as [`crate::world::MapInfo::sources`] calls it.
    pub holder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 3]>,
    /// The back of a sign.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub back: bool,
    /// The function or data file, and the line in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Who sees it: the command's selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// What has to hold for it to show, as the commands say it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<String>,
    /// Ticks it waits after what starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u32>,
    /// What starts it, nearest first: functions, command blocks, advancements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    /// Stays the same for the same source.
    pub id: String,
    pub kind: SceneKind,
    /// In reading order.
    pub rows: Vec<RowRef>,
    /// What the rows don't say, in English for a model.
    pub about: String,
    /// Where a map shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<Shown>,
}
