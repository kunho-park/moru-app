//! What stands where in a chunk, as far as text depends on it: what kind of
//! command block one is, the redstone that starts it, and which way a sign
//! faces. Names since Java 1.13, numbers before.
//! https://minecraft.wiki/w/Chunk_format

use std::borrow::Cow;

use super::nbt::Tag;

/// 20w17a, Java 1.16: a long holds whole block states only.
const WHOLE_STATES: i32 = 2529;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Side {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Side {
    pub const ALL: [Side; 6] = [
        Side::Down,
        Side::Up,
        Side::North,
        Side::South,
        Side::West,
        Side::East,
    ];
    pub const AROUND: [Side; 4] = [Side::North, Side::South, Side::West, Side::East];

    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "down" => Side::Down,
            "up" => Side::Up,
            "north" => Side::North,
            "south" => Side::South,
            "west" => Side::West,
            "east" => Side::East,
            _ => return None,
        })
    }

    /// The horizontal sides as the data of diodes counted them.
    fn quarter(data: u8) -> Self {
        [Side::South, Side::West, Side::North, Side::East][usize::from(data & 3)]
    }

    pub fn opposite(self) -> Self {
        match self {
            Side::Down => Side::Up,
            Side::Up => Side::Down,
            Side::North => Side::South,
            Side::South => Side::North,
            Side::West => Side::East,
            Side::East => Side::West,
        }
    }

    pub fn of(self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        match self {
            Side::Down => [x, y - 1, z],
            Side::Up => [x, y + 1, z],
            Side::North => [x, y, z - 1],
            Side::South => [x, y, z + 1],
            Side::West => [x - 1, y, z],
            Side::East => [x + 1, y, z],
        }
    }

    pub fn is_level(self) -> bool {
        !matches!(self, Side::Down | Side::Up)
    }
}

/// How a command block runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runs {
    Once,
    Always,
    InChain,
}

/// What someone or something in the world sets off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Trigger {
    Button,
    Lever,
    Plate,
    Tripwire,
    Daylight,
    TrappedChest,
    Target,
    Sculk,
}

impl Trigger {
    pub fn name(self) -> &'static str {
        match self {
            Trigger::Button => "button",
            Trigger::Lever => "lever",
            Trigger::Plate => "pressure_plate",
            Trigger::Tripwire => "tripwire",
            Trigger::Daylight => "daylight_detector",
            Trigger::TrappedChest => "trapped_chest",
            Trigger::Target => "target",
            Trigger::Sculk => "sculk_sensor",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    /// Nothing a signal gets through, as far as is known.
    Other,
    /// A full block, which passes a signal on to what is beside it.
    Solid,
    /// The sides it points to, when its state says so.
    Wire(Option<[bool; 4]>),
    /// A repeater or a comparator: the side it reads, and how many ticks it
    /// takes.
    Diode {
        reads: Side,
        ticks: u8,
        compares: bool,
    },
    /// A redstone block.
    Power,
    Trigger {
        kind: Trigger,
        /// The side of the block it is on.
        on: Side,
    },
    Command {
        runs: Runs,
        faces: Side,
        conditional: bool,
    },
    /// The side its front looks to; `None` for one that hangs from above.
    Sign(Option<Side>),
}

impl Cell {
    /// Whether it is worth keeping for the wiring.
    pub fn wired(self) -> bool {
        !matches!(self, Cell::Other | Cell::Solid | Cell::Sign(_))
    }

