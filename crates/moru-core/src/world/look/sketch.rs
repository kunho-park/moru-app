//! What a visitor keeps of the places it walks through when someone wants to
//! see them: a sign's side, a book, an item, with the texts in it.

use std::mem;

use super::Align;
use super::advancement::Shown;
use super::board::Scoreboard;
use super::dialog::Dialogue;
use super::runs::{Run, Runs, Said};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse};
use crate::world::visit::{SiteId, id_of};

/// A place a player looks at as one, and what its file says of its looks.
#[derive(Clone, Debug)]
pub(in crate::world) enum Frame {
    /// A block or an entity: its ID, and what block that is where its file
    /// says so somewhere else.
    Thing {
        id: String,
        block: Option<String>,
        panel: Panel,
    },
    Sign {
        id: String,
        back: bool,
        dye: Dye,
    },
    Book {
        signed: bool,
        generation: u8,
        pages: usize,
    },
    Item {
        id: String,
        /// `rare`, when it says so itself.
        rarity: Option<String>,
        enchanted: bool,
    },
    /// What a command shows: what its row is called by, who runs it, whom it
    /// is for, on what conditions, and which boss bar it is about.
    Message {
        key: String,
        runner: Option<String>,
        to: Option<String>,
        when: Vec<String>,
        bar: Option<String>,
    },
    /// A boss bar in the file of the world.
    Bar {
        color: Option<String>,
        overlay: Option<String>,
    },
    Board(Box<Scoreboard>),
    /// What a command puts where a score is.
    Number,
    Dialog(Box<Dialogue>),
    Advancement(Shown),
    /// A map item, with the names of the banners that are marked on it.
    Map,
    /// Anything else with a text.
    Alone,
}

impl Frame {
    pub fn item(id: &str) -> Self {
        Frame::Item {
            id: id.to_owned(),
            rarity: None,
            enchanted: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::world) struct Dye {
    pub color: Option<String>,
    pub glowing: bool,
}

/// What a text display says of its text besides it.
#[derive(Clone, Debug)]
pub(in crate::world) struct Panel {
    pub width: u32,
    pub align: Align,
    /// Its colour, with how much of it is there in the first of four bytes.
    pub background: u32,
    pub opacity: u8,
    pub shadow: bool,
    pub see_through: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Panel {
            width: 200,
            align: Align::Center,
            background: 0x4000_0000,
            opacity: 255,
            shadow: false,
            see_through: false,
        }
    }
}

impl Panel {
    /// A quarter of black, which players can change in their settings.
    const OF_PLAYERS: u32 = 0x3f00_0000;

    pub fn of<N: Node>(display: N) -> Parse<Self> {
        let [width, align, background, players, opacity, shadow, through] = display.fields([
            "line_width",
            "alignment",
            "background",
            "default_background",
            "text_opacity",
            "shadow",
            "see_through",
        ])?;
        let number = |field: Option<N>| field.and_then(N::number);
        let own = Panel::default();
        Ok(Panel {
            width: number(width).map_or(own.width, |width| width.clamp(1, 1 << 20) as u32),
            align: match id_of(&align)?.as_deref() {
                Some("left") => Align::Left,
                Some("right") => Align::Right,
                _ => Align::Center,
            },
            background: match players.is_some_and(N::is_true) {
                true => Panel::OF_PLAYERS,
                false => number(background).map_or(own.background, |color| color as u32),
            },
            // The least the game knows is all of it.
            opacity: match number(opacity).map_or(own.opacity, |opacity| opacity as u8) {
                0..4 => 255,
                opacity => opacity,
            },
            shadow: shadow.is_some_and(N::is_true),
            see_through: through.is_some_and(N::is_true),
        })
    }
}

/// How a text stands in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum Stands {
    /// Of a sign or a lore, from 0.
    Line(usize),
    /// Of a book, from 1.
    Page(usize),
    Title,
    Author,
    Name,
    /// The name an item has until someone gives it another.
    ItemName,
    /// Whose head an item is.
    Owner,
    /// What the tooltip of an item says above its lore, and below it.
    Description,
    Modifier,
    /// The name of a container, in its window.
    Window,
    /// In the air.
    Display,
    /// Someone with a score.
    Holder,
    Text,
}

#[derive(Clone, Debug)]
pub(in crate::world) struct Words {
    pub stands: Stands,
    /// Where its component starts in the document.
    pub at: usize,
    pub runs: Runs,
    /// Where the pieces of the text start, then those of each text beside it.
    pub pieces: Vec<Vec<usize>>,
    /// The number each of these was met by, for one with words.
    pub sites: Vec<Option<usize>>,
}

#[derive(Clone, Debug)]
pub(in crate::world) struct Sketch {
    pub frame: Frame,
    /// The one it is in.
    pub inside: Option<usize>,
    /// Its block, and its line of a function.
    pub at: Option<[i32; 3]>,
    pub line: Option<u32>,
    pub words: Vec<Words>,
}

/// A text of a document that is to be seen: its place, which of the words
/// there it is or belongs to, and which of their tooltips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::world) struct Asked {
    pub place: usize,
    pub words: usize,
    pub hover: Option<usize>,
}

