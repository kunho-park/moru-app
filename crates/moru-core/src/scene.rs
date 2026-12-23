//! Rows a player reads together, and what the rows themselves don't say: who
//! speaks to whom, where it shows, and when. A line such as `Light` or `It is
//! open now` can only be translated by someone who knows that.

use serde::{Deserialize, Serialize};

pub use crate::structured::quest_ids;

/// How a row's note begins when somebody says the row.
pub const SAID_BY: &str = "said by ";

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

/// How a command block runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Impulse,
    Repeating,
    Chain,
    /// In a minecart, on an activator rail.
    Minecart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBlock {
    pub dimension: String,
    pub at: [i32; 3],
    /// `None` when its block is not what the map says it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BlockKind>,
    /// Waits for redstone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redstone: bool,
    /// Runs only when the block before it did something.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conditional: bool,
}

/// A box someone has to be in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    pub from: [i32; 3],
    pub to: [i32; 3],
}

/// What a map only decides while it is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unknown {
    /// A macro puts something into the command.
    Argument,
    /// Its place is relative to whoever runs the command.
    Place,
    /// Nothing the map says starts it.
    Start,
}

/// One place a map shows a row, each part only where the map says it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    /// Index into the scene's rows.
    pub row: usize,
    /// What holds it, as [`crate::world::MapInfo::sources`] calls it.
    pub holder: String,
    /// Where it is read: the sign, the display, the mob. What a command
    /// prints is nowhere, and what it makes is where the command says.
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
    /// The command block its command is in, which is rarely where it is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<CommandBlock>,
    /// Who sees it: the command's selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// What has to hold for it to show, as the commands say it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<String>,
    /// Where someone has to be for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<Area>,
    /// Ticks it waits after what starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u32>,
    /// What starts it, nearest first: `function <id>`, `#<function tag>`,
    /// `advancement <id>`, `loot_table <id>`, `dialog <id>`, `trigger
    /// <objective>`, `click <words>`, and with its place, `<dimension> <x>
    /// <y> <z>`: `block` for a command block, or what a player sets off,
    /// `button`, `lever`, `pressure_plate`, `tripwire`, `daylight_detector`,
    /// `trapped_chest`, `target`, `sculk_sensor`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<Unknown>,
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
    /// What is particular to each row, in English for a model: `title`, `said
    /// by Guide`, `3 s later`. One for each row, some of them empty, or none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Where a map shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<Shown>,
}