    /// Whether a signal goes through to what is beside it.
    pub fn conducts(self) -> bool {
        matches!(self, Cell::Solid | Cell::Command { .. })
    }
}

/// Full blocks by what is in their names; what is not here is taken for one
/// that lets no signal through.
const SOLID: [&str; 40] = [
    "stone",
    "deepslate",
    "granite",
    "diorite",
    "andesite",
    "planks",
    "_log",
    "_wood",
    "_stem",
    "_hyphae",
    "_ore",
    "wool",
    "concrete",
    "terracotta",
    "brick",
    "dirt",
    "sand",
    "gravel",
    "clay",
    "netherrack",
    "obsidian",
    "prismarine",
    "basalt",
    "tuff",
    "calcite",
    "bedrock",
    "bookshelf",
    "pumpkin",
    "melon",
    "lamp",
    "purpur",
    "quartz",
    "mycelium",
    "podzol",
    "soul_soil",
    "jukebox",
    "copper",
    "packed_ice",
    "blue_ice",
    "_block",
];
const NOT_SOLID: [&str; 41] = [
    "slab",
    "stairs",
    "wall",
    "fence",
    "door",
    "button",
    "plate",
    "sign",
    "banner",
    "carpet",
    "leaves",
    "glass",
    "pane",
    "torch",
    "lantern",
    "rail",
    "bars",
    "slime_block",
    "honey_block",
    "piston",
    "pointed",
    "bud",
    "cluster",
    "chest",
    "egg",
    "head",
    "skull",
    "pot",
    "grate",
    "bulb",
    "rod",
    "chain",
    "glowstone",
    "grindstone",
    "stonecutter",
    "redstone_wire",
    "stem_",
    "attached",
    "melon_stem",
    "pumpkin_stem",
    "golem",
];

fn is_solid(name: &str) -> bool {
    SOLID.iter().any(|part| name.contains(part))
        && !NOT_SOLID.iter().any(|part| name.contains(part))
}

/// The name of a block in a palette, and its properties. Java 26.3 has the
/// name alone for one without any.
pub(super) fn named(entry: Tag<'_>) -> Option<(Cow<'_, str>, Option<Tag<'_>>)> {
    let entry = entry.unwrapped();
    let name = entry.get(b"Name").or(entry.get(b"id")).unwrap_or(entry);
    let properties = entry.get(b"Properties").or(entry.get(b"properties"));
    Some((name.string()?, properties))
}

fn state(entry: Tag<'_>) -> Cell {
    let Some((name, properties)) = named(entry) else {
        return Cell::Other;
    };
    let name = name.strip_prefix("minecraft:").unwrap_or(&name);
    let property = |key: &[u8]| {
        properties
            .and_then(|properties| properties.get(key))
            .and_then(Tag::string)
    };
    let is = |key: &[u8], value: &str| property(key).as_deref() == Some(value);
    let facing = || property(b"facing").and_then(|side| Side::named(&side));
    // What it is attached to: the wall behind it, or above or below.
    let on = || match property(b"face").as_deref() {
        Some("floor") => Side::Down,
        Some("ceiling") => Side::Up,
        _ => facing().map_or(Side::Down, Side::opposite),
    };
    let trigger = |kind, on| Cell::Trigger { kind, on };
    match name {
        "redstone_wire" => {
            Cell::Wire(Some(Side::AROUND.map(|side| {
                !matches!(property(side_key(side)).as_deref(), Some("none"))
            })))
        }
        "repeater" => Cell::Diode {
            reads: facing().unwrap_or(Side::North),
            ticks: 2 * property(b"delay").and_then(|n| n.parse().ok()).unwrap_or(1),
            compares: false,
        },
        "comparator" => Cell::Diode {
            reads: facing().unwrap_or(Side::North),
            ticks: 2,
            compares: true,
        },
        "redstone_block" => Cell::Power,
        "lever" => trigger(Trigger::Lever, on()),
        "tripwire_hook" => trigger(Trigger::Tripwire, on()),
        "daylight_detector" => trigger(Trigger::Daylight, Side::Down),
        "trapped_chest" => trigger(Trigger::TrappedChest, Side::Down),
        "target" => trigger(Trigger::Target, Side::Down),
        "sculk_sensor" | "calibrated_sculk_sensor" => trigger(Trigger::Sculk, Side::Down),
        "command_block" | "repeating_command_block" | "chain_command_block" => Cell::Command {
            runs: match name {
                "command_block" => Runs::Once,
                "repeating_command_block" => Runs::Always,
                _ => Runs::InChain,
            },
            faces: facing().unwrap_or(Side::North),
            conditional: is(b"conditional", "true"),
        },
        _ if name.ends_with("_button") => trigger(Trigger::Button, on()),
        _ if name.ends_with("_pressure_plate") => trigger(Trigger::Plate, Side::Down),
        _ if name.ends_with("_wall_sign") || name.ends_with("_wall_hanging_sign") => {
            Cell::Sign(facing())
        }
        "wall_sign" => Cell::Sign(facing()),
        _ if name == "sign" || name.ends_with("_sign") => Cell::Sign(
            property(b"rotation")
                .and_then(|n| n.parse::<u8>().ok())
                .map(rotated),
        ),
        _ if is_solid(name) => Cell::Solid,
        _ => Cell::Other,
    }
}

fn side_key(side: Side) -> &'static [u8] {
    match side {
        Side::North => b"north",
        Side::South => b"south",
        Side::West => b"west",
        _ => b"east",
    }
}