/// A text that has the line `key` of a language file in it.
#[derive(Debug)]
pub(in crate::world) struct Ask {
    pub key: String,
    /// The document, and the chunk of it.
    pub id: SiteId,
    pub asked: Asked,
}

/// The places of a document in the order they are entered, which is the same
/// in a copy of it.
#[derive(Debug, Default)]
pub(in crate::world) struct Sketches {
    pub all: Vec<Sketch>,
    open: Vec<usize>,
    /// What the next sign's text is dyed.
    pub dye: Dye,
    /// What block the next thing is, and what it says of its text.
    pub block: Option<String>,
    pub panel: Panel,
    /// How the next name stands, when that is no [`Stands::Name`].
    pub next: Option<Stands>,
    /// The boss bar the next command is about.
    pub bar: Option<String>,
}

impl Sketches {
    pub fn enter(&mut self, mut frame: Frame, at: Option<[i32; 3]>, line: Option<u32>) {
        match &mut frame {
            Frame::Sign { dye, .. } => *dye = mem::take(&mut self.dye),
            Frame::Thing { block, panel, .. } => {
                *block = self.block.take();
                *panel = mem::take(&mut self.panel);
            }
            Frame::Message { bar, .. } => *bar = self.bar.take(),
            _ => {}
        }
        self.all.push(Sketch {
            frame,
            inside: self.open.last().copied(),
            at,
            line,
            words: Vec::new(),
        });
        self.open.push(self.all.len() - 1);
    }

    pub fn leave(&mut self) {
        self.open.pop();
    }

    /// The place being read.
    pub fn now(&mut self) -> Option<&mut Frame> {
        let open = *self.open.last()?;
        Some(&mut self.all[open].frame)
    }

    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    /// Whether what is being read is such a place already.
    pub fn is_in(&self, frame: &Frame) -> bool {
        let same =
            |open: &usize| mem::discriminant(&self.all[*open].frame) == mem::discriminant(frame);
        self.open.last().is_some_and(same)
    }

    pub fn put(&mut self, words: Words) {
        let open = *self.open.last().expect("words are in a place");
        self.all[open].words.push(words);
    }

    /// Keep what the item being read says of the colour of its name.
    pub fn shine<N: Node>(&mut self, component: &str, value: N) -> Parse<()> {
        let Some(Frame::Item {
            rarity, enchanted, ..
        }) = self.now()
        else {
            return Ok(());
        };
        match component {
            "rarity" => *rarity = id_of(&Some(value))?,
            "ench" | "Enchantments" | "enchantments" => {
                let [levels] = value.fields(["levels"])?;
                let of = levels.unwrap_or(value);
                let mut found = false;
                match of.kind() {
                    Kind::List => of.items(&mut |_| {
                        found = true;
                        Ok(())
                    })?,
                    _ => of.members(&mut |_, _| {
                        found = true;
                        Ok(())
                    })?,
                }
                *enchanted |= found;
            }
            _ => {}
        }
        Ok(())
    }

    /// Where the text met by `number` is.
    pub fn find(&self, number: usize) -> Option<Asked> {
        self.all.iter().enumerate().find_map(|(place, sketch)| {
            let is = |site: &Option<usize>| *site == Some(number);
            let mut words = sketch.words.iter().enumerate();
            let (index, words) = words.find(|(_, words)| words.sites.iter().any(is))?;
            // One beside it, which may be in a tooltip.
            let flow = words.sites.iter().position(is).filter(|flow| *flow > 0);
            let pieces = flow.and_then(|flow| words.pieces.get(flow));
            let hover = pieces.and_then(|pieces| {
                let mut hovers = words.runs.hovers.iter();
                hovers.position(|runs| runs.iter().any(|run| pieces.contains(&run.at)))
            });
            Some(Asked {
                place,
                words: index,
                hover,
            })
        })
    }

    /// Every translation the texts of the document `id` ask for.
    pub fn asks(&self, id: SiteId) -> Vec<Ask> {
        fn keys(runs: &[Run], found: &mut dyn FnMut(&str)) {
            for run in runs {
                if let Said::Translation { key, with, .. } = &run.said {
                    found(key);
                    for runs in with {
                        keys(runs, found);
                    }
                }
            }
        }
        let mut asks = Vec::new();
        for (place, sketch) in self.all.iter().enumerate() {
            for (words, of) in sketch.words.iter().enumerate() {
                let hovers = of.runs.hovers.iter().enumerate();
                let hovers = hovers.map(|(hover, runs)| (Some(hover), runs));
                for (hover, runs) in [(None, &of.runs.shown)].into_iter().chain(hovers) {
                    let asked = Asked {
                        place,
                        words,
                        hover,
                    };
                    let mut ask = |key: &str| {
                        let key = key.to_owned();
                        asks.push(Ask { key, id, asked });
                    };
                    keys(runs, &mut ask);
                }
            }
        }
        asks
    }
}

/// The ID of an item, which may be all there is of it. Before Java 1.20.5 the
/// icon of an advancement had it in `item`.
pub(super) fn item_id<N: Node>(item: N) -> Parse<Option<String>> {
    let [id, old] = item.fields(["id", "item"])?;
    id_of(&id.or(old).or(Some(item)))
}
