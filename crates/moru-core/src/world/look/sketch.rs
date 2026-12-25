//! What a visitor keeps of the places it walks through when someone wants to
//! see them: a sign's side, a book, an item, with the texts in it.

use super::Align;
use super::runs::Runs;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::Parse;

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
    },
    /// What a command shows: what its row is called by, and who runs it.
    Message {
        key: String,
        runner: Option<String>,
    },
    /// Anything else with a text.
    Alone,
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
        let align = align.as_ref().map(N::string).transpose()?.flatten();
        Ok(Panel {
            width: number(width).map_or(own.width, |width| width.clamp(1, 1 << 20) as u32),
            align: match align.as_deref() {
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
    /// The name of a container, in its window.
    Window,
    Text,
}

#[derive(Clone, Debug)]
pub(in crate::world) struct Words {
    pub stands: Stands,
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
    pub words: Vec<Words>,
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
    /// The next name is an item's own.
    pub own_name: bool,
}

impl Sketches {
    pub fn enter(&mut self, mut frame: Frame) {
        match &mut frame {
            Frame::Sign { dye, .. } => *dye = std::mem::take(&mut self.dye),
            Frame::Thing { block, panel, .. } => {
                *block = self.block.take();
                *panel = std::mem::take(&mut self.panel);
            }
            _ => {}
        }
        self.all.push(Sketch {
            frame,
            inside: self.open.last().copied(),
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

    pub fn put(&mut self, words: Words) {
        match self.open.last() {
            Some(open) => self.all[*open].words.push(words),
            None => {
                self.enter(Frame::Alone);
                self.leave();
                self.all.last_mut().expect("one was entered").words = vec![words];
            }
        }
    }

    /// Where the text met by `number` is: its place, and which of the words
    /// there it is or belongs to.
    pub fn find(&self, number: usize) -> Option<(usize, usize)> {
        self.all.iter().enumerate().find_map(|(place, sketch)| {
            let mut words = sketch.words.iter();
            let at = words.position(|words| words.sites.contains(&Some(number)))?;
            Some((place, at))
        })
    }
}