/// A standing sign turns in sixteenths, from south over west.
fn rotated(sixteenths: u8) -> Side {
    Side::quarter((sixteenths.wrapping_add(2) & 15) / 4)
}

/// A block as it was before Java 1.13.
fn numbered(id: u16, data: u8) -> Cell {
    // Where a lever or a button is attached.
    let on = match data & 7 {
        0 | 7 => Side::Up,
        1 => Side::West,
        2 => Side::East,
        3 => Side::North,
        4 => Side::South,
        _ => Side::Down,
    };
    let trigger = |kind, on| Cell::Trigger { kind, on };
    let facing = Side::ALL[usize::from(data & 7).min(5)];
    match id {
        55 => Cell::Wire(None),
        93 | 94 => Cell::Diode {
            reads: Side::quarter(data),
            ticks: 2 * ((data >> 2) + 1),
            compares: false,
        },
        149 | 150 => Cell::Diode {
            reads: Side::quarter(data),
            ticks: 2,
            compares: true,
        },
        152 => Cell::Power,
        69 => trigger(Trigger::Lever, on),
        77 | 143 => trigger(Trigger::Button, on),
        70 | 72 | 147 | 148 => trigger(Trigger::Plate, Side::Down),
        131 => trigger(Trigger::Tripwire, Side::quarter(data).opposite()),
        146 => trigger(Trigger::TrappedChest, Side::Down),
        151 | 178 => trigger(Trigger::Daylight, Side::Down),
        137 | 210 | 211 => Cell::Command {
            runs: match id {
                137 => Runs::Once,
                210 => Runs::Always,
                _ => Runs::InChain,
            },
            faces: facing,
            conditional: data & 8 != 0,
        },
        63 => Cell::Sign(Some(rotated(data & 15))),
        68 => Cell::Sign(Some(facing).filter(|side| side.is_level())),
        1..=5
        | 7
        | 12..=17
        | 19
        | 21..=22
        | 24..=25
        | 35
        | 41..=43
        | 45
        | 47..=49
        | 56..=58
        | 73..=74
        | 80
        | 82
        | 84
        | 86..=88
        | 91
        | 97..=100
        | 103
        | 110
        | 112
        | 121
        | 123..=125
        | 129
        | 133
        | 153
        | 155
        | 159
        | 162
        | 168
        | 170
        | 172..=174
        | 179
        | 181
        | 201..=202
        | 204
        | 206
        | 213..=216
        | 235..=252 => Cell::Solid,
        _ => Cell::Other,
    }
}

enum States<'a> {
    Named {
        palette: Vec<Cell>,
        /// Big-endian longs.
        data: &'a [u8],
        bits: usize,
        whole: bool,
    },
    Numbered {
        blocks: &'a [u8],
        data: &'a [u8],
        more: Option<&'a [u8]>,
    },
}

impl States<'_> {
    /// Where the block at `index` is in the palette.
    fn place(&self, index: usize) -> usize {
        let States::Named {
            data, bits, whole, ..
        } = self
        else {
            return 0;
        };
        let long = |at: usize| {
            data.get(8 * at..8 * at + 8).map_or(0, |bytes| {
                u64::from_be_bytes(bytes.try_into().expect("eight bytes"))
            })
        };
        let (at, from) = if *whole {
            let each = 64 / bits;
            (index / each, (index % each) * bits)
        } else {
            (index * bits / 64, index * bits % 64)
        };
        let mut state = long(at) >> from;
        if from + bits > 64 {
            state |= long(at + 1) << (64 - from);
        }
        (state & ((1 << bits) - 1)) as usize
    }
}

/// 16 × 16 × 16 blocks.
pub(super) struct Section<'a> {
    y: i32,
    states: States<'a>,
}

impl<'a> Section<'a> {
    fn read(section: Tag<'a>, version: i32) -> Option<Self> {
        let y = i32::try_from(section.get(b"Y")?.number()?).ok()?;
        if let Some(blocks) = section.get(b"Blocks").map(Tag::array) {
            let data = section.get(b"Data")?.array();
            return (blocks.len() == 4096 && data.len() == 2048).then_some(Section {
                y,
                states: States::Numbered {
                    blocks,
                    data,
                    more: section
                        .get(b"Add")
                        .map(Tag::array)
                        .filter(|more| more.len() == 2048),
                },
            });
        }
        let states = section.get(b"block_states");
        let (palette, data) = match states {
            Some(states) => (states.get(b"palette")?, states.get(b"data")),
            None => (section.get(b"Palette")?, section.get(b"BlockStates")),
        };
        let palette: Vec<Cell> = palette.list().map(state).collect();
        let bits = (usize::BITS - palette.len().saturating_sub(1).leading_zeros()).max(4) as usize;
        Some(Section {
            y,
            states: States::Named {
                palette,
                data: data.map_or(&[], Tag::array),
                bits,
                whole: version >= WHOLE_STATES,
            },
        })
    }

