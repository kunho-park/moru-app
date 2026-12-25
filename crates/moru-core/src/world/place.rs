//! The way to a text: the things, items, clicks and commands the reader goes
//! through to get to it, and what a command says about when and to whom.

use std::sync::Arc;

/// Blocks between two corners, both of them in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Cuboid {
    pub from: [i32; 3],
    pub to: [i32; 3],
}

impl Cuboid {
    pub fn around([x, y, z]: [f64; 3], reach: f64) -> Self {
        let corner = |sign: f64| [x, y, z].map(|at| block(at + sign * reach));
        Cuboid {
            from: corner(-1.0),
            to: corner(1.0),
        }
    }

    /// From a corner along `size`, whichever way that goes.
    pub fn along(corner: [f64; 3], size: [f64; 3]) -> Self {
        let mut both = [[0; 3]; 2];
        for axis in 0..3 {
            let (a, b) = (corner[axis], corner[axis] + size[axis]);
            both[0][axis] = block(a.min(b));
            both[1][axis] = block(a.max(b));
        }
        Cuboid {
            from: both[0],
            to: both[1],
        }
    }

    pub fn blocks(self) -> impl Iterator<Item = [i32; 3]> {
        let Cuboid { from, to } = self;
        (from[1]..=to[1]).flat_map(move |y| {
            (from[2]..=to[2]).flat_map(move |z| (from[0]..=to[0]).map(move |x| [x, y, z]))
        })
    }

    pub fn volume(self) -> u64 {
        (0..3)
            .map(|axis| u64::from(self.to[axis].abs_diff(self.from[axis])) + 1)
            .fold(1, u64::saturating_mul)
    }
}

/// The block a coordinate is in.
pub(super) fn block(at: f64) -> i32 {
    at.floor() as i32
}

/// Where a command runs, while the map itself says so.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Spot {
    At([f64; 3]),
    /// Wherever whoever runs it is.
    Unknown,
}

impl Spot {
    /// The middle of a block, where the commands in it run.
    pub fn in_block([x, y, z]: [i32; 3]) -> Self {
        Spot::At([x, y, z].map(|at| f64::from(at) + 0.5))
    }

    pub fn block(self) -> Option<[i32; 3]> {
        match self {
            Spot::At(at) => Some(at.map(block)),
            Spot::Unknown => None,
        }
    }
}

/// A block or an entity.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Thing {
    /// Its ID without `minecraft:`, or the selector that finds it; empty when
    /// nothing says what it is.
    pub id: String,
    /// A block, not an entity.
    pub block: bool,
    pub at: Option<[i32; 3]>,
    /// Where a command makes it, when it says so.
    pub dimension: Option<String>,
    /// Tells it apart from the other things of its document.
    pub number: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    pub id: String,
    pub number: usize,
}

/// What a command says around the text it shows, as it says it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Order {
    /// `tellraw`, and of `title` which: `subtitle`. Empty for one that only
    /// tests something.
    pub name: &'static str,
    /// Whom it is for. `@s` only when the command doesn't say who that is.
    pub to: Option<String>,
    /// Who `@s` is.
    pub runner: Option<String>,
    /// Whose place it runs at, or which.
    pub moved: Option<String>,
    pub when: Vec<String>,
    /// Where someone has to be for that.
    pub area: Option<Cuboid>,
    pub dimension: Option<String>,
    pub spot: Spot,
}

impl Order {
    pub fn new(spot: Spot) -> Self {
        Order {
            name: "",
            to: None,
            runner: None,
            moved: None,
            when: Vec::new(),
            area: None,
            dimension: None,
            spot,
        }
    }

    /// Whom `selector` finds, which for `@s` is whoever runs the command.
    pub fn runs_as(&self, selector: String) -> String {
        match (&self.runner, selector.strip_prefix("@s")) {
            (Some(runner), Some("")) => runner.clone(),
            (Some(runner), Some(filter)) => format!("{runner} that is @s{filter}"),
            _ => selector,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Step {
    Thing(Thing),
    Item(Item),
    /// A line of a function.
    Line(u32),
    Order(Box<Order>),
    /// A click on these words.
    Click(String),
}

/// The outermost step first.
pub(super) type Trail = Arc<[Step]>;

/// The innermost command on the way.
pub(super) fn order(trail: &[Step]) -> Option<&Order> {
    trail.iter().rev().find_map(|step| match step {
        Step::Order(order) => Some(&**order),
        _ => None,
    })
}

/// What a selector asks for: with `type`, the `villager` of
/// `@e[type=villager,name=!Bob]`.
pub(super) fn option<'s>(selector: &'s str, key: &str) -> Option<&'s str> {
    options(selector, key).next()?
}

/// Each time a selector asks for `key`, with `None` for what it doesn't want.
pub(super) fn options<'s>(selector: &'s str, key: &str) -> impl Iterator<Item = Option<&'s str>> {
    let (_, options) = selector.split_once('[').unwrap_or_default();
    options.split([',', ']']).filter_map(move |option| {
        let value = option.trim().strip_prefix(key)?.trim_start();
        let value = value.strip_prefix('=')?.trim();
        Some((!value.starts_with('!')).then(|| value.trim_matches(['"', '\''])))
    })
}

/// What a command, a file or a block starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Started {
    /// A function, or with a `#` a tag of them.
    Function(String),
    /// Command blocks in or beside these blocks: a redstone block put there,
    /// or a block told to run.
    Power(Cuboid),
    Advancement(String),
    Dialog(String),
    /// `/trigger`, by its objective.
    Trigger(String),
    LootTable(String),
}

#[derive(Clone, Debug)]
pub(super) struct Start {
    pub what: Started,
    /// Ticks until then; `None` when a macro says how many.
    pub after: Option<u32>,
    pub trail: Trail,
}

/// `10`, `10t`, `3s`, `0.5d`.
pub(super) fn ticks(time: &str) -> Option<u32> {
    let (number, unit) = match time.as_bytes().last()? {
        b't' => (&time[..time.len() - 1], 1.0),
        b's' => (&time[..time.len() - 1], 20.0),
        b'd' => (&time[..time.len() - 1], 24_000.0),
        _ => (time, 1.0),
    };
    let ticks = (number.parse::<f64>().ok()? * unit).round();
    (0.0..=f64::from(u32::MAX))
        .contains(&ticks)
        .then_some(ticks as u32)
}

/// A piece of a command short enough to read in passing.
pub(super) fn brief(text: &str, limit: usize) -> String {
    let mut words = String::with_capacity(text.len().min(limit) + 3);
    for word in text.split_whitespace() {
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(word);
        if words.len() > limit {
            break;
        }
    }
    match words.char_indices().nth(limit) {
        Some((end, _)) => {
            words.truncate(end);
            words.push('…');
        }
        None if words.len() < text.trim().len() && words.len() > limit => words.push('…'),
        None => {}
    }
    words
}