    fn cell(&self, index: usize) -> Cell {
        let nibble = |half: &[u8]| (half[index / 2] >> (4 * (index % 2))) & 15;
        match &self.states {
            States::Numbered { blocks, data, more } => {
                let more = more.map_or(0, nibble);
                numbered(
                    u16::from(blocks[index]) | (u16::from(more) << 8),
                    nibble(data),
                )
            }
            states @ States::Named { palette, .. } => {
                let state = states.place(index);
                palette.get(state).copied().unwrap_or(Cell::Other)
            }
        }
    }

    /// Whether it can hold any wiring at all, without looking at each block.
    fn may_be_wired(&self) -> bool {
        match &self.states {
            States::Named { palette, .. } => palette.iter().any(|cell| cell.wired()),
            States::Numbered { .. } => true,
        }
    }
}

/// The name of the block at `at` in the chunk with this `root`. The numbers of
/// old are only known for signs.
pub(super) fn name_at(root: Tag<'_>, at: [i32; 3]) -> Option<String> {
    let version = root.get(b"DataVersion").and_then(Tag::int).unwrap_or(0);
    let level = root.get(b"Level").unwrap_or(root);
    let sections = level.get(b"sections").or_else(|| level.get(b"Sections"))?;
    let y = i64::from(at[1] >> 4);
    let section = sections
        .list()
        .find(|section| section.get(b"Y").and_then(Tag::number) == Some(y))?;
    match &Section::read(section, version)?.states {
        States::Numbered { blocks, .. } => match blocks[index(at)] {
            63 => Some("standing_sign".to_owned()),
            68 => Some("wall_sign".to_owned()),
            _ => None,
        },
        states @ States::Named { .. } => {
            let palette = match section.get(b"block_states") {
                Some(states) => states.get(b"palette")?,
                None => section.get(b"Palette")?,
            };
            let (name, _) = named(palette.list().nth(states.place(index(at)))?)?;
            Some(name.into_owned())
        }
    }
}

/// The blocks of one chunk.
pub(super) struct Blocks<'a>(Vec<Section<'a>>);

/// The wiring of a section, and which of its blocks a signal goes through.
#[derive(Debug)]
pub(super) struct Wired {
    /// Its lowest corner, in sections.
    pub at: [i32; 3],
    pub cells: Vec<(u16, Cell)>,
    pub solid: Box<[u64; 64]>,
}

/// Where a block is in its section.
pub(super) fn index([x, y, z]: [i32; 3]) -> usize {
    (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize
}

impl<'a> Blocks<'a> {
    /// `root` is a chunk's, `version` the game's it was saved by.
    pub fn new(root: Tag<'a>, version: i32) -> Self {
        let level = root.get(b"Level").unwrap_or(root);
        let sections = level.get(b"sections").or_else(|| level.get(b"Sections"));
        Blocks(
            sections
                .into_iter()
                .flat_map(Tag::list)
                .filter_map(|section| Section::read(section, version))
                .collect(),
        )
    }

    pub fn at(&self, at: [i32; 3]) -> Cell {
        self.0
            .iter()
            .find(|section| section.y == at[1] >> 4)
            .map_or(Cell::Other, |section| section.cell(index(at)))
    }

    /// Every section with wiring in the chunk at `x` and `z`.
    pub fn wiring(&self, x: i32, z: i32) -> Vec<Wired> {
        let mut wired = Vec::new();
        for section in self.0.iter().filter(|section| section.may_be_wired()) {
            let mut cells = Vec::new();
            let mut solid = Box::new([0u64; 64]);
            for index in 0..4096 {
                let cell = section.cell(index);
                if cell.wired() {
                    cells.push((index as u16, cell));
                } else if cell == Cell::Solid {
                    solid[index / 64] |= 1 << (index % 64);
                }
            }
            if !cells.is_empty() {
                wired.push(Wired {
                    at: [x, section.y, z],
                    cells,
                    solid,
                });
            }
        }
        wired
    }
}
