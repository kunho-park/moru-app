//! Every place in a save where a player meets text, and every place a command
//! or a trade compares one. The same walk finds the text and puts the
//! translations in, so nothing is ever written where nothing was read.
//! https://minecraft.wiki/w/Block_entity_format
//! https://minecraft.wiki/w/Entity_format
//! https://minecraft.wiki/w/Data_component_format

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use super::blocks::{self, Blocks, Cell, Side, Wired};
use super::document::{At, Edits, HasEdits, Located, Text};
use super::flow::{self, Beside};
use super::graph::line;
use super::look::advancement::Shown;
use super::look::board::Scoreboard;
use super::look::dialog::Dialogue;
use super::look::runs::{Run, Runs};
use super::look::sketch::{Ask, Dye, Frame, Panel, Sketches, Stands, Words};
use super::nbt::{LIST, Tag};
use super::patch::mark;
use super::pictures::{Framed, Framing, is_frame, is_map_item};
use super::place::{
    self, Cuboid, Item, Order, Spot, Start, Started, Step, Thing, Trail, brief, option,
};
use super::plan::{Reason, prose};
use super::resources::{Resources, is_games};
use super::scores::{Does, Score, is_account, on_a_list};
use super::sentence::Part;
use super::slots::{Slot, Use};
use super::text::{
    Answer, Answers, Board, Class, Named, NewLine, SIGN_LINES, Unit, is_tag, slug, worded,
};
use super::typed::{self, Added, Element, Kept, Letter, Look, Puts, Spelled, is_word, letters_of};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{self, Kind, Parse};

/// 25w02a, Java 1.21.5: components in NBT are NBT, no longer JSON in strings.
pub(super) const DIRECT_COMPONENTS: i32 = 4298;
/// 17w45a, Java 1.13: the new command syntax.
pub(super) const NEW_COMMANDS: i32 = 1444;
/// Java 1.20.5, whose heads can only have names of accounts.
const CHECKED_PROFILES: i32 = 3837;
/// What Java 1.8 to 1.12 wrote for a line of a sign without a component, and
/// every version since reads as one.
const NOTHING: &str = "null";
/// What the game's ending calls the player.
const PLAYER: &str = "PLAYERNAME";
/// In the middle, and how the credits of old have a name below what its owner
/// did.
const CENTRED: &str = "[C]";
const CREDITED: &str = "§f          ";
/// Deeper than any real item, entity or text nests.
const MAX_DEPTH: usize = 96;
pub(super) const TOO_DEEP: &str = "nested too deep";
/// As much of a button's words, and of a command, as tells which one it is.
const CLICKED_CHARS: usize = 40;
const COMMAND_CHARS: usize = 120;

/// Which list of rows a text goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Lane {
    Names,
    Items,
    Books,
    Signs,
    Displays,
    Commands,
    Functions,
    Advancements,
    Dialogs,
    Descriptions,
    Level,
    Storage,
    Resources,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    /// A player can read it.
    Shown,
    /// It only has to keep up with the rest: a marker's name, the map
    /// maker's own pockets, a pattern in a command.
    Follows,
    /// A component in command storage, which may be anything's name.
    Loose,
    /// A plain string that is text only when showing it is all that is done
    /// with it.
    Kept,
    /// Whoever has a score: a player reads the name while the sidebar shows
    /// the objective.
    Scored,
    /// One letter of a line that commands put together.
    Letter,
}

/// The document being read, and which of its texts one is: the same every
/// time the document is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct SiteId {
    /// Index into the save's files.
    pub file: usize,
    /// Index in a zipped data pack.
    pub member: usize,
    pub chunk: usize,
    pub number: usize,
}

/// One unit where it was met.
#[derive(Debug)]
pub(super) struct Site {
    pub id: SiteId,
    pub unit: Unit,
    pub lane: Lane,
    pub key: String,
    pub at: Option<[i32; 3]>,
    pub role: Role,
    /// A command, a trade or a predicate matches things by this text.
    pub compared: bool,
    /// Which of the document's books a title or a page is from.
    pub book: usize,
    /// How the reader got to it.
    pub trail: Trail,
    /// What it is to the text it stands beside.
    pub beside: Option<Beside>,
    /// Whether its pieces can change places, all but the first of a line.
    pub moves: bool,
    /// Where a [`Role::Kept`] one is kept.
    pub slot: Option<Slot>,
    /// What a [`Role::Scored`] one has.
    pub score: Option<Score>,
    /// What a [`Role::Letter`] one is put into.
    pub adds: Option<Added>,
}

impl Site {
    /// Whether it is kept for something, and nobody knows what.
    pub fn passed_on(&self) -> bool {
        self.role == Role::Kept && !matches!(self.slot, Some(Slot::Title(_)))
    }
}

/// Words moru can't translate, and where they are.
#[derive(Clone, Debug)]
pub(super) struct Lost {
    pub text: String,
    pub lane: Lane,
    pub area: String,
    pub key: String,
}

/// A command block, by what its chunk says of it.
#[derive(Clone, Debug)]
pub(super) struct CommandAt {
    pub at: [i32; 3],
    pub cell: Cell,
    /// It needs no redstone.
    pub always: bool,
    /// Its command, short.
    pub says: String,
    /// What the command tests, when that is all it does.
    pub test: Option<(Vec<String>, Option<Cuboid>)>,
    /// Tells its command from any other.
    pub mark: u128,
}

/// What reading a document turned up.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub sites: Vec<Site>,
    /// Names selectors and locks look for; `false` where they can't be
    /// written in another language.
    pub wanted: Vec<(String, bool)>,
    /// Names chat shows in front of what a command says as those who have
    /// them.
    pub speakers: Vec<String>,
    /// Strings in commands and storage whose use can't be known.
    pub strays: Vec<Lost>,
    /// Texts no translation can take the place of.
    pub stays: Vec<(Lost, Reason)>,
    /// Commands and files this reader can't follow.
    pub unread: Vec<Lost>,
    /// Units whose translation had no valid spelling where they stand.
    pub refused: Vec<Unit>,
    /// What becomes of the words in a slot.
    pub uses: Vec<(Slot, Use)>,
    pub starts: Vec<Start>,
    pub commands: Vec<CommandAt>,
    pub wired: Vec<Wired>,
    /// Which way the signs with text look.
    pub faces: Vec<([i32; 3], Option<Side>)>,
    /// Objectives the sidebar shows, now or later.
    pub sidebar: Vec<String>,
    /// How its places look, when someone wants to see one.
    pub sketches: Option<Sketches>,
    /// The lines of language files its texts have in them, when someone wants
    /// to know.
    pub asks: Vec<Ask>,
    /// Map items that are here or that something here makes, by number;
    /// `None` for one that is picked while the map is played.
    pub maps: Vec<Option<i32>>,
    /// What its commands do about frames with map items.
    pub frames: Vec<Framing>,
}

/// Gives the pieces of a text new ones. It hears what the text is to its
/// message, and whether the pieces can change places.
type Choose<'c> = dyn FnMut(Vec<Part>, Option<Beside>, bool) -> Option<NewLine> + 'c;

impl Found {
    /// Whether a translation can change something here.
    pub fn changes(&self) -> bool {
        let text = |site: &Site| site.adds.as_ref().is_none_or(|adds| adds.letter.is_some());
        !self.wanted.is_empty() || self.sites.iter().any(text)
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
            && self.wanted.is_empty()
            && self.strays.is_empty()
            && self.stays.is_empty()
            && self.unread.is_empty()
            && self.uses.is_empty()
            && self.starts.is_empty()
            && self.commands.is_empty()
            && self.sidebar.is_empty()
    }

    /// Everything `other` has, after what is here.
    pub fn add(&mut self, other: Found) {
        self.sites.extend(other.sites);
        self.wanted.extend(other.wanted);
        self.speakers.extend(other.speakers);
        self.strays.extend(other.strays);
        self.stays.extend(other.stays);
        self.unread.extend(other.unread);
        self.refused.extend(other.refused);
        self.uses.extend(other.uses);
        self.starts.extend(other.starts);
        self.commands.extend(other.commands);
        self.wired.extend(other.wired);
        self.faces.extend(other.faces);
        self.sidebar.extend(other.sidebar);
        self.maps.extend(other.maps);
        self.frames.extend(other.frames);
        self.asks.extend(other.asks);
    }
}

/// What a compound is, when its place says so.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Around {
    Entity,
    Block,
    Other,
}

impl Around {
    /// What stands at `key` of anything.
    pub fn at(key: &str) -> Self {
        match key {
            "SpawnData" | "SpawnPotentials" | "Passengers" | "Riding" | "entity" | "Entity"
            | "EntityTag" | "entity_data" | "EntityData" => Around::Entity,
            "BlockEntityTag" | "block_entity_data" | "TileEntityData" => Around::Block,
            _ => Around::Other,
        }
    }
}

pub(super) struct Visitor<'a> {
    /// The translations to put in; without them the walk only looks.
    answers: Option<&'a Answers>,
    resources: &'a Resources,
    pub found: Found,
    edits: Edits,
    /// The data version of what is being read.
    version: i32,
    /// The one its commands run in, which no upgrade rewrites.
    game: i32,
    /// Where messages of the command being read go.
    lane: Lane,
    key: String,
    at: Option<[i32; 3]>,
    role: Role,
    compared: bool,
    /// Strings here may use `\n`: JSON's, and all of SNBT's since 1.21.5.
    escapes: bool,
    /// Those around an empty one here are plain text, and so is what it gets.
    bare: bool,
    depth: usize,
    books: usize,
    /// The document, and how many texts were met in it.
    next: SiteId,
    /// The number of the last text, when it had words.
    met: Option<usize>,
    pub(super) trail: Vec<Step>,
    /// The trail as texts share it, until it changes.
    shared: Option<Trail>,
    things: usize,
    items: usize,
    /// Where the next thing stands, or what finds it.
    pub(super) standing: Option<(Option<[i32; 3]>, String)>,
    /// Where the last selector looks for players.
    pub(super) area: Option<Cuboid>,
    /// The command being read tells whether it changed anything.
    pub(super) stores_success: bool,
    /// The last command, read to its end.
    ran: Option<Box<Order>>,
    /// The function its lines are from.
    function: Option<String>,
    /// Arguments of the function in words that go somewhere else.
    handed_on: Vec<String>,
    /// Those the texts of the line print.
    printed: Vec<String>,
    slot: Option<Slot>,
    /// Scores that were met, as a map mentions some of them on every line.
    scores: HashSet<(String, Score)>,
    /// What is read is data of the map's own, and what leads to it there.
    own: Option<Slot>,
}

impl HasEdits for Visitor<'_> {
    fn edits(&mut self) -> &mut Edits {
        &mut self.edits
    }
}

impl<'a> Visitor<'a> {
    pub fn new(
        (answers, resources): (Option<&'a Answers>, &'a Resources),
        version: i32,
        lane: Lane,
        role: Role,
    ) -> Self {
        Visitor {
            answers,
            resources,
            found: Found::default(),
            edits: Edits::default(),
            version,
            game: version,
            lane,
            key: String::new(),
            at: None,
            role,
            compared: false,
            escapes: version >= DIRECT_COMPONENTS,
            bare: false,
            depth: 0,
            books: 0,
            next: SiteId::default(),
            met: None,
            trail: Vec::new(),
            shared: None,
            things: 0,
            items: 0,
            standing: None,
            area: None,
            stores_success: false,
            ran: None,
            function: None,
            handed_on: Vec::new(),
            printed: Vec::new(),
            slot: None,
            scores: HashSet::new(),
            own: None,
        }
    }

    /// What is read next is this document, or this chunk of it.
    pub fn of_document(&mut self, id: SiteId) {
        self.next = id;
    }

    /// Lines read next are of the function `id`.
    pub fn of_function(&mut self, id: &str) {
        self.function = Some(id.to_owned());
    }

    /// Read what `step` leads to.
    pub fn step<R>(&mut self, step: Step, read: impl FnOnce(&mut Self) -> R) -> R {
        self.trail.push(step);
        self.shared = None;
        let result = read(self);
        self.trail.pop();
        self.shared = None;
        result
    }

    /// The trail is no longer the one that was shared.
    pub(super) fn changed(&mut self) {
        self.shared = None;
    }

    fn way(&mut self) -> Trail {
        let trail = &self.trail;
        self.shared
            .get_or_insert_with(|| trail.as_slice().into())
            .clone()
    }

    pub(super) fn next_thing(&mut self) -> usize {
        self.things += 1;
        self.things
    }

    /// Read an item, its name and all.
    fn of_item<R>(&mut self, id: Option<&str>, read: impl FnOnce(&mut Self) -> R) -> R {
        self.items += 1;
        let id = id.map_or("", |id| id.strip_prefix("minecraft:").unwrap_or(id));
        let item = Item {
            id: id.to_owned(),
            number: self.items,
        };
        let frame = || Frame::item(id);
        self.framed(frame, |visitor| visitor.step(Step::Item(item), read))
    }

    /// Read what a block or an entity has.
    pub(super) fn of_thing<R>(&mut self, thing: Thing, read: impl FnOnce(&mut Self) -> R) -> R {
        if let Some(sketches) = &mut self.found.sketches {
            let frame = Frame::Thing {
                id: thing.id.clone(),
                block: None,
                panel: Panel::default(),
            };
            sketches.enter(frame, thing.at.or(self.at), line(&self.trail));
        }
        let result = self.step(Step::Thing(thing), read);
        if let Some(sketches) = &mut self.found.sketches {
            sketches.leave();
        }
        result
    }

    pub fn start(&mut self, what: Started, after: Option<u32>) {
        let trail = self.way();
        self.found.starts.push(Start { what, after, trail });
    }

    fn lost(&self, text: &str) -> Lost {
        Lost {
            text: text.to_owned(),
            lane: self.lane,
            area: String::new(),
            key: self.key.clone(),
        }
    }

    pub fn unread(&mut self, text: &str) {
        let lost = self.lost(text);
        self.found.unread.push(lost);
    }

    /// Commands here run in the game version `version`.
    pub fn commands_of(&mut self, version: i32) {
        self.game = version;
    }

    /// Start on something named `key`.
    pub fn at_key(&mut self, key: &str) {
        self.key.clear();
        self.key.push_str(key);
    }

    pub fn finish(self) -> (Found, Edits) {
        (self.found, self.edits)
    }

    /// Whether a component's string holds JSON.
    pub fn encoded(&self) -> bool {
        self.version < DIRECT_COMPONENTS
    }

    /// Read something else at `key` below the current one.
    pub fn within<R>(&mut self, key: &str, read: impl FnOnce(&mut Self) -> R) -> R {
        let len = self.key.len();
        if len > 0 {
            self.key.push('.');
        }
        self.key.push_str(key);
        let result = read(self);
        self.key.truncate(len);
        result
    }

    pub fn comparing(&mut self, read: impl FnOnce(&mut Self) -> Parse<()>) -> Parse<()> {
        let before = (self.role, self.compared);
        (self.role, self.compared) = (Role::Follows, true);
        let result = read(self);
        (self.role, self.compared) = before;
        result
    }

    /// Read a place that a player looks at as one.
    pub(super) fn framed<R>(
        &mut self,
        frame: impl FnOnce() -> Frame,
        read: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if let Some(sketches) = &mut self.found.sketches {
            let made = self.trail.iter().rev().find_map(|step| match step {
                Step::Thing(thing) => Some(thing.at),
                _ => None,
            });
            let at = made.flatten().or(self.at);
            sketches.enter(frame(), at, line(&self.trail));
        }
        let result = read(self);
        if let Some(sketches) = &mut self.found.sketches {
            sketches.leave();
        }
        result
    }

    /// [`Self::framed`], unless what is being read is such a place already.
    fn framed_once<R>(&mut self, frame: Frame, read: impl FnOnce(&mut Self) -> R) -> R {
        match &mut self.found.sketches {
            Some(sketches) if !sketches.is_in(&frame) => self.framed(|| frame, read),
            _ => read(self),
        }
    }

    /// Keep how the components of a text look. `sites` are the numbers of the
    /// text and of those beside it.
    fn sketch<N: Located>(
        &mut self,
        nodes: &[N],
        class: Class,
        (encoded, lane): (bool, Lane),
        sites: &[Option<usize>],
    ) -> Parse<()> {
        // A command may have no more of an item than this.
        let whole = match class {
            Class::Lore | Class::Name(Named::Item) => Frame::item(""),
            Class::Page | Class::Quill => Frame::Book {
                signed: class == Class::Page,
                generation: 0,
                pages: 1,
            },
            _ => return self.sketch_words(nodes, class, (encoded, lane), sites),
        };
        self.framed_once(whole, |visitor| {
            visitor.sketch_words(nodes, class, (encoded, lane), sites)
        })
    }

    fn sketch_words<N: Located>(
        &mut self,
        nodes: &[N],
        class: Class,
        (encoded, lane): (bool, Lane),
        sites: &[Option<usize>],
    ) -> Parse<()> {
        fn read<N: Node>(
            node: N,
            room: usize,
            says: &dyn Fn(&str) -> bool,
        ) -> Parse<(Runs, Vec<Vec<usize>>)> {
            let flows = flow::read(node, room, says)?.into_iter();
            let start = |piece: flow::Piece<N>| piece.node.start();
            let pieces = flows.map(|(flow, _)| flow.into_iter().map(start).collect());
            Ok((Runs::of(node, room, says)?, pieces.collect()))
        }
        let resources = self.resources;
        let says = |key: &str| resources.says(key);
        let room = MAX_DEPTH - self.depth;
        let (text, mut beside) = (sites[0], sites[1..].iter());
        for (index, node) in nodes.iter().enumerate() {
            let mut found = None;
            if node.kind() != Kind::String {
                found = Some(read(*node, room, &says)?);
            } else {
                node.open(self, &mut |_, document| {
                    if Read::of(document.text, encoded) == Read::Json {
                        found = Some(read(document.value(json(document)?), room, &says)?);
                    }
                    Ok(())
                })?;
            }
            let (runs, pieces) = match found {
                Some(found) => found,
                None => {
                    let text = node.string()?.unwrap_or_default();
                    let blank = encoded && *text == *NOTHING;
                    (Runs::plain(if blank { "" } else { &text }), vec![vec![0]])
                }
            };
            let more = pieces.len().saturating_sub(1);
            let sites = [text]
                .into_iter()
                .chain(beside.by_ref().take(more).copied());
            let words = Words {
                stands: match lane {
                    Lane::Displays => Stands::Display,
                    _ => self.stands(class, index),
                },
                at: node.start(),
                runs,
                sites: sites.collect(),
                pieces,
            };
            self.put_words(words);
        }
        Ok(())
    }

    /// [`Self::sketch`] for a string that is no component and starts at `at`.
    fn sketch_plain(&mut self, text: &str, at: usize, class: Class, beside: Option<Beside>) {
        if self.found.sketches.is_none() {
            return;
        }
        let words = Words {
            stands: match beside {
                Some(Beside::Author) => Stands::Author,
                _ => self.stands(class, 0),
            },
            at,
            runs: Runs::plain(text),
            pieces: vec![vec![0]],
            sites: vec![self.met],
        };
        self.put_words(words);
    }

    /// [`Self::sketch`] for a line in letters, of which `unit` has the runs.
    fn sketch_typed<N: Located>(
        &mut self,
        nodes: &[N],
        elements: &[Element],
        unit: &Unit,
    ) -> Parse<()> {
        if self.found.sketches.is_none() {
            return Ok(());
        }
        let resources = self.resources;
        let says = |key: &str| resources.says(key);
        let room = MAX_DEPTH - self.depth;
        let mut nodes = nodes.iter().zip(elements);
        let mut lines = Vec::with_capacity(unit.lines.len());
        for (index, line) in unit.lines.iter().enumerate() {
            let mut words = Words {
                stands: Stands::Line(index),
                at: 0,
                runs: Runs::default(),
                pieces: vec![(0..line.len()).collect()],
                sites: vec![self.met],
            };
            for (piece, (part, (node, element))) in line.iter().zip(nodes.by_ref()).enumerate() {
                let mut letter = Runs::default();
                if part.is_signal() {
                    // The map does something there and doesn't show it.
                    continue;
                } else if *part == Part::Value {
                    let name = element.text.as_deref().unwrap_or_default();
                    letter = Runs::filled(name.trim_matches(['\\', '[', ']']));
                } else if node.kind() != Kind::String {
                    letter = Runs::of(*node, room, &says)?;
                } else {
                    node.open(self, &mut |_, document| {
                        letter = match Read::of(document.text, true) {
                            Read::Json => Runs::of(document.value(json(document)?), room, &says)?,
                            _ => Runs::plain(document.text),
                        };
                        Ok(())
                    })?;
                }
                words
                    .runs
                    .shown
                    .extend(letter.shown.into_iter().map(|run| Run { at: piece, ..run }));
            }
            lines.push(words);
        }
        self.framed(
            || Frame::Alone,
            |visitor| lines.into_iter().for_each(|words| visitor.put_words(words)),
        );
        Ok(())
    }

    fn put_words(&mut self, words: Words) {
        match &mut self.found.sketches {
            Some(sketches) if sketches.is_open() => sketches.put(words),
            Some(_) => self.framed(|| Frame::Alone, |visitor| visitor.put_words(words)),
            None => {}
        }
    }

    /// What the `index`th component of a text of this class is there.
    fn stands(&mut self, class: Class, index: usize) -> Stands {
        let sketches = self.found.sketches.as_mut();
        match class {
            Class::Sign(_) => Stands::Line(index),
            Class::Lore => {
                let next = sketches.and_then(|sketches| sketches.next.take());
                next.unwrap_or(Stands::Line(index))
            }
            Class::Page | Class::Quill => Stands::Page(match sketches.and_then(Sketches::now) {
                Some(Frame::Book { pages, .. }) => *pages,
                _ => 1,
            }),
            Class::Title if self.lane != Lane::Level => Stands::Title,
            Class::Name(Named::Container) => Stands::Window,
            Class::Name(_) => {
                let next = sketches.and_then(|sketches| sketches.next.take());
                next.unwrap_or(Stands::Name)
            }
            Class::Holder => Stands::Holder,
            _ => Stands::Text,
        }
    }

    /// Read a book's pages and what is on its cover as one place.
    fn as_book<N: Located, R>(
        &mut self,
        content: N,
        signed: bool,
        read: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let fields = content.fields(["title", "pages", "generation"]);
        let [title, pages, generation] = fields.unwrap_or([None; 3]);
        if title.or(pages).is_none() {
            return read(self);
        }
        let generation = generation.and_then(N::number);
        let frame = || Frame::Book {
            signed,
            generation: generation.and_then(|n| n.try_into().ok()).unwrap_or(0),
            pages: 0,
        };
        self.framed(frame, read)
    }

    /// Keep what the text of `side`, a sign's, is dyed.
    fn dyed<N: Located>(&mut self, side: N) -> Parse<()> {
        if let Some(sketches) = &mut self.found.sketches {
            let [new, old, glows, glowed] =
                side.fields(["color", "Color", "has_glowing_text", "GlowingText"])?;
            sketches.dye = Dye {
                color: id_of(&new.or(old))?,
                glowing: glows.or(glowed).is_some_and(N::is_true),
            };
        }
        Ok(())
    }

    /// What is read here is no work of its own.
    pub fn following(&mut self, read: impl FnOnce(&mut Self) -> Parse<()>) -> Parse<()> {
        let role = std::mem::replace(&mut self.role, Role::Follows);
        let result = read(self);
        self.role = role;
        result
    }

    // --- units ------------------------------------------------------------

    /// Texts that belong together, each from a component of its own, and what
    /// is read beside them: tooltips, arguments.
    fn components<N: Located>(
        &mut self,
        nodes: &[N],
        class: Class,
        encoded: bool,
        lane: Lane,
        key: &str,
    ) -> Parse<()> {
        let mut lines = Vec::with_capacity(nodes.len());
        let mut moves = true;
        let mut beside = Vec::new();
        for node in nodes {
            let mut line = None;
            self.flows(*node, encoded, &mut |parts, kind, own_moves| {
                match line {
                    None => {
                        line = Some(parts);
                        moves &= own_moves;
                    }
                    Some(_) => beside.push((
                        Unit {
                            class: Class::Text,
                            lines: vec![parts],
                        },
                        kind,
                        own_moves,
                    )),
                }
                None
            })?;
            lines.push(line.unwrap_or_default());
        }
        for node in nodes {
            // Its words are read all the same.
            if !self.attempt(|visitor| visitor.events(*node, encoded)) {
                let text = node.string()?.unwrap_or_default().into_owned();
                self.unread(&text);
            }
        }
        let unit = Unit { class, lines };
        let answer = self.unit(&unit, lane, key, None, moves);
        let mut met = self.found.sketches.is_some().then(|| vec![self.met]);
        let hover = format!("{key}.hover");
        let answers: Vec<Option<Answer>> = beside
            .iter()
            .map(|(unit, kind, moves)| {
                let answer = self.unit(unit, lane, &hover, *kind, *moves);
                if let Some(met) = &mut met {
                    met.push(self.met);
                }
                answer
            })
            .collect();
        if let Some(met) = met {
            self.sketch(nodes, class, (encoded, lane), &met)?;
        }
        if answer.is_none() && answers.iter().all(Option::is_none) {
            return Ok(());
        }
        let mut units = beside.iter().map(|(unit, ..)| unit).zip(answers);
        for (index, node) in nodes.iter().enumerate() {
            let mut written = Vec::new();
            let refused = self.flows(*node, encoded, &mut |_, _, _| {
                if written.is_empty() {
                    written.push(&unit);
                    return answer.as_ref().map(|answer| answer[index].clone());
                }
                let (unit, answer) = units.next()?;
                written.push(unit);
                answer.map(|mut answer| answer.swap_remove(0))
            })?;
            let refused = refused.into_iter().filter_map(|flow| written.get(flow));
            self.found
                .refused
                .extend(refused.map(|unit| (*unit).clone()));
        }
        Ok(())
    }

    /// Record a unit; the answer holds what each of its pieces becomes.
    fn unit(
        &mut self,
        unit: &Unit,
        lane: Lane,
        key: &str,
        beside: Option<Beside>,
        moves: bool,
    ) -> Option<Answer> {
        if self.function.is_some()
            && matches!(self.role, Role::Shown | Role::Loose)
            && matches!(unit.class, Class::Text | Class::Chat)
        {
            let printed = unit.texts().flat_map(arguments).map(str::to_owned);
            self.printed.extend(printed);
        }
        self.met = None;
        if !unit.texts().any(worded) {
            return None;
        }
        self.next.number += 1;
        let id = self.next;
        self.met = Some(id.number);
        let answer = self.answers.and_then(|answers| {
            answers.of(unit, id, matches!(self.role, Role::Loose | Role::Kept))
        });
        let mut site = String::with_capacity(self.key.len() + key.len() + 1);
        if matches!(lane, Lane::Names | Lane::Items | Lane::Books) {
            site.push_str(key);
        } else {
            site.push_str(&self.key);
            if !site.is_empty() && !key.is_empty() {
                site.push('.');
            }
            site.push_str(key);
        }
        let trail = self.way();
        self.found.sites.push(Site {
            id,
            unit: unit.clone(),
            lane,
            key: site,
            at: self.at,
            role: self.role,
            compared: self.compared,
            book: self.books,
            trail,
            beside,
            moves,
            slot: self.slot.clone(),
            score: None,
            adds: None,
        });
        answer
    }

    /// Someone called `name` has a score, or may get one. The answer is what
    /// a copy calls them, when that is something else. `at`: where the name
    /// starts.
    fn scored(&mut self, name: &str, at: usize, objective: &str, does: Does) -> Option<&'a str> {
        if let (Does::Gives, false, Some(function)) = (does, name.starts_with('#'), &self.function)
        {
            for argument in arguments(name) {
                let slot = Slot::Argument {
                    function: function.clone(),
                    name: argument.to_owned(),
                };
                let holder = Use::Holder(objective.to_owned());
                self.found.uses.push((slot, holder));
                self.handed_on.push(argument.to_owned());
            }
        }
        if !on_a_list(name) {
            return None;
        }
        let score = Score {
            objective: objective.to_owned(),
            does,
        };
        if self.scores.insert((name.to_owned(), score.clone())) {
            self.next.number += 1;
            let trail = self.way();
            let dot = if self.key.is_empty() { "" } else { "." };
            self.found.sites.push(Site {
                id: self.next,
                unit: Unit::of(Class::Holder, name),
                lane: self.lane,
                key: format!("{}{dot}score", self.key),
                at: self.at,
                role: Role::Scored,
                compared: true,
                book: self.books,
                trail,
                beside: None,
                moves: false,
                slot: None,
                score: Some(score),
                adds: None,
            });
            self.met = Some(self.next.number);
            let in_file = self.found.sketches.as_mut().and_then(Sketches::now);
            if matches!(in_file, Some(Frame::Board(_))) {
                self.sketch_plain(name, at, Class::Holder, None);
            } else {
                self.as_message("score", |visitor| {
                    visitor.sketch_plain(name, at, Class::Holder, None);
                });
            }
        }
        let new = self.answers.and_then(|answers| answers.holders.get(name));
        new.map(String::as_str)
    }

    /// Someone a command gives a score or asks for one: whom a selector
    /// finds, or a name.
    pub(super) fn holder(&mut self, who: Text<'_>, objective: &str, does: Does) -> Parse<()> {
        if who.text.starts_with('@') {
            return self.selector(who);
        }
        if let Some(new) = self.scored(who.text, who.at, objective, does) {
            let range = who.at..who.at + who.text.len();
            self.edits.put(range, new.to_owned(), who.map);
        }
        Ok(())
    }

    /// [`Self::holder`] in a string of its own.
    fn holder_string<N: Located>(&mut self, node: N, objective: &str, does: Does) -> Parse<()> {
        if node.kind() != Kind::String {
            return Ok(());
        }
        let Some(name) = node.string()?.map(|name| name.into_owned()) else {
            return Ok(());
        };
        if name.starts_with('@') {
            return self.selector_string(node);
        }
        if let Some(new) = self.scored(&name, node.start(), objective, does) {
            node.replace(&mut self.edits, new, self.escapes);
            if std::mem::take(&mut self.edits.refused) {
                self.found.refused.push(Unit::of(Class::Holder, &name));
            }
        }
        Ok(())
    }

    pub fn component<N: Located>(
        &mut self,
        node: N,
        class: Class,
        encoded: bool,
        lane: Lane,
        key: &str,
    ) -> Parse<()> {
        self.components(&[node], class, encoded, lane, key)
    }

    /// The message of one component, then the texts beside it, each as its
    /// pieces; `choose` may give new ones. The answer is which of them had no
    /// valid spelling.
    fn flows<N: Located>(
        &mut self,
        node: N,
        encoded: bool,
        choose: &mut Choose<'_>,
    ) -> Parse<Vec<usize>> {
        if node.kind() != Kind::String {
            return self.direct_flows(node, self.escapes, choose);
        }
        let mut read = Read::Plain;
        let mut refused = Vec::new();
        let mapped = node.open(self, &mut |visitor, document| {
            read = Read::of(document.text, encoded);
            if read == Read::Json {
                let json = document.value(json(document)?);
                refused = visitor.direct_flows(json, true, choose)?;
            }
            Ok(())
        })?;
        if mapped && read != Read::Plain {
            return Ok(refused);
        }
        let Some(text) = node.string()? else {
            return Ok(refused);
        };
        if Read::of(&text, encoded) != Read::Plain {
            return Ok(refused);
        }
        let shown = if encoded && text == NOTHING {
            ""
        } else {
            &text
        };
        if let Some(mut chosen) = choose(vec![Part::plain(shown)], None, false)
            .and_then(|mut new| new.texts.swap_remove(0))
        {
            // Among components it has to be one.
            let component = encoded && !self.bare && is_blank(&text);
            if component {
                chosen = serde_json::Value::from(chosen).to_string();
            }
            if encoded && !component && Read::of(&chosen, true) != Read::Plain {
                refused.push(0);
            } else {
                node.replace(&mut self.edits, &chosen, self.escapes);
                if std::mem::take(&mut self.edits.refused) {
                    refused.push(0);
                }
            }
        }
        Ok(refused)
    }

    fn direct_flows<N: Located>(
        &mut self,
        node: N,
        escapes: bool,
        choose: &mut Choose<'_>,
    ) -> Parse<Vec<usize>> {
        let mut refused = Vec::new();
        let room = MAX_DEPTH - self.depth;
        let resources = self.resources;
        let flows = flow::read(node, room, &|key| resources.says(key))?;
        for (index, (flow, beside)) in flows.into_iter().enumerate() {
            let shown = flow
                .iter()
                .skip_while(|piece| piece.part.text().is_some_and(str::is_empty));
            let mut lists = shown
                .skip(1)
                .map(|piece| piece.place.map(|(list, _)| list.start()));
            let list = lists.next();
            let moves = list.is_none_or(|list| list.is_some() && lists.all(|other| other == list));
            let parts = flow.iter().map(|piece| piece.part.clone()).collect();
            let Some(new) = choose(parts, beside, moves) else {
                continue;
            };
            for (piece, text) in flow.iter().zip(&new.texts) {
                if let Some(text) = text {
                    piece.node.replace(&mut self.edits, text, escapes);
                }
            }
            for (at, &from) in new
                .order
                .iter()
                .enumerate()
                .filter(|(at, from)| at != *from)
            {
                match (flow[at].place, flow[from].place) {
                    (Some((list, slot)), Some((other, from))) if list.start() == other.start() => {
                        slot.take_place(&mut self.edits, from);
                    }
                    _ => self.edits.refused = true,
                }
            }
            for (at, words) in &new.added {
                match flow[*at].place {
                    Some((list, slot)) => slot.add_after(&mut self.edits, list, words, escapes),
                    None => self.edits.refused = true,
                }
            }
            if std::mem::take(&mut self.edits.refused) {
                refused.push(index);
            }
        }
        Ok(refused)
    }

    /// The whole visible text of a component.
    fn plain_text<N: Located>(&mut self, node: N, encoded: bool) -> Parse<String> {
        let mut plain = None;
        self.flows(node, encoded, &mut |parts, _, _| {
            plain.get_or_insert_with(|| parts.iter().filter_map(Part::text).collect::<String>());
            None
        })?;
        Ok(plain.unwrap_or_default())
    }

    /// A string the game never reads as a component.
    fn string<N: Located>(&mut self, node: N, class: Class, lane: Lane, key: &str) -> Parse<()> {
        self.string_beside(node, class, lane, key, None)
    }

    fn string_beside<N: Located>(
        &mut self,
        node: N,
        class: Class,
        lane: Lane,
        key: &str,
        beside: Option<Beside>,
    ) -> Parse<()> {
        if node.kind() != Kind::String {
            return Ok(());
        }
        let Some(text) = node.string()? else {
            return Ok(());
        };
        let unit = Unit::of(class, &text);
        let answer = self.unit(&unit, lane, key, beside, false);
        self.sketch_plain(&text, node.start(), class, beside);
        if let Some(answer) = answer
            && let Some(Some(chosen)) = answer[0].texts.first()
        {
            node.replace(&mut self.edits, chosen, self.escapes);
            if std::mem::take(&mut self.edits.refused) {
                self.found.refused.push(unit);
            }
        }
        Ok(())
    }

    /// What a component does besides being read: the command a click runs,
    /// the item a tooltip shows, the entities it names.
    fn events<N: Located>(&mut self, node: N, encoded: bool) -> Parse<()> {
        if node.kind() != Kind::String {
            return self.event_fields(node);
        }
        node.open(self, &mut |visitor, document| {
            if Read::of(document.text, encoded) == Read::Json && !document.text.starts_with('"') {
                let json = document.value(json(document)?);
                let escapes = std::mem::replace(&mut visitor.escapes, true);
                let result = visitor.event_fields(json);
                visitor.escapes = escapes;
                return result;
            }
            Ok(())
        })?;
        Ok(())
    }

    fn event_fields<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.event_fields(item))),
            Kind::Object => self.nested(|visitor| {
                let [storage, path, interpret] = node.fields(["storage", "nbt", "interpret"])?;
                if let Some(path) = id_of(&path)? {
                    let shown = if interpret.is_some_and(N::is_true) {
                        Use::Other
                    } else {
                        Use::Words
                    };
                    let slot = match id_of(&storage)? {
                        Some(storage) => Some(Slot::stored(&storage, &path)),
                        None => Slot::own(&path),
                    };
                    visitor.found.uses.extend(slot.map(|slot| (slot, shown)));
                }
                node.members(&mut |key, value| match key {
                    "clickEvent" | "click_event" => {
                        let words = visitor.plain_text(node, false)?;
                        let step = Step::Click(brief(&words, CLICKED_CHARS));
                        visitor.step(step, |visitor| visitor.click(value))
                    }
                    "hoverEvent" | "hover_event" => visitor.hover(value),
                    "extra" | "with" | "separator" => visitor.event_fields(value),
                    "selector" | "entity" => visitor.selector_string(value),
                    "score" => {
                        let [name, objective] = value.fields(["name", "objective"])?;
                        let objective = id_of(&objective)?.unwrap_or_default();
                        name.map_or(Ok(()), |name| {
                            visitor.holder_string(name, &objective, Does::Asks)
                        })
                    }
                    _ => Ok(()),
                })
            }),
            _ => Ok(()),
        }
    }

    fn click<N: Located>(&mut self, event: N) -> Parse<()> {
        let [action, value, command, dialog] =
            event.fields(["action", "value", "command", "dialog"])?;
        let action = id_of(&action)?;
        match (action.as_deref(), command.or(value), dialog) {
            (Some("run_command"), Some(command), _) => self.nested_command(command),
            (Some("show_dialog"), _, Some(dialog)) => {
                if let Some(id) = id_of(&Some(dialog))?.and_then(|id| named(&id)) {
                    self.start(Started::Dialog(id), Some(0));
                }
                self.opened(dialog)
            }
            _ => Ok(()),
        }
    }

    fn hover<N: Located>(&mut self, event: N) -> Parse<()> {
        let [action, contents, value] = event.fields(["action", "contents", "value"])?;
        let action = match &action {
            Some(action) => action.string()?,
            None => None,
        };
        match action.as_deref() {
            Some("show_text") => match contents.or(value) {
                Some(shown) => self.event_fields(shown),
                None => Ok(()),
            },
            Some("show_item") => match contents.or(value) {
                Some(item) => {
                    let [id, text] = item.fields(["id", "text"])?;
                    match text.or(Some(item)).filter(|_| id.is_none()) {
                        Some(text) => self.snbt(text, |visitor, item| {
                            visitor.tree(item, Around::Other, None)
                        }),
                        None => self.hovered_item(item),
                    }
                }
                None => self.hovered_item(event),
            },
            Some("show_entity") => value.map_or(Ok(()), |entity| {
                self.snbt(entity, |visitor, entity| {
                    let [name] = entity.fields(["name"])?;
                    name.map_or(Ok(()), |name| visitor.name(name, "entity", false))
                })
            }),
            _ => Ok(()),
        }
    }

    fn hovered_item<N: Located>(&mut self, item: N) -> Parse<()> {
        let [id, tag, components] = item.fields(["id", "tag", "components"])?;
        let id = id_of(&id)?;
        match tag {
            Some(tag) if tag.kind() == Kind::String => {
                tag.open(self, &mut |visitor, document| {
                    let value = document.value(value::parse_command(document.text, document.at)?);
                    visitor.tag(value, id.as_deref())
                })?;
            }
            Some(tag) => self.tag(tag, id.as_deref())?,
            None => {}
        }
        components.map_or(Ok(()), |components| {
            self.item_components(components, id.as_deref())
        })
    }

    /// Where a command starts out: the middle of the block that holds it, or
    /// wherever its player is.
    fn ground(&self) -> Spot {
        let mut steps = self.trail.iter().rev();
        let mut step = steps.next();
        if let Some(Step::Click(_)) = step {
            step = steps.next();
        }
        match step {
            Some(Step::Thing(Thing {
                block: true,
                at: Some(at),
                ..
            })) => Spot::in_block(*at),
            _ => Spot::Unknown,
        }
    }

    /// What a tooltip shows, as SNBT in a string: before Java 1.16 that was
    /// all there was, and an item's ID can still be one.
    fn snbt<N: Located>(
        &mut self,
        node: N,
        mut read: impl FnMut(&mut Self, At<'_>) -> Parse<()>,
    ) -> Parse<()> {
        if node.kind() == Kind::String {
            node.open(self, &mut |visitor, document| match value::parse_command(
                document.text,
                document.at,
            ) {
                Ok(value) => read(visitor, document.value(value)),
                Err(_) => Ok(()),
            })?;
        }
        Ok(())
    }

    /// A string the game takes for a key and looks up. It shows one it has no
    /// line for.
    pub fn looked_up<N: Located>(&mut self, node: N, lane: Lane, key: &str) -> Parse<()> {
        match node.string()? {
            Some(text) if self.resources.says(&text) => self.string(node, Class::Text, lane, key),
            _ => Ok(()),
        }
    }

    /// A command in a string of its own; the text around it stays readable
    /// when the command isn't.
    pub fn nested_command<N: Located>(&mut self, node: N) -> Parse<()> {
        if node.kind() == Kind::String {
            let before = (self.version, self.escapes);
            (self.version, self.escapes) = (self.game, self.game >= DIRECT_COMPONENTS);
            node.open(self, &mut |visitor, document| {
                visitor.command(document);
                Ok(())
            })?;
            (self.version, self.escapes) = before;
        }
        Ok(())
    }

    fn selector_string<N: Located>(&mut self, node: N) -> Parse<()> {
        if node.kind() == Kind::String {
            node.open(self, &mut |visitor, document| visitor.selector(document))?;
        }
        Ok(())
    }

    fn nested(&mut self, read: impl FnOnce(&mut Self) -> Parse<()>) -> Parse<()> {
        if self.depth == MAX_DEPTH {
            return Err(TOO_DEEP);
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        result
    }

    // --- items, entities and blocks ----------------------------------------

    /// Block entities and entities of one chunk, wherever its version keeps them.
    pub fn chunk(&mut self, root: Tag<'_>) -> Parse<()> {
        let level = root.get(b"Level");
        let lists = [
            (root.get(b"block_entities"), Around::Block),
            (
                level.and_then(|level| level.get(b"TileEntities")),
                Around::Block,
            ),
            (root.get(b"Entities"), Around::Entity),
            // Since Java 1.18 those of a chunk that isn't finished.
            (root.get(b"entities"), Around::Entity),
            (
                level.and_then(|level| level.get(b"Entities")),
                Around::Entity,
            ),
        ];
        for (list, around) in lists {
            for thing in list
                .filter(|list| list.ty == LIST)
                .into_iter()
                .flat_map(Tag::list)
            {
                self.placed(thing, around)?;
            }
        }
        self.at = None;
        self.surroundings(root);
        Ok(())
    }

    /// A block entity or an entity with coordinates of its own.
    fn placed(&mut self, thing: Tag<'_>, around: Around) -> Parse<()> {
        self.at = position(thing);
        self.key.clear();
        if let Some([x, y, z]) = self.at {
            write!(self.key, "{x}_{y}_{z}").expect("writing to a String");
        }
        self.standing = Some((self.at, String::new()));
        let result = self.tree(thing, around, None);
        self.standing = None;
        result
    }

    /// The blocks that tell when and how the texts of this chunk are read.
    fn surroundings(&mut self, root: Tag<'_>) {
        let signs = self
            .found
            .sites
            .iter()
            .filter(|site| matches!(site.unit.class, Class::Sign(_)) && site.trail.len() == 1);
        let mut signs: Vec<[i32; 3]> = signs.filter_map(|site| site.at).collect();
        signs.dedup();
        if self.answers.is_some() || (signs.is_empty() && self.found.commands.is_empty()) {
            return;
        }
        let blocks = Blocks::new(root, self.version);
        for at in signs {
            if let Cell::Sign(face) = blocks.at(at) {
                self.found.faces.push((at, face));
            }
        }
        if let Some(first) = self.found.commands.first() {
            self.found.wired = blocks.wiring(first.at[0] >> 4, first.at[2] >> 4);
            for command in &mut self.found.commands {
                command.cell = blocks.at(command.at);
            }
        }
    }

    pub fn tree<N: Located>(&mut self, node: N, around: Around, id: Option<&str>) -> Parse<()> {
        match node.kind() {
            Kind::List if self.own.is_some() && self.typed(node)? => Ok(()),
            Kind::List => {
                self.nested(|visitor| node.items(&mut |item| visitor.tree(item, around, None)))
            }
            Kind::Object => self.nested(|visitor| visitor.compound(node, around, id)),
            Kind::String if self.own.is_some() => self.own_text(node),
            _ => Ok(()),
        }
    }

    /// Data a map gives its things and reads again itself, at `slot`. A
    /// component in it is a text as anywhere.
    pub fn own_data<N: Located>(&mut self, data: N, slot: Slot) -> Parse<()> {
        let own = self.own.replace(slot);
        let result = self.tree(data, Around::Other, None);
        self.own = own;
        result
    }

    /// [`Self::own_data`], which may be SNBT in a string.
    fn snbt_data<N: Located>(&mut self, data: N, slot: Slot) -> Parse<()> {
        if data.kind() != Kind::String {
            return self.own_data(data, slot);
        }
        data.open(self, &mut |visitor, document| {
            let value = value::parse_command(document.text, document.at)?;
            visitor.own_data(document.value(value), slot.clone())
        })?;
        Ok(())
    }

    /// A string in it, which is text only where the map shows it.
    fn own_text<N: Located>(&mut self, node: N) -> Parse<()> {
        let (Some(text), Some(slot)) = (node.string()?, self.own.clone()) else {
            return Ok(());
        };
        if is_component(&text) {
            return self.loose(node);
        }
        if self.role == Role::Follows {
            if self.compared {
                self.found.uses.push((slot, Use::Is(text.into_owned())));
            }
            return Ok(());
        }
        self.in_slot(slot, |visitor| {
            visitor.string(node, Class::Kept, visitor.lane, "words")
        })
    }

    /// What is at `slot` is compared with `node`.
    pub(super) fn tested<N: Node>(&mut self, node: N, slot: &Slot) -> Parse<()> {
        match node.kind() {
            Kind::String => {
                if let Some(text) = node.string()? {
                    let is = Use::Is(text.into_owned());
                    self.found.uses.push((slot.clone(), is));
                }
                Ok(())
            }
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.tested(item, slot))),
            Kind::Object => self.nested(|visitor| {
                node.members(&mut |key, value| visitor.tested(value, &slot.member(key)))
            }),
            Kind::Other => Ok(()),
        }
    }

    /// Words of the map's that go somewhere nobody can follow.
    fn passed_on(&mut self, text: &str) {
        if self.role != Role::Follows && prose(text) {
            let lost = self.lost(text);
            self.found.stays.push((lost, Reason::Argument));
        }
    }

    /// A line the map types out: a list with a letter in each of its
    /// components. It keeps as many, as the map's functions may count them.
    fn typed<N: Located>(&mut self, list: N) -> Parse<bool> {
        let mut nodes = Vec::new();
        list.items(&mut |item| {
            nodes.push(item);
            Ok(())
        })?;
        if nodes.len() < typed::LEAST {
            return Ok(false);
        }
        let mut elements = Vec::with_capacity(nodes.len());
        for node in &nodes {
            elements.push(self.element(*node)?);
        }
        let signals = match typed::spelled(&elements) {
            None => return Ok(false),
            Some(Spelled::Letters) => return Ok(true),
            Some(Spelled::Line(signals)) => signals,
        };
        let mut looks = Vec::with_capacity(nodes.len());
        for (node, signal) in nodes.iter().zip(&signals) {
            looks.push(if *signal {
                Look::default()
            } else {
                self.look(*node)?
            });
        }
        let Some(lines) = typed::runs(&elements, &signals, &looks) else {
            let line = typed::shown(&elements, &signals);
            if self.role != Role::Follows && worded(&line) {
                let lost = self.lost(&line);
                self.found.stays.push((lost, Reason::Drawn));
            }
            return Ok(true);
        };
        let unit = Unit {
            class: Class::Typed,
            lines,
        };
        let role = self.role;
        if role != Role::Follows {
            self.role = Role::Loose;
        }
        let answer = self.unit(&unit, self.lane, "typed", None, false);
        self.role = role;
        self.sketch_typed(&nodes, &elements, &unit)?;
        let texts = answer.into_iter().flatten().flat_map(|run| run.texts);
        let mut refused = false;
        for (node, text) in nodes.iter().zip(texts) {
            if let Some(text) = text {
                refused |= !self.spell(*node, &text)?;
            }
        }
        if refused {
            self.found.refused.push(unit);
        }
        Ok(true)
    }

    /// Put `text` where a component has its only one; `false` when that can't
    /// be written.
    fn spell<N: Located>(&mut self, node: N, text: &str) -> Parse<bool> {
        // An empty letter may stand among components or among plain ones.
        let before = std::mem::replace(&mut self.bare, true);
        let refused = self.flows(node, true, &mut |parts, beside, _| {
            let own = |part: &Part| part.text().is_some_and(|text| !text.is_empty());
            let at = parts.iter().position(own).unwrap_or(0);
            let mut texts = vec![None; parts.len()];
            *texts.get_mut(at)? = Some(text.to_owned());
            beside.is_none().then_some(NewLine {
                texts,
                ..NewLine::default()
            })
        });
        self.bare = before;
        Ok(refused?.is_empty())
    }

    /// The numbers of the texts that `read` finds.
    pub(super) fn numbered(
        &mut self,
        read: impl FnOnce(&mut Self) -> Parse<()>,
    ) -> Parse<Range<usize>> {
        let last = self.next.number;
        read(self)?;
        Ok(last + 1..self.next.number + 1)
    }

    /// A command puts `node` into what may be a line. `alone` are the numbers
    /// of the texts in it.
    pub(super) fn puts<N: Located>(
        &mut self,
        node: N,
        line: &Kept,
        puts: Puts,
        alone: Range<usize>,
    ) -> Parse<()> {
        if puts != Puts::First {
            return self.letter(node, None, line, (puts, alone));
        }
        let text = node.string()?.map(Cow::into_owned);
        let grown = text.as_deref().and_then(|text| line.grown(text));
        if let Some((puts, was)) = grown {
            return self.letter(node, Some(&was), line, (puts, alone));
        }
        self.begins(&line.to);
        match node.kind() {
            Kind::String => self.letter(node, None, line, (puts, alone)),
            Kind::List => {
                let mut first = Vec::new();
                node.items(&mut |item| {
                    first.push(item);
                    Ok(())
                })?;
                if first.len() >= typed::LEAST {
                    return Ok(());
                }
                let mut first = first.into_iter();
                first.try_for_each(|node| self.letter(node, None, line, (puts, alone.clone())))
            }
            Kind::Object => self.renews(node, &line.to),
            Kind::Other => Ok(()),
        }
    }

    /// A command gives what is at `to` the members of `node`.
    pub(super) fn renews<N: Located>(&mut self, node: N, to: &str) -> Parse<()> {
        let dot = if to.ends_with(' ') { "" } else { "." };
        node.members(&mut |name, value| {
            let line = Kept {
                to: format!("{to}{dot}{name}"),
                name: name.to_owned(),
                slot: None,
            };
            self.puts(value, &line, Puts::First, 0..0)
        })
    }

    /// What is kept at `to` is gone.
    pub(super) fn begins(&mut self, to: &str) {
        self.added(Unit::of(Class::Typed, ""), to, None, None);
    }

    /// One letter of a line, or a few. `was` stands for the rest of it when a
    /// macro has that in the same string.
    fn letter<N: Located>(
        &mut self,
        node: N,
        was: Option<&str>,
        line: &Kept,
        (puts, alone): (Puts, Range<usize>),
    ) -> Parse<()> {
        if !matches!(node.kind(), Kind::String | Kind::Object) {
            return Ok(());
        }
        let mut element = self.element(node)?;
        if let (Some(was), Some(text)) = (was, &mut element.text) {
            *text = text.replacen(was, "", 1);
        }
        let text = element.text.as_deref().unwrap_or_default();
        let alien = element.broken && element.text.is_none();
        // Nothing says which of the texts here it is.
        let lost = alone.is_empty() && (letters_of(text) > 1 || text.contains(is_word));
        if alien || lost {
            return Ok(());
        }
        let unit = Unit::of(Class::Typed, text);
        // A component is text wherever it goes, and a string only on a screen.
        let string = node.string()?.is_some_and(|text| !is_component(&text));
        let slot = line.slot.clone().filter(|_| string);
        let look = match element.broken {
            true => Look::default(),
            false => self.look(node)?,
        };
        let letter = Letter {
            element,
            look,
            puts,
            alone,
            quoted: was.is_some(),
        };
        let id = self.added(unit, &line.to, Some(letter), slot);
        let new = self.answers.and_then(|answers| answers.letters.get(&id));
        if let Some((unit, new)) = new {
            let new = match (was, puts) {
                (None, _) => new.clone(),
                (Some(was), Puts::Before) => format!("{new}{was}"),
                (Some(was), _) => format!("{was}{new}"),
            };
            if !self.spell(node, &new)? {
                self.found.refused.push(Unit::clone(unit));
            }
        }
        Ok(())
    }

    fn added(
        &mut self,
        unit: Unit,
        to: &str,
        letter: Option<Letter>,
        slot: Option<Slot>,
    ) -> SiteId {
        self.next.number += 1;
        let trail = self.way();
        self.found.sites.push(Site {
            id: self.next,
            unit,
            lane: self.lane,
            key: format!("{}.typed", self.key),
            at: self.at,
            role: Role::Letter,
            compared: false,
            book: self.books,
            trail,
            beside: None,
            moves: false,
            slot,
            score: None,
            adds: Some(Added {
                to: to.to_owned(),
                letter,
            }),
        });
        self.next
    }

    /// An element of a list that may be a line in letters.
    fn element<N: Located>(&mut self, node: N) -> Parse<Element> {
        let mut texts = Vec::new();
        let mut plain = matches!(node.kind(), Kind::String | Kind::Object);
        let mut read = false;
        let flows = self.flows(node, true, &mut |parts, beside, _| {
            read = true;
            plain &= beside.is_none();
            for part in parts {
                match part {
                    Part::Text { text, .. } if text.is_empty() => {}
                    Part::Text { text, .. } => texts.push(text),
                    Part::Value => plain = false,
                }
            }
            None
        });
        let broken = flows.is_err() || !read;
        let text = match texts.len() {
            _ if broken => node.string()?.map(|text| said(&text).to_owned()),
            0 if plain => Some(String::new()),
            1 if plain => texts.pop(),
            _ => None,
        };
        Ok(Element { text, broken })
    }

    /// What a component has besides its text.
    fn look<N: Located>(&mut self, node: N) -> Parse<Look> {
        fn rest<N: Node>(node: N, room: usize, out: &mut String) -> Parse<()> {
            let room = room.checked_sub(1).ok_or(TOO_DEEP)?;
            match node.kind() {
                Kind::Object => node.members(&mut |key, value| {
                    if key == "text" {
                        return Ok(());
                    }
                    let _ = write!(out, "{key}:");
                    rest(value, room, out)
                }),
                Kind::List => node.items(&mut |item| rest(item, room, out)),
                Kind::String => {
                    let _ = write!(out, "{:?},", node.string()?.unwrap_or_default());
                    Ok(())
                }
                Kind::Other => {
                    let _ = write!(out, "{},", node.is_true());
                    Ok(())
                }
            }
        }
        fn look<N: Node>(node: N, room: usize) -> Parse<Look> {
            let mut look = Look::default();
            if node.kind() == Kind::Object {
                rest(node, room, &mut look.rest)?;
                let [font] = node.fields(["font"])?;
                look.font = id_of(&font)?;
            }
            Ok(look)
        }
        let room = MAX_DEPTH - self.depth;
        if node.kind() != Kind::String {
            return look(node, room);
        }
        let mut found = Look::default();
        node.open(self, &mut |_, document| {
            if document.text.trim_start().starts_with('{') {
                found = look(document.value(json(document)?), room)?;
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Anything the game or a mod keeps: names, signs, books and commands are
    /// told by their keys, and what nests in it is looked through.
    fn compound<N: Located>(&mut self, node: N, around: Around, id: Option<&str>) -> Parse<()> {
        let [own, damage] = node.fields(["id", "Damage"])?;
        // Which map item it is, before Java 1.13.
        if let Some(number) = damage.filter(|_| own.is_some_and(is_map_item)) {
            self.map_item(number);
        }
        let own = id_of(&own)?;
        let id = own
            .as_deref()
            .or(id)
            .map(|id| id.strip_prefix("minecraft:").unwrap_or(id));
        if around == Around::Other {
            let [text] = node.fields(["text"])?;
            if self.own.is_some() && says(text)? {
                return self.loose(node);
            }
            return self.members(node, around, id);
        }
        let (at, selector) = self.standing.take().unwrap_or_default();
        let order = place::order(&self.trail);
        if let Some(at) = at.filter(|_| order.is_some() && id.is_some_and(is_frame))
            && self.role != Role::Follows
        {
            let framed = Framed::new(node, at.map(i64::from), self.version)?;
            self.found.frames.push(Framing::Up(framed));
        }
        let thing = Thing {
            id: id.map_or(selector, str::to_owned),
            block: around == Around::Block,
            at,
            dimension: order.and_then(|order| order.dimension.clone()),
            number: self.next_thing(),
        };
        if let Some(sketches) = &mut self.found.sketches {
            sketches.panel = Panel::of(node)?;
        }
        self.of_thing(thing, |visitor| visitor.members(node, around, id))
    }

    fn members<N: Located>(&mut self, node: N, around: Around, id: Option<&str>) -> Parse<()> {
        let [shown] = node.fields(["CustomNameVisible"])?;
        node.members(&mut |key, value| {
            let own = self.own.as_ref().map(|own| own.member(key));
            let own = std::mem::replace(&mut self.own, own);
            let result = self.member((node, around, id), key, value, shown);
            self.own = own;
            result
        })
    }

    fn member<N: Located>(
        &mut self,
        (node, around, id): (N, Around, Option<&str>),
        key: &str,
        value: N,
        shown: Option<N>,
    ) -> Parse<()> {
        let encoded = self.encoded();
        match key {
            "front_text" => self.sign_side(value, id, "front"),
            "back_text" => self.sign_side(value, id, "back"),
            "Text1" | "Text2" | "Text3" | "Text4" => {
                const LINES: [&str; 4] = ["Text1", "Text2", "Text3", "Text4"];
                let lines = node.fields(LINES)?;
                let first = lines.iter().position(Option::is_some);
                if first.is_none_or(|first| LINES[first] != key) {
                    return Ok(());
                }
                let lines: Vec<N> = lines.into_iter().flatten().collect();
                self.dyed(node)?;
                self.sign(&lines, id, "front", true)
            }
            "CustomName" | "custom_name" if around == Around::Block => {
                self.name(value, "container", false)
            }
            "CustomName" | "custom_name" => {
                let hidden = match id {
                    Some("marker") => true,
                    _ if shown.is_some_and(N::is_true) => false,
                    // These show their names only when told to; the rest of
                    // the time commands use them to find the thing.
                    Some(
                        "armor_stand" | "ArmorStand" | "area_effect_cloud" | "AreaEffectCloud"
                        | "interaction" | "item_display" | "block_display" | "text_display"
                        | "item" | "Item",
                    ) => true,
                    _ => self.names_a_tag(value, id)?,
                };
                self.name(value, "entity", hidden)
            }
            "text" if around == Around::Entity => {
                self.component(value, Class::Text, encoded, Lane::Displays, "text")
            }
            // It stands below a mannequin's name.
            "description" if around == Around::Entity && matches!(id, None | Some("mannequin")) => {
                let [hidden] = node.fields(["hide_description"])?;
                let read = |visitor: &mut Self| {
                    visitor.component(value, Class::Text, encoded, Lane::Displays, key)
                };
                if hidden.is_some_and(N::is_true) {
                    self.following(read)
                } else {
                    read(self)
                }
            }
            "Command" => {
                let lane = self.lane;
                if matches!(lane, Lane::Signs | Lane::Displays) {
                    self.lane = Lane::Commands;
                }
                self.ran = None;
                let result = self.nested_command(value);
                self.lane = lane;
                if let [
                    Step::Thing(Thing {
                        block: true,
                        at: Some(at),
                        ..
                    }),
                ] = self.trail.as_slice()
                {
                    let at = *at;
                    let [auto] = node.fields(["auto"])?;
                    let command = value.string()?.unwrap_or_default();
                    let command = command.trim().trim_start_matches('/');
                    let test = self
                        .ran
                        .take()
                        .filter(|order| order.name.is_empty() && !order.when.is_empty())
                        .map(|order| (order.when, order.area));
                    self.found.commands.push(CommandAt {
                        at,
                        cell: Cell::Other,
                        always: auto.is_some_and(N::is_true),
                        says: brief(command, COMMAND_CHARS),
                        test,
                        mark: mark(b"comm", command.as_bytes()),
                    });
                }
                result
            }
            "tag" if value.kind() == Kind::Object => self.tag(value, id),
            "components" if value.kind() == Kind::Object => self.item_components(value, id),
            // A container opens for the item with this name.
            "Lock" if value.kind() == Kind::String => self.opens_for(value),
            "lock" | "key_item" | "buy" | "buyB" | "wants" | "additional_wants" => {
                // A trade shows what it asks for, and compares it too.
                let before = (self.role, self.compared);
                self.compared = true;
                if matches!(key, "lock" | "key_item") {
                    self.role = Role::Follows;
                }
                let result = self.tree(value, Around::Other, None);
                (self.role, self.compared) = before;
                result
            }
            "given_item_modifiers" | "given_item_modifier" => self.loot(value),
            "merchant_predicate" => self.comparing(|visitor| visitor.predicate(value)),
            "data" | "custom_data" | "minecraft:custom_data" => {
                self.own_data(value, Slot::Own(Vec::new()))
            }
            // What a command block printed last, data of plugins, and names
            // nobody sees: of modifiers, and of who a head was made for.
            "LastOutput" | "last_output" | "PublicBukkitValues" | "BukkitValues" | "Attributes"
            | "attributes" | "AttributeModifiers" | "SkullOwner" | "profile" => Ok(()),
            // Java 1.12: who gets the results of a command block's command.
            "CommandStats" if value.kind() == Kind::Object => {
                for stat in STATS {
                    if let [Some(name), objective] = value.fields(stat)? {
                        let objective = id_of(&objective)?.unwrap_or_default();
                        self.holder_string(name, &objective, Does::Gives)?;
                    }
                }
                Ok(())
            }
            _ => self.tree(value, Around::at(key), None),
        }
    }

    pub fn sign_side<N: Located>(&mut self, side: N, id: Option<&str>, key: &str) -> Parse<()> {
        let [messages] = side.fields(["messages"])?;
        self.dyed(side)?;
        match messages {
            Some(messages) => self.sign_lines(messages, id, key),
            None => Ok(()),
        }
    }

    pub fn sign_lines<N: Located>(
        &mut self,
        messages: N,
        id: Option<&str>,
        key: &str,
    ) -> Parse<()> {
        let mut lines = Vec::with_capacity(4);
        messages.items(&mut |line| {
            lines.push(line);
            Ok(())
        })?;
        lines.truncate(usize::from(SIGN_LINES));
        self.sign(&lines, id, key, self.encoded())
    }

    /// The lines of one side of a sign.
    pub fn sign<N: Located>(
        &mut self,
        lines: &[N],
        id: Option<&str>,
        side: &str,
        encoded: bool,
    ) -> Parse<()> {
        let mut board = Board {
            lines: u8::try_from(lines.len()).unwrap_or(SIGN_LINES),
            hanging: id.is_some_and(|id| id.contains("hanging_sign")),
            ..Board::default()
        };
        // Java 1.8 made every line a component.
        let mut bare = false;
        for line in lines {
            board.bold |= self.is_bold(*line, encoded)?;
            bare |= line
                .string()?
                .is_some_and(|line| !is_blank(&line) && Read::of(&line, true) == Read::Plain);
        }
        board.old = bare && self.game == 0;
        let before = std::mem::replace(&mut self.bare, bare);
        let frame = || Frame::Sign {
            id: id.unwrap_or_default().to_owned(),
            back: side == "back",
            dye: Dye::default(),
        };
        let result = self.framed(frame, |visitor| {
            visitor.components(
                lines,
                Class::Sign(board),
                encoded,
                Lane::Signs,
                &board.key(side),
            )
        });
        self.bare = before;
        result
    }

    /// Whether any of a component's text is bold.
    fn is_bold<N: Located>(&mut self, node: N, encoded: bool) -> Parse<bool> {
        if node.kind() != Kind::String {
            return bold(node);
        }
        let mut found = false;
        node.open(self, &mut |_, document| {
            if document.text.contains("bold") && Read::of(document.text, encoded) == Read::Json {
                found = bold(document.value(json(document)?))?;
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// A name on an item, an entity or a container. A hidden one follows
    /// the names players do see.
    pub fn name<N: Located>(&mut self, node: N, of: &str, hidden: bool) -> Parse<()> {
        let encoded = self.encoded();
        let text = self.plain_text(node, encoded)?;
        let role = self.role;
        if hidden {
            self.role = Role::Follows;
        }
        let key = format!("{of}.{}", slug(&text));
        let class = Class::Name(Named::of(of));
        let result = self.component(node, class, encoded, Lane::Names, &key);
        self.role = role;
        result
    }

    /// Whether an entity's name is only there for commands to find it by.
    pub fn names_a_tag<N: Located>(&mut self, name: N, id: Option<&str>) -> Parse<bool> {
        let selected = || {
            self.trail.iter().rev().find_map(|step| match step {
                Step::Thing(thing) => option(&thing.id, "type"),
                _ => None,
            })
        };
        let known = id.is_some() || selected().is_some();
        let text = self.plain_text(name, self.encoded())?;
        Ok(is_tag(&text) || (!known && text.bytes().all(|c| c.is_ascii_lowercase())))
    }

    /// An item's `tag` before Java 1.20.5.
    pub fn tag<N: Located>(&mut self, tag: N, id: Option<&str>) -> Parse<()> {
        self.of_item(id, |visitor| visitor.read_tag(tag, id))
    }

    fn read_tag<N: Located>(&mut self, tag: N, id: Option<&str>) -> Parse<()> {
        let id = id.map(|id| id.strip_prefix("minecraft:").unwrap_or(id));
        let [display, title] = tag.fields(["display", "title"])?;
        let mut label = None;
        if let Some(display) = display {
            let [name, key, lore] = display.fields(["Name", "LocName", "Lore"])?;
            // In Java 1.11 and 1.12 an item could have the key of its name.
            let key = key.filter(|_| self.version < NEW_COMMANDS);
            let says = id_of(&key)?.is_some_and(|key| self.resources.says(&key));
            if let Some(name) = name.or(key.filter(|_| says)) {
                label = Some(self.plain_text(name, true)?);
                self.name(name, "item", false)?;
            }
            if let Some(lore) = lore {
                self.lore(lore, label.as_deref().or(id), true)?;
            }
        }
        let book = matches!(id, None | Some("written_book"));
        let title_text = match &title {
            Some(title) => title.string()?.map(|title| title.into_owned()),
            None => None,
        };
        let label = title_text.or(label);
        if let Some(sketches) = &mut self.found.sketches {
            let [new, old] = tag.fields(["Enchantments", "ench"])?;
            new.or(old)
                .map_or(Ok(()), |list| sketches.shine("enchantments", list))?;
        }
        self.books += 1;
        self.as_book(tag, book, |visitor| {
            tag.members(&mut |key, value| match key {
                "pages" if book => visitor.pages(value, label.as_deref(), true),
                "pages" if id == Some("writable_book") => {
                    visitor.pages(value, label.as_deref(), false)
                }
                "title" if book => visitor.title(value, label.as_deref()),
                "author" if book => visitor.author(value),
                "display" | "pages" | "title" | "author" | "filtered_title" | "filtered_pages" => {
                    Ok(())
                }
                "SkullOwner" if label.is_none() => visitor.head(value),
                "SkullOwner" | "AttributeModifiers" => Ok(()),
                "map" if value.kind() == Kind::Other => {
                    visitor.map_item(value);
                    Ok(())
                }
                "BlockEntityTag" => visitor.tree(value, Around::Block, id),
                "EntityTag" => visitor.tree(value, Around::Entity, None),
                _ => visitor.own_data(value, Slot::Own(vec![key.to_owned()])),
            })
        })
    }

    /// An item's components since Java 1.20.5, as one map.
    pub fn item_components<N: Located>(&mut self, components: N, id: Option<&str>) -> Parse<()> {
        let mut found = Vec::new();
        components.members(&mut |key, value| {
            found.push((key.to_owned(), value));
            Ok(())
        })?;
        self.item_component_list(&found, id)
    }

    pub fn item_component_list<N: Located>(
        &mut self,
        components: &[(String, N)],
        id: Option<&str>,
    ) -> Parse<()> {
        self.of_item(id, |visitor| visitor.read_components(components, id))
    }

    fn read_components<N: Located>(
        &mut self,
        components: &[(String, N)],
        id: Option<&str>,
    ) -> Parse<()> {
        let bare = |key: &str| key.strip_prefix("minecraft:").unwrap_or(key).to_owned();
        let encoded = self.encoded();
        let mut label = None;
        for wanted in ["custom_name", "item_name"] {
            if label.is_none()
                && let Some((_, name)) = components.iter().find(|(key, _)| bare(key) == wanted)
            {
                label = Some(self.plain_text(*name, encoded)?).filter(|name| !name.is_empty());
            }
        }
        let named = label.is_some();
        let label = label.as_deref().or(id);
        for (key, value) in components {
            if let Some(sketches) = &mut self.found.sketches {
                sketches.next = (bare(key) == "item_name").then_some(Stands::ItemName);
                sketches.shine(&bare(key), *value)?;
            }
            match bare(key).as_str() {
                "profile" if !named => self.head(*value)?,
                "custom_name" | "item_name" => self.name(*value, "item", false)?,
                "lore" => self.lore(*value, label, encoded)?,
                "written_book_content" => self.book(*value, label, true)?,
                "writable_book_content" => self.book(*value, label, false)?,
                "entity_data" | "bucket_entity_data" => self.tree(*value, Around::Entity, None)?,
                "block_entity_data" => self.tree(*value, Around::Block, id)?,
                "lock" => self.comparing(|visitor| visitor.predicate(*value))?,
                "custom_data" => self.own_data(*value, Slot::Own(Vec::new()))?,
                "map_id" => self.map_item(*value),
                "sign_text_front" => self.sign_side(*value, id, "front")?,
                "sign_text_back" => self.sign_side(*value, id, "back")?,
                "attribute_modifiers" => self.tooltip(*value, "value", label)?,
                "instrument" | "jukebox_playable" | "trim" | "provides_trim_material" => {
                    self.tooltip(*value, "description", label)?;
                }
                // The name in the latter is the end of a key.
                "profile" | "potion_contents" => {}
                _ => self.tree(*value, Around::Other, None)?,
            }
        }
        Ok(())
    }

    /// Lines the tooltip has for a component that is all there, not in a file
    /// of a data pack: each at a member called `field`.
    fn tooltip<N: Located>(&mut self, node: N, field: &str, label: Option<&str>) -> Parse<()> {
        match node.kind() {
            Kind::List => {
                self.nested(|visitor| node.items(&mut |item| visitor.tooltip(item, field, label)))
            }
            Kind::Object => self.nested(|visitor| {
                node.members(&mut |key, value| {
                    if key != field {
                        return visitor.tooltip(value, field, label);
                    }
                    let key = format!("{}.tooltip", slug(label.unwrap_or("item")));
                    if let Some(sketches) = &mut visitor.found.sketches {
                        sketches.next = Some(match field {
                            "value" => Stands::Modifier,
                            _ => Stands::Description,
                        });
                    }
                    visitor.component(value, Class::Lore, false, Lane::Items, &key)
                })
            }),
            _ => Ok(()),
        }
    }

    /// The map item with this number is here, or gets here. A macro's
    /// argument in its place could be any.
    pub(super) fn map_item<N: Node>(&mut self, number: N) {
        self.numbered_map(number.number());
    }

    /// [`Self::map_item`], with `None` for any.
    pub(super) fn numbered_map(&mut self, number: Option<i64>) {
        if self.role == Role::Follows {
            return;
        }
        let number = number.and_then(|number| i32::try_from(number).ok());
        self.found.maps.push(number);
        let holder = self.trail.iter().rev().find_map(|step| match step {
            Step::Thing(thing) => Some(thing.id.clone()),
            _ => None,
        });
        if let (Some(number), Some(holder)) = (number, holder) {
            self.put_into(holder, number);
        }
    }

    /// A command puts the map item `map` into what `selector` finds, which
    /// may be a frame.
    pub(super) fn put_into(&mut self, selector: String, map: i32) {
        let Some(order) = place::order(&self.trail) else {
            return;
        };
        let selector = order.runs_as(selector);
        let tags = place::options(&selector, "tag").flatten();
        let tags: Vec<String> = tags.map(str::to_owned).collect();
        if !tags.is_empty() {
            self.found.frames.push(Framing::Into(tags, map));
        }
    }

    pub fn lore<N: Located>(&mut self, lore: N, label: Option<&str>, encoded: bool) -> Parse<()> {
        if lore.kind() != Kind::List {
            return Ok(());
        }
        let mut lines = Vec::new();
        lore.items(&mut |line| {
            lines.push(line);
            Ok(())
        })?;
        let key = format!("{}.lore", slug(label.unwrap_or("item")));
        self.components(&lines, Class::Lore, encoded, Lane::Items, &key)
    }

    /// Book content since Java 1.20.5.
    fn book<N: Located>(&mut self, content: N, label: Option<&str>, written: bool) -> Parse<()> {
        let [title, author, pages] = content.fields(["title", "author", "pages"])?;
        let title = match title {
            Some(title) if written => raw(title)?,
            _ => None,
        };
        let text = match &title {
            Some(title) => title.string()?.map(|title| title.into_owned()),
            None => None,
        };
        let label = text.as_deref().or(label);
        self.books += 1;
        self.as_book(content, written, |visitor| {
            if let Some(title) = title {
                visitor.title(title, label)?;
            }
            if let Some(author) = author.filter(|_| written) {
                visitor.author(author)?;
            }
            pages.map_or(Ok(()), |pages| visitor.pages(pages, label, written))
        })
    }

    /// Who wrote a book: someone of the story, or the player who signed it.
    fn author<N: Located>(&mut self, author: N) -> Parse<()> {
        let Some(name) = author.string()?.filter(|name| !is_account(name)) else {
            return Ok(());
        };
        let key = format!("entity.{}", slug(&name));
        let class = Class::Name(Named::Entity);
        self.string_beside(author, class, Lane::Names, &key, Some(Beside::Author))
    }

    /// Whose head an item is, which its tooltip says. By this name the game
    /// looks up a head that has no texture with it, and since Java 1.20.5 it
    /// takes only names an account can have.
    fn head<N: Located>(&mut self, owner: N) -> Parse<()> {
        let [old, new, textures, properties] =
            owner.fields(["Name", "name", "Properties", "properties"])?;
        let node = old.or(new).unwrap_or(owner);
        let Some(name) = node.string()?.map(|name| name.into_owned()) else {
            return Ok(());
        };
        let looks = match textures.or(properties) {
            Some(properties) => signed(properties)?,
            None => None,
        };
        // What Mojang signed is a player's.
        if looks == Some(true) || !worded(&name) || is_account(&name) {
            return Ok(());
        }
        let key = format!("item.{}", slug(&name));
        if self.role == Role::Follows || (looks.is_some() && self.version < CHECKED_PROFILES) {
            if let Some(sketches) = &mut self.found.sketches {
                sketches.next = Some(Stands::Owner);
            }
            return self.string(node, Class::Name(Named::Item), Lane::Names, &key);
        }
        let lane = Lane::Names;
        let lost = self.lost(&name);
        let lost = Lost { lane, key, ..lost };
        self.found.stays.push((lost, Reason::Game));
        Ok(())
    }

    fn title<N: Located>(&mut self, title: N, label: Option<&str>) -> Parse<()> {
        let key = format!("{}.title", slug(label.unwrap_or("book")));
        self.string(title, Class::Title, Lane::Books, &key)
    }

    pub fn pages<N: Located>(&mut self, pages: N, label: Option<&str>, written: bool) -> Parse<()> {
        if pages.kind() != Kind::List {
            return Ok(());
        }
        let book = slug(label.unwrap_or("book"));
        let encoded = self.encoded();
        let mut number = 0;
        let whole = Frame::Book {
            signed: written,
            generation: 0,
            pages: 0,
        };
        self.framed_once(whole, |visitor| {
            pages.items(&mut |page| {
                number += 1;
                let now = visitor.found.sketches.as_mut().and_then(Sketches::now);
                if let Some(Frame::Book { pages, .. }) = now {
                    *pages = number;
                }
                let Some(page) = raw(page)? else {
                    return Ok(());
                };
                if written {
                    let key = format!("{book}.page.{number}");
                    visitor.component(page, Class::Page, encoded, Lane::Books, &key)
                } else {
                    let key = format!("{book}.quill.{number}");
                    visitor.string(page, Class::Quill, Lane::Books, &key)
                }
            })
        })
    }

    // --- the save's own files --------------------------------------------------

    /// `level.dat`: the map's name in the world list, the person's own
    /// things, and before Java 26.1 the boss bars.
    pub fn level(&mut self, data: Tag<'_>) -> Parse<()> {
        if let Some(name) = data.get(b"LevelName") {
            self.at_key("level");
            self.string(name, Class::Text, Lane::Level, "name")?;
        }
        if let Some(player) = data.get(b"Player") {
            self.tree(player, Around::Entity, None)?;
        }
        data.get(b"CustomBossEvents")
            .map_or(Ok(()), |bars| self.boss_bars(bars))
    }

    pub fn boss_bars(&mut self, bars: Tag<'_>) -> Parse<()> {
        bars.members(&mut |id, bar| {
            let [old, new] = bar.fields(["Name", "name"])?;
            self.at_key(&format!("bossbar.{}", slug(id)));
            let [color, overlay] = bar.fields(["Color", "Overlay"])?;
            let frame = Frame::Bar {
                color: id_of(&color)?,
                overlay: id_of(&overlay)?,
            };
            self.framed(|| frame, |visitor| visitor.level_text(old.or(new), "name"))
        })
    }

    fn level_text(&mut self, text: Option<Tag<'_>>, key: &str) -> Parse<()> {
        match text {
            Some(text) => self.component(text, Class::Text, self.encoded(), Lane::Level, key),
            None => Ok(()),
        }
    }

    /// [`Self::level_text`] of an objective or a team. Before Java 1.13 they
    /// were plain strings, and a longer one than the game sends disconnects
    /// everyone who joins.
    fn scoreboard_text(&mut self, text: Option<Tag<'_>>, key: &str) -> Parse<()> {
        match text {
            Some(text) if self.version < NEW_COMMANDS => {
                let class = if key == "name" {
                    Class::Title
                } else {
                    Class::Affix
                };
                self.string(text, class, Lane::Level, &format!("old_{key}"))
            }
            text => self.level_text(text, key),
        }
    }

    /// Objectives, teams and the scores. Their IDs are never text, and an
    /// objective nobody named is called by its ID.
    pub fn scoreboard_file(&mut self, data: Tag<'_>) -> Parse<()> {
        if self.found.sketches.is_none() {
            return self.scoreboard_texts(data);
        }
        let board = Frame::Board(Box::new(Scoreboard::of(data)?));
        self.framed(|| board, |visitor| visitor.scoreboard_texts(data))
    }

    fn scoreboard_texts(&mut self, data: Tag<'_>) -> Parse<()> {
        self.lane = Lane::Level;
        let [objectives, teams, scores, slots] =
            data.fields(["Objectives", "Teams", "PlayerScores", "DisplaySlots"])?;
        for (slot, objective) in slots.into_iter().flat_map(Tag::compound) {
            self.displayed(slot, &objective.string().unwrap_or_default());
        }
        for (list, of) in [
            (objectives, "objective"),
            (teams, "team"),
            (scores, "score"),
        ] {
            for thing in list.into_iter().flat_map(Tag::list) {
                let [
                    id,
                    name,
                    prefix,
                    suffix,
                    display,
                    format,
                    members,
                    objective,
                ] = thing.fields([
                    "Name",
                    "DisplayName",
                    "MemberNamePrefix",
                    "MemberNameSuffix",
                    "display",
                    "format",
                    "Players",
                    "Objective",
                ])?;
                let holder = id;
                let id = id.and_then(Tag::string).unwrap_or_default();
                if of == "score" && display.is_none() && format.is_none() && !on_a_list(&id) {
                    continue;
                }
                self.at_key(&format!("{of}.{}", slug(&id)));
                let by_id = match name {
                    Some(name) => self.plain_text(name, true)? == id,
                    None => false,
                };
                match of {
                    "objective" if by_id => self
                        .in_slot(Slot::Title(id.to_string()), |visitor| {
                            visitor.scoreboard_text(name, "name")
                        })?,
                    // Nothing shows what a team is called.
                    _ if by_id => {}
                    _ => self.scoreboard_text(name.or(display), "name")?,
                }
                self.scoreboard_text(prefix, "prefix")?;
                for member in members.into_iter().flat_map(Tag::list) {
                    self.holder_string(member, "", Does::Joins)?;
                }
                if let (Some(holder), Some(objective)) = (holder, id_of(&objective)?) {
                    let does = match display {
                        Some(_) => Does::Covers,
                        None => Does::Gives,
                    };
                    self.holder_string(holder, &objective, does)?;
                }
                self.scoreboard_text(suffix, "suffix")?;
                self.level_text(format.and_then(|format| format.get(b"value")), "score")?;
            }
        }
        Ok(())
    }

    /// A map item's banners: the game drops one whose name is no longer the
    /// banner's own.
    pub fn map(&mut self, data: Tag<'_>) -> Parse<()> {
        for banner in data.get(b"banners").into_iter().flat_map(Tag::list) {
            let [old, new] = banner.fields(["Name", "name"])?;
            if let Some(name) = old.or(new) {
                self.framed(
                    || Frame::Map,
                    |visitor| visitor.name(name, "container", false),
                )?;
            }
        }
        Ok(())
    }

    /// A structure template's blocks and entities.
    pub fn template(&mut self, root: Tag<'_>) -> Parse<()> {
        let mut number = 0;
        for (list, around) in [
            (b"blocks".as_slice(), Around::Block),
            (b"entities", Around::Entity),
        ] {
            for thing in root.get(list).into_iter().flat_map(Tag::list) {
                if let Some(data) = thing.get(b"nbt") {
                    number += 1;
                    if let Some(sketches) = &mut self.found.sketches {
                        sketches.block = template_block(root, thing);
                    }
                    self.within(&format!("{number}"), |visitor| {
                        visitor.tree(data, around, None)
                    })?;
                }
            }
        }
        Ok(())
    }

    // --- names something looks for --------------------------------------------

    /// A name a selector or a lock compares with; write it like the rest.
    fn wanted<N: Located>(&mut self, node: N, name: String, writable: bool) {
        let answers = self.answers.filter(|_| writable);
        if let Some(chosen) = answers.and_then(|answers| answers.name(&name, Named::Entity)) {
            node.replace(&mut self.edits, chosen, self.escapes);
            if std::mem::take(&mut self.edits.refused) {
                self.found
                    .refused
                    .push(Unit::of(Class::Name(Named::Entity), &name));
            }
        }
        self.found.wanted.push((name, writable));
    }

    /// The name of the item a container opens for.
    pub(super) fn opens_for<N: Located>(&mut self, node: N) -> Parse<()> {
        if let Some(name) = node.string()?.filter(|name| !name.is_empty()) {
            let name = name.into_owned();
            self.wanted(node, name, true);
        }
        Ok(())
    }

    /// `@e[type=villager,name="Guide",nbt={…}]`. Anything but a selector is
    /// left alone.
    pub fn selector(&mut self, document: Text<'_>) -> Parse<()> {
        let document = document.trim();
        let text = document.text;
        let Some(open) = text.strip_prefix('@').and_then(|rest| rest.find('[')) else {
            return Ok(());
        };
        let kind = &text[1..open + 1];
        let Some(body) = text.strip_suffix(']') else {
            return Err("an unfinished selector");
        };
        let arguments = document.slice(open + 2..body.len());
        let mut options = Vec::new();
        let mut at = 0;
        let bytes = arguments.text.as_bytes();
        while at < bytes.len() {
            let end = until(bytes, at, b",")?;
            options.push(arguments.slice(at..end));
            at = end + 1;
        }
        // These only ever match players, and their names are their own.
        let players = matches!(kind, "a" | "p" | "r")
            || options.iter().any(|option| {
                matches!(option.trim().text, "type=player" | "type=minecraft:player")
            });
        let mut ranges = HashMap::new();
        for option in options {
            let Some(equals) = option.text.find('=') else {
                continue;
            };
            let key = option.text[..equals].trim();
            let mut operand = option.slice(equals + 1..option.text.len()).trim();
            if operand.text.starts_with('!') {
                operand = operand.slice(1..operand.text.len()).trim();
            }
            match key {
                "name" if !players => self.wanted_name(operand)?,
                "distance" | "x" | "y" | "z" | "dx" | "dy" | "dz" | "r" => {
                    ranges.insert(key.to_owned(), operand.text.to_owned());
                }
                "nbt" => {
                    let value = operand.value(value::parse_command(operand.text, operand.at)?);
                    let standing = self.standing.take();
                    let read = self.comparing(|visitor| visitor.tree(value, Around::Entity, None));
                    self.standing = standing;
                    read?;
                }
                _ => {}
            }
        }
        if players {
            self.area = self.searched(&ranges);
        }
        Ok(())
    }

    /// The box a selector's ranges leave, when they start somewhere known.
    fn searched(&self, ranges: &HashMap<String, String>) -> Option<Cuboid> {
        let number = |key: &str| ranges.get(key).map(|value| value.parse::<f64>().ok());
        let own = match super::place::order(&self.trail)?.spot {
            Spot::At(at) => at.map(Some),
            Spot::Unknown => [None; 3],
        };
        let mut corner = [0.0; 3];
        for (axis, key) in ["x", "y", "z"].into_iter().enumerate() {
            corner[axis] = number(key).unwrap_or(own[axis])?;
        }
        let size = ["dx", "dy", "dz"].map(number);
        if size.iter().any(Option::is_some) {
            let size = size.map(|size| size.unwrap_or(Some(0.0)));
            return Some(Cuboid::along(corner, [size[0]?, size[1]?, size[2]?]));
        }
        // `..5`, `2..5`, and before Java 1.13 `r=5`.
        let reach = match (ranges.get("distance"), ranges.get("r")) {
            (Some(range), _) => range.rsplit("..").next()?.parse().ok()?,
            (None, Some(range)) => range.parse().ok()?,
            _ => return None,
        };
        (reach < 512.0).then(|| Cuboid::around(corner, reach))
    }

    fn wanted_name(&mut self, operand: Text<'_>) -> Parse<()> {
        if operand.text.is_empty() {
            return Ok(());
        }
        let writable = self.version >= NEW_COMMANDS && !operand.text.contains("$(");
        if operand.text.starts_with(['"', '\'']) {
            let value = operand.value(value::parse_command(operand.text, operand.at)?);
            if let Some(name) = value.value.text()? {
                self.wanted(value, name.into_owned(), writable);
            }
            return Ok(());
        }
        let name = operand.text.to_owned();
        let answers = self.answers.filter(|_| writable);
        if let Some(chosen) = answers.and_then(|answers| answers.name(&name, Named::Entity)) {
            let bare = chosen
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'));
            let token = if bare {
                chosen.to_owned()
            } else {
                format!("\"{}\"", chosen.replace('\\', "\\\\").replace('"', "\\\""))
            };
            self.edits.put(
                operand.at..operand.at + operand.text.len(),
                token,
                operand.map,
            );
        }
        self.found.wanted.push((name, writable));
        Ok(())
    }

    /// Strings whose reader is unknown: a function's arguments, a value a
    /// command stores. A name found here stays as it is everywhere.
    pub fn strays<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::String => {
                if let Some(text) = node.string()?.filter(|text| worded(text)) {
                    let text = text.into_owned();
                    if let Ok(plain) = self.plain_text(node, true)
                        && plain != text
                    {
                        let lost = self.lost(&plain);
                        self.found.strays.push(lost);
                    }
                    let lost = self.lost(&text);
                    self.found.strays.push(lost);
                }
                Ok(())
            }
            Kind::List if self.typed(node)? => Ok(()),
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.strays(item))),
            Kind::Object => {
                self.nested(|visitor| node.members(&mut |_, value| visitor.strays(value)))
            }
            Kind::Other => Ok(()),
        }
    }

    // --- command storage ------------------------------------------------------

    /// What a map keeps in command storage at `slot`: items and components
    /// are what they are anywhere, and a plain string could be an ID.
    pub fn stored<N: Located>(&mut self, node: N, slot: &Slot) -> Parse<()> {
        match node.kind() {
            Kind::String => self.kept(node, slot),
            Kind::List if self.typed(node)? => Ok(()),
            Kind::List => self.nested(|visitor| {
                let mut index = 0;
                node.items(&mut |item| {
                    index += 1;
                    visitor.within(&format!("{index}"), |visitor| visitor.stored(item, slot))
                })
            }),
            Kind::Object => {
                let [text, id, tag, components, name] =
                    node.fields(["text", "id", "tag", "components", "CustomName"])?;
                if says(text)? {
                    return self.loose(node);
                }
                if name.is_some() || (id.is_some() && (tag.is_some() || components.is_some())) {
                    return self.tree(node, Around::Entity, None);
                }
                self.nested(|visitor| {
                    node.members(&mut |key, value| {
                        let slot = slot.member(key);
                        visitor.within(&slug(key), |visitor| visitor.stored(value, &slot))
                    })
                })
            }
            Kind::Other => Ok(()),
        }
    }

    /// A file of command storage: its contents by the rest of their IDs.
    pub fn storage_file(&mut self, namespace: &str, contents: Tag<'_>) -> Parse<()> {
        self.nested(|visitor| {
            contents.members(&mut |name, value| {
                let slot = Slot::stored(&format!("{namespace}:{name}"), "");
                visitor.within(&slug(name), |visitor| visitor.stored(value, &slot))
            })
        })
    }

    /// The arguments a command gives the function `id`.
    pub fn given<N: Located>(&mut self, id: Option<&str>, node: N) -> Parse<()> {
        let Some(function) = id.filter(|id| !id.starts_with('#')) else {
            return self.strays(node);
        };
        self.nested(|visitor| {
            node.members(&mut |name, value| {
                if value.kind() != Kind::String {
                    return visitor.strays(value);
                }
                let slot = Slot::Argument {
                    function: function.to_owned(),
                    name: name.to_owned(),
                };
                visitor.within(&slug(name), |visitor| visitor.kept(value, &slot))
            })
        })
    }

    /// A string a map keeps for later: a component, or words that may be
    /// anything.
    fn kept<N: Located>(&mut self, node: N, slot: &Slot) -> Parse<()> {
        let Some(text) = node.string()?.map(|text| text.into_owned()) else {
            return Ok(());
        };
        if is_component(&text) {
            return self.loose(node);
        }
        if let Some(function) = &self.function {
            for name in arguments(&text) {
                let own = Slot::Argument {
                    function: function.clone(),
                    name: name.to_owned(),
                };
                self.found.uses.push((own, Use::To(slot.clone())));
                self.handed_on.push(name.to_owned());
            }
        }
        self.in_slot(slot.clone(), |visitor| {
            visitor.string(node, Class::Kept, visitor.lane, "words")
        })
    }

    /// What `read` finds is text only where the words in `slot` come to be
    /// shown.
    fn in_slot<T>(&mut self, slot: Slot, read: impl FnOnce(&mut Self) -> T) -> T {
        let role = std::mem::replace(&mut self.role, Role::Kept);
        self.slot = Some(slot);
        let result = read(self);
        self.slot = None;
        self.role = role;
        result
    }

    /// An objective comes to be shown at `slot`: its title there, and on the
    /// sidebar everyone who has a score in it.
    pub(super) fn displayed(&mut self, slot: &[u8], objective: &str) {
        let sidebar = on_the_sidebar(slot);
        if objective.is_empty() || !(sidebar || below_names(slot)) {
            return;
        }
        let title = Slot::Title(objective.to_owned());
        self.found.uses.push((title, Use::Words));
        if sidebar {
            self.found.sidebar.push(objective.to_owned());
        }
    }

    /// Line `number` of a function.
    pub fn function_line(&mut self, number: u32, line: Text<'_>) {
        self.printed.clear();
        self.handed_on.clear();
        self.step(Step::Line(number), |visitor| visitor.command(line));
        if line.text.starts_with('$') {
            self.macro_line(line.text);
        }
    }

    /// What a macro line does with the arguments of its function.
    fn macro_line(&mut self, line: &str) {
        let Some(function) = self.function.clone() else {
            return;
        };
        let mut left: HashMap<&str, (usize, bool)> = HashMap::new();
        for name in arguments(line) {
            left.entry(name).or_default().0 += 1;
        }
        for name in std::mem::take(&mut self.printed) {
            if let Some((count, shown)) = left.get_mut(name.as_str()) {
                *count = count.saturating_sub(1);
                *shown = true;
            }
        }
        for name in std::mem::take(&mut self.handed_on) {
            if let Some((count, _)) = left.get_mut(name.as_str()) {
                *count = count.saturating_sub(1);
            }
        }
        for (name, (count, shown)) in left {
            let slot = Slot::Argument {
                function: function.clone(),
                name: name.to_owned(),
            };
            if shown {
                self.found.uses.push((slot.clone(), Use::Words));
            }
            if count > 0 {
                self.found.uses.push((slot, Use::Other));
            }
        }
    }

    /// A component in the map's data. The map may take one apart before
    /// anything shows it, and then it needn't be one the game can read.
    fn loose<N: Located>(&mut self, node: N) -> Parse<()> {
        let Ok(text) = self.plain_text(node, true) else {
            let text = node.string()?.map(|text| said(&text).to_owned());
            self.passed_on(&text.unwrap_or_default());
            return Ok(());
        };
        if letters_of(&text) == 1 && !text.contains(is_word) {
            return Ok(());
        }
        let role = self.role;
        if role != Role::Follows {
            self.role = Role::Loose;
        }
        let result = self.component(node, Class::Text, true, Lane::Storage, "text");
        self.role = role;
        result
    }

    // --- files of the resource pack ------------------------------------------------

    /// A line of a text file. The game puts the player's name where the
    /// ending has `PLAYERNAME`, and a line of old credits after `[C]` in the
    /// middle.
    pub fn file_line(&mut self, line: Text<'_>) {
        let mut line = line.trim();
        if line.text.starts_with(CENTRED) {
            line = line.slice(CENTRED.len()..line.text.len());
        }
        if is_games(line.text) || line.text.starts_with(CREDITED) {
            return;
        }
        let mut parts = Vec::new();
        for (index, text) in line.text.split(PLAYER).enumerate() {
            parts.extend((index > 0).then_some(Part::Value));
            parts.push(Part::plain(text));
        }
        let unit = Unit {
            class: Class::Line,
            lines: vec![parts],
        };
        let answer = self.unit(&unit, self.lane, "line", None, true);
        self.sketch_plain(line.text, line.at, Class::Line, None);
        let Some(answer) = answer else {
            return;
        };
        let new = &answer[0];
        let mut out = String::with_capacity(line.text.len());
        for place in 0..unit.lines[0].len() {
            let part = new.order.get(place).copied().unwrap_or(place);
            match (&unit.lines[0][part], &new.texts[part]) {
                (Part::Value, _) => out.push_str(PLAYER),
                (_, Some(text)) => out.push_str(text),
                (part, None) => out.push_str(part.text().unwrap_or_default()),
            }
            let added = new.added.iter().filter(|(at, _)| *at == place);
            out.extend(added.map(|(_, words)| words.as_str()));
        }
        let range = line.at..line.at + line.text.len();
        self.edits.put(range, out, line.map);
    }

    /// What a map's credits say of those they name. The names stay.
    pub fn credits<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| {
                let mut index = 0;
                node.items(&mut |item| {
                    index += 1;
                    visitor.within(&format!("{index}"), |visitor| visitor.credits(item))
                })
            }),
            Kind::Object => {
                let [section] = node.fields(["section"])?;
                if id_of(&section)?.is_some_and(|section| is_games(&section)) {
                    return Ok(());
                }
                self.nested(|visitor| {
                    node.members(&mut |key, value| match key {
                        "section" | "discipline" | "title" => visitor.within(key, |visitor| {
                            visitor.string(value, Class::Line, visitor.lane, "line")
                        }),
                        "disciplines" | "titles" => visitor.credits(value),
                        _ => Ok(()),
                    })
                })
            }
            _ => Ok(()),
        }
    }

    // --- data pack files ----------------------------------------------------------

    /// A component of a data pack file, under the current key.
    pub fn described<N: Located>(&mut self, node: N, lane: Lane, key: &str) -> Parse<()> {
        self.component(node, Class::Text, false, lane, key)
    }

    /// Item functions, wherever a loot table or an item modifier nests them.
    /// What an item's lore and pages are called by follows its name.
    pub fn loot<N: Located>(&mut self, node: N) -> Parse<()> {
        let key = self.key.clone();
        let result = self.of_item(None, |visitor| visitor.loot_entry(node));
        self.key = key;
        result
    }

    fn loot_entry<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.loot_entry(item))),
            Kind::Object => self.nested(|visitor| {
                let [function, kind, name] = node.fields(["function", "type", "name"])?;
                // Java 26.3 says which function it is as an entry says what it gives.
                let read = match (id_of(&function)?, id_of(&kind)?) {
                    (Some(function), _) => {
                        visitor.loot_function(node, &function)?;
                        true
                    }
                    (None, Some(kind)) => visitor.loot_function(node, &kind)?,
                    (None, None) => false,
                };
                if !read && let Some(name) = id_of(&name)? {
                    visitor.key = slug(name.rsplit(['/', ':']).next().unwrap_or(&name));
                    return visitor.of_item(Some(&name), |visitor| visitor.loot_members(node));
                }
                visitor.loot_members(node)
            }),
            _ => Ok(()),
        }
    }

    fn loot_members<N: Located>(&mut self, node: N) -> Parse<()> {
        node.members(&mut |key, value| match key {
            "pools" | "entries" | "children" | "functions" | "modifier" | "on_pass" | "on_fail" => {
                self.loot_entry(value)
            }
            "value" => self.loot_entry(value),
            "conditions" | "condition" | "predicate" | "item_filter" => {
                self.comparing(|visitor| visitor.predicate(value))
            }
            _ => self.number(value),
        })
    }

    /// What may be a number of a loot table, and that someone's score.
    fn number<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.number(item))),
            Kind::Object => self.nested(|visitor| {
                visitor.whose_score(node)?;
                node.members(&mut |_, value| visitor.number(value))
            }),
            _ => Ok(()),
        }
    }

    /// `{"type":"fixed","name":"Kills"}`, in a loot table or a predicate.
    fn whose_score<N: Located>(&mut self, node: N) -> Parse<()> {
        let [kind, name] = node.fields(["type", "name"])?;
        let kind = id_of(&kind)?;
        let fixed = matches!(kind.as_deref(), Some("fixed" | "minecraft:fixed"));
        match name.filter(|_| fixed) {
            Some(name) => self.holder_string(name, "", Does::Asks),
            None => Ok(()),
        }
    }

    /// `false` for one without text or names in it.
    fn loot_function<N: Located>(&mut self, node: N, function: &str) -> Parse<bool> {
        let [name, lore, pages, title, components, tag, data] = node.fields([
            "name",
            "lore",
            "pages",
            "title",
            "components",
            "tag",
            "data",
        ])?;
        match (
            function.strip_prefix("minecraft:").unwrap_or(function),
            name,
            lore,
            pages,
        ) {
            ("set_name", Some(name), ..) => {
                let text = self.plain_text(name, false)?;
                if worded(&text) {
                    self.key = slug(&text);
                }
                let key = format!("item.{}", slug(&text));
                self.component(name, Class::Name(Named::Item), false, Lane::Names, &key)
            }
            ("set_lore", _, Some(lore), _) => {
                let label = self.key.clone();
                self.lore(lore, Some(&label), false)
            }
            ("set_written_book_pages", _, _, Some(pages)) => {
                let label = self.key.clone();
                self.pages(pages, Some(&label), true)
            }
            ("set_writable_book_pages", _, _, Some(pages)) => {
                let label = self.key.clone();
                self.pages(pages, Some(&label), false)
            }
            ("set_book_cover", ..) => {
                if let Some(title) = title.map(raw).transpose()?.flatten() {
                    let label = title.string()?.map(|title| title.into_owned());
                    self.title(title, label.as_deref())?;
                }
                let [author] = node.fields(["author"])?;
                author.map_or(Ok(()), |author| self.author(author))
            }
            ("set_components", ..) => match components {
                Some(components) => {
                    let label = self.key.clone();
                    self.item_components(components, Some(&label))
                }
                None => Ok(()),
            },
            ("set_custom_data", ..) => {
                tag.map_or(Ok(()), |tag| self.snbt_data(tag, Slot::Own(Vec::new())))
            }
            ("copy_nbt" | "copy_custom_data", ..) => self.copied(node),
            // Which map item it is, before Java 1.13.
            ("set_data", ..) => {
                let item = self.trail.iter().rev().find_map(|step| match step {
                    Step::Item(item) => Some(item.id.as_str()),
                    _ => None,
                });
                if let Some(data) = data.filter(|_| item == Some("filled_map")) {
                    self.map_item(data);
                }
                Ok(())
            }
            ("set_nbt", ..) => match tag {
                Some(tag) if tag.kind() == Kind::String => {
                    let label = self.key.clone();
                    tag.open(self, &mut |visitor, document| {
                        let value = value::parse_command(document.text, document.at)?;
                        visitor.tag(document.value(value), Some(&label))
                    })?;
                    Ok(())
                }
                _ => Ok(()),
            },
            _ => return Ok(false),
        }?;
        Ok(true)
    }

    /// An item gets what something else has in its data.
    fn copied<N: Located>(&mut self, node: N) -> Parse<()> {
        let [source, ops] = node.fields(["source", "ops"])?;
        let storage = match source.filter(|source| source.kind() == Kind::Object) {
            Some(source) => id_of(&source.fields::<1>(["source"])?[0])?,
            None => None,
        };
        let Some(ops) = ops.filter(|ops| ops.kind() == Kind::List) else {
            return Ok(());
        };
        ops.items(&mut |op| {
            let [from, to] = op.fields(["source", "target"])?;
            let (Some(from), Some(to)) = (id_of(&from)?, id_of(&to)?) else {
                return Ok(());
            };
            let from = match &storage {
                Some(storage) => Some(Slot::stored(storage, &from)),
                None => Slot::own(&from),
            };
            let to = Slot::own(&format!("tag.{to}"));
            let copy = from.zip(to).map(|(from, to)| (from, Use::To(to)));
            self.found.uses.extend(copy);
            Ok(())
        })
    }

    /// Conditions on items and entities: their names have to match what the
    /// map gives out.
    pub fn predicate<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.predicate(item))),
            Kind::Object => self.nested(|visitor| {
                visitor.whose_score(node)?;
                node.members(&mut |key, value| match key {
                    "nbt" if value.kind() == Kind::String => {
                        value.open(visitor, &mut |visitor, document| {
                            let value = value::parse_command(document.text, document.at)?;
                            visitor.pattern(document.value(value))
                        })?;
                        Ok(())
                    }
                    "components" if value.kind() == Kind::Object => {
                        visitor.item_components(value, None)
                    }
                    "minecraft:written_book_content"
                    | "written_book_content"
                    | "minecraft:custom_data"
                    | "custom_data" => match value.kind() {
                        Kind::String => visitor.strays(value),
                        _ => visitor.tested(value, &Slot::Own(Vec::new())),
                    },
                    _ => visitor.predicate(value),
                })
            }),
            _ => Ok(()),
        }
    }

    /// NBT something is matched with: an item's own tag, or anything around it.
    pub fn pattern<N: Located>(&mut self, node: N) -> Parse<()> {
        let [display, title, pages] = node.fields(["display", "title", "pages"])?;
        if display.or(title).or(pages).is_some() {
            self.tag(node, None)
        } else {
            self.tree(node, Around::Entity, None)
        }
    }

    /// What an advancement says to players.
    pub fn advancement<N: Located>(
        &mut self,
        root: N,
        title: Option<N>,
        description: Option<N>,
    ) -> Parse<()> {
        let looked_at = self.found.sketches.is_some();
        let shown = looked_at.then(|| Shown::of(root)).transpose()?;
        self.framed(
            || shown.map_or(Frame::Alone, Frame::Advancement),
            |visitor| {
                for (text, key) in [(title, "title"), (description, "description")] {
                    if let Some(text) = text {
                        visitor.described(text, Lane::Advancements, key)?;
                    }
                }
                Ok(())
            },
        )
    }

    /// A dialog since Java 1.21.6, from a file or a command.
    pub fn dialog<N: Located>(&mut self, node: N, lane: Lane) -> Parse<()> {
        let looked_at = self.found.sketches.is_some();
        let whole = looked_at.then(|| Dialogue::of(node)).transpose()?;
        match whole.flatten() {
            Some(dialog) => self.framed(
                || Frame::Dialog(Box::new(dialog)),
                |visitor| visitor.dialog_texts(node, lane),
            ),
            None => self.dialog_texts(node, lane),
        }
    }

    fn dialog_texts<N: Located>(&mut self, node: N, lane: Lane) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| {
                let mut index = 0;
                node.items(&mut |item| {
                    index += 1;
                    visitor.within(&format!("{index}"), |visitor| visitor.dialog(item, lane))
                })
            }),
            Kind::Object => self.nested(|visitor| {
                node.members(&mut |key, value| match key {
                    "title" | "external_title" | "label" | "tooltip" | "contents" | "display" => {
                        visitor.described(value, lane, key)
                    }
                    "description" => {
                        let [contents] = value.fields(["contents"])?;
                        visitor.described(contents.unwrap_or(value), lane, key)
                    }
                    "item" => visitor.tree(value, Around::Other, None),
                    "command" | "template" => visitor.nested_command(value),
                    "options" => visitor.within(key, |visitor| visitor.options(value, lane)),
                    // Around a slider's number, as `%s: %s`.
                    "label_format" => visitor.looked_up(value, lane, key),
                    // A command gets what is in the field.
                    "initial" => {
                        if let Some(text) = value.string()? {
                            visitor.passed_on(&text);
                        }
                        Ok(())
                    }
                    _ => visitor.within(&slug(key), |visitor| visitor.dialog(value, lane)),
                })
            }),
            _ => Ok(()),
        }
    }

    /// A dialog that a click or a command has in it.
    pub(super) fn opened<N: Located>(&mut self, dialog: N) -> Parse<()> {
        let lane = self.lane;
        self.within("dialog", |visitor| visitor.dialog(dialog, lane))
    }

    /// What a dialog has to choose from. An option that doesn't say how it is
    /// shown is shown as the command gets it.
    fn options<N: Located>(&mut self, options: N, lane: Lane) -> Parse<()> {
        let mut index = 0;
        options.items(&mut |option| {
            index += 1;
            self.within(&format!("{index}"), |visitor| {
                let [id, display] = option.fields(["id", "display"])?;
                let alone = option.kind() == Kind::String;
                match id.or(Some(option)).filter(|_| display.is_none()) {
                    Some(id) => visitor.option(id, lane, alone),
                    None => visitor.dialog(option, lane),
                }
            })
        })
    }

    fn option<N: Located>(&mut self, id: N, lane: Lane, alone: bool) -> Parse<()> {
        let Some(text) = id.string()? else {
            return Ok(());
        };
        let unit = Unit::of(Class::Text, &text);
        let answer = self.unit(&unit, lane, "display", None, false);
        self.sketch_plain(&text, id.start(), Class::Text, None);
        if let Some(answer) = answer
            && let Some(Some(chosen)) = answer[0].texts.first()
        {
            id.show_as(&mut self.edits, chosen, alone);
            if std::mem::take(&mut self.edits.refused) {
                self.found.refused.push(unit);
            }
        }
        Ok(())
    }

    /// How a world is made: what a bed says where nobody can sleep, and what
    /// is put into the blocks of a structure.
    pub fn generation<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.generation(item))),
            Kind::Object => self.nested(|visitor| {
                node.members(&mut |key, value| match key {
                    "error_message" => visitor.described(value, Lane::Descriptions, key),
                    // Before Java 1.20 it was the latter.
                    "block_entity_modifier" | "output_nbt" => {
                        let [data] = value.fields(["data"])?;
                        visitor.tree(data.unwrap_or(value), Around::Block, None)
                    }
                    _ => visitor.generation(value),
                })
            }),
            _ => Ok(()),
        }
    }
}

/// The ID a command names, with the namespace it can leave out; `None` for
/// one a macro completes.
pub(super) fn named(id: &str) -> Option<String> {
    let (tag, id) = match id.strip_prefix('#') {
        Some(id) => ("#", id),
        None => ("", id),
    };
    if id.is_empty() || id.contains("$(") {
        return None;
    }
    Some(if id.contains(':') {
        format!("{tag}{id}")
    } else {
        format!("{tag}minecraft:{id}")
    })
}

/// How the game reads a string that may hold a component.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Json,
    Plain,
    /// It opens an object and doesn't parse: neither, so it stays.
    Broken,
}

impl Read {
    fn of(text: &str, encoded: bool) -> Read {
        let start = text.trim_start();
        let list = start.starts_with('[');
        let object = start.starts_with('{') || (list && start.contains('{'));
        if !(object || (encoded && start.starts_with(['"', '[']))) {
            return Read::Plain;
        }
        if serde_json::from_str::<&serde_json::value::RawValue>(text).is_ok()
            || (object && value::parse_command(text, 0).is_ok())
        {
            Read::Json
        } else if encoded && (start.starts_with('{') || (list && start.contains("{\""))) {
            Read::Broken
        } else {
            Read::Plain
        }
    }
}

/// Whether there is no component in a string that should hold one.
fn is_blank(text: &str) -> bool {
    text.trim().is_empty() || text == NOTHING
}

/// Whether a translation would be taken for something else where a component
/// may be plain text.
pub(super) fn reads_as_json(text: &str) -> bool {
    Read::of(text, true) != Read::Plain
}

/// The game's own JSON reader is lenient: old maps have keys without quotes
/// and line breaks inside strings.
fn json<'t>(document: Text<'t>) -> Parse<value::Value<'t>> {
    value::parse_json(document.text, document.at)
        .or_else(|_| value::parse_command(document.text, document.at))
}

/// The names of the arguments a macro puts into `text`: `$(name)`.
pub(super) fn arguments(text: &str) -> impl Iterator<Item = &str> {
    text.split("$(")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once(')')?.0))
}

fn is_component(text: &str) -> bool {
    text.trim_start().starts_with(['{', '[', '"']) && Read::of(text, true) == Read::Json
}

/// Whether something with this `text` is a component, and no data of the map's
/// that has one there.
fn says<N: Node>(text: Option<N>) -> Parse<bool> {
    let Some(text) = text.filter(|text| text.kind() == Kind::String) else {
        return Ok(false);
    };
    let text = text.string()?;
    Ok(text.is_some_and(|text| text.trim_start().starts_with('"') || !is_component(&text)))
}

/// The first words of a component that isn't valid JSON.
fn said(component: &str) -> &str {
    let mut parts = component.split("\"text\":\"").skip(1);
    let words = parts.next().and_then(|rest| rest.split('"').next());
    words.unwrap_or(component)
}

/// Whether the textures in a head's properties are signed; `None` without any.
fn signed<N: Located>(properties: N) -> Parse<Option<bool>> {
    let list = match properties.kind() {
        Kind::Object => match properties.fields(["textures"])? {
            [Some(list)] => list,
            _ => return Ok(None),
        },
        _ => properties,
    };
    let mut signed = None;
    if list.kind() == Kind::List {
        list.items(&mut |texture| {
            let [old, new] = texture.fields(["Signature", "signature"])?;
            signed = Some(signed == Some(true) || old.or(new).is_some());
            Ok(())
        })?;
    }
    Ok(signed)
}

/// What Java 1.12 counts of a command, and who gets the number.
const STATS: [[&str; 2]; 5] = [
    ["SuccessCountName", "SuccessCountObjective"],
    ["AffectedBlocksName", "AffectedBlocksObjective"],
    ["AffectedEntitiesName", "AffectedEntitiesObjective"],
    ["AffectedItemsName", "AffectedItemsObjective"],
    ["QueryResultName", "QueryResultObjective"],
];

/// Whether what an objective is shown in is the sidebar, everybody's or a
/// team's. Before Java 1.20.2 the file numbered them.
pub(super) fn on_the_sidebar(slot: &[u8]) -> bool {
    match slot.strip_prefix(b"slot_") {
        Some(number) => !matches!(number, b"0" | b"2"),
        None => slot.starts_with(b"sidebar"),
    }
}

pub(super) fn below_names(slot: &[u8]) -> bool {
    matches!(slot, b"below_name" | b"belowName" | b"slot_2")
}

pub(super) fn id_of<N: Node>(id: &Option<N>) -> Parse<Option<String>> {
    Ok(match id {
        Some(id) => id.string()?.map(|id| id.into_owned()),
        None => None,
    })
}

fn bold<N: Node>(node: N) -> Parse<bool> {
    let mut found = false;
    match node.kind() {
        Kind::List => node.items(&mut |item| {
            found |= bold(item)?;
            Ok(())
        })?,
        Kind::Object => node.members(&mut |key, value| {
            found |= match key {
                // Old generators wrote `"bold":"true"`, which works.
                "bold" => value.is_true() || value.string()?.as_deref() == Some("true"),
                "extra" | "with" => bold(value)?,
                _ => false,
            };
            Ok(())
        })?,
        _ => {}
    }
    Ok(found)
}

/// The unfiltered half of a Filterable; `None` when only a moderator's is kept.
fn raw<N: Located>(value: N) -> Parse<Option<N>> {
    if value.kind() != Kind::Object {
        return Ok(Some(value));
    }
    let [raw, filtered] = value.fields(["raw", "filtered"])?;
    Ok(match raw {
        Some(raw) => Some(raw),
        None => filtered.is_none().then_some(value),
    })
}

fn position(thing: Tag<'_>) -> Option<[i32; 3]> {
    if let (Some(x), Some(y), Some(z)) = (thing.get(b"x"), thing.get(b"y"), thing.get(b"z")) {
        return Some([x.int()?, y.int()?, z.int()?]);
    }
    let mut at = thing.get(b"Pos")?.list().map(Tag::double);
    let mut next = || Some(at.next()??.floor() as i32);
    Some([next()?, next()?, next()?])
}

/// What block `placed`, one of a structure template's, is.
fn template_block(root: Tag<'_>, placed: Tag<'_>) -> Option<String> {
    let state = usize::try_from(placed.get(b"state")?.int()?).ok()?;
    // A template with several looks has a palette for each.
    let several = || root.get(b"palettes")?.list().next();
    let palette = root.get(b"palette").or_else(several)?;
    let (block, _) = blocks::named(palette.list().nth(state)?)?;
    Some(block.into_owned())
}

/// The first of `ends` outside brackets and quotes, from `at`.
pub(super) fn until(bytes: &[u8], mut at: usize, ends: &[u8]) -> Parse<usize> {
    while let Some(byte) = bytes.get(at) {
        if ends.contains(byte) {
            return Ok(at);
        }
        at = crate::structured::datapack::command::after_fragment(bytes, at, 0)
            .ok_or("unbalanced quotes or brackets")?;
    }
    Ok(bytes.len())
}

impl Visitor<'_> {
    /// Read something that may be broken: then nothing of it counts, and the
    /// answer is `false`.
    fn attempt(&mut self, read: impl FnOnce(&mut Self) -> Parse<()>) -> bool {
        let mark = self.edits.mark();
        let (sites, wanted, strays) = (
            self.found.sites.len(),
            self.found.wanted.len(),
            self.found.strays.len(),
        );
        let (uses, starts, way) = (
            self.found.uses.len(),
            self.found.starts.len(),
            self.trail.len(),
        );
        let sidebar = self.found.sidebar.len();
        let state = (self.role, self.compared, self.escapes, self.depth);
        if read(self).is_ok() {
            return true;
        }
        self.edits.back_to(mark);
        for site in self.found.sites.drain(sites..) {
            if let (Some(score), Some(name)) = (site.score, site.unit.single()) {
                self.scores.remove(&(name.to_owned(), score));
            }
        }
        self.found.sidebar.truncate(sidebar);
        self.found.wanted.truncate(wanted);
        self.found.strays.truncate(strays);
        self.found.uses.truncate(uses);
        self.found.starts.truncate(starts);
        (self.role, self.compared, self.escapes, self.depth) = state;
        self.trail.truncate(way);
        self.shared = None;
        false
    }

    /// Read a command; one this reader can't follow is kept whole, so the
    /// names in it are left alone.
    pub fn command(&mut self, document: Text<'_>) {
        let document = document.trim();
        let start = document
            .text
            .find(|c| !matches!(c, '/' | '$'))
            .unwrap_or(document.text.len());
        let document = document.slice(start..document.text.len());
        if document.text.is_empty() {
            return;
        }
        let around = (
            self.standing.take(),
            std::mem::take(&mut self.stores_success),
        );
        let order = Order::new(self.ground());
        self.trail.push(Step::Order(Box::new(order)));
        self.shared = None;
        if !self.attempt(|visitor| visitor.run(document)) {
            self.unread(document.text);
        }
        self.ran = match self.trail.pop() {
            Some(Step::Order(order)) => Some(order),
            _ => None,
        };
        self.shared = None;
        (self.standing, self.stores_success) = around;
    }

    /// A component as a command takes it.
    pub fn component_argument(&mut self, document: Text<'_>, key: &str) -> Parse<()> {
        if document.text.is_empty() {
            return Ok(());
        }
        let value: At<'_> = document.value(value::parse_command(document.text, document.at)?);
        let escapes = std::mem::replace(&mut self.escapes, true);
        let result = self.as_message(key, |visitor| {
            visitor.component(value, Class::Text, false, visitor.lane, key)
        });
        self.escapes = escapes;
        result
    }

    /// The command is about this boss bar.
    pub(super) fn of_bar(&mut self, id: &str) {
        if let Some(sketches) = &mut self.found.sketches {
            sketches.bar = Some(id.to_owned());
        }
    }

    /// Read what the command shows a player.
    fn as_message<R>(&mut self, key: &str, read: impl FnOnce(&mut Self) -> R) -> R {
        if self.found.sketches.is_none() {
            return read(self);
        }
        let order = place::order(&self.trail);
        let frame = Frame::Message {
            key: key.to_owned(),
            runner: order.and_then(|order| order.runner.clone()),
            to: order.and_then(|order| order.to.clone()),
            when: order.map_or(Vec::new(), |order| order.when.clone()),
            bar: None,
        };
        self.framed(|| frame, read)
    }

    /// Everything to the end of the line, as chat prints it.
    pub fn chat(&mut self, document: Text<'_>, key: &str) -> Parse<()> {
        // Chat prints whom its selectors find, so what they look for stays.
        let bytes = document.text.as_bytes();
        let mut from = 0;
        while let Some(at) = document.text[from..].find('@') {
            let start = from + at;
            let end = until(bytes, start, b" \t").unwrap_or(start + 1);
            let selector = &document.text[start..end];
            if selector.contains("name") || selector.contains("nbt") {
                self.unread(selector);
            }
            from = end.max(start + 1);
        }
        self.raw_text(document, Class::Chat, key);
        Ok(())
    }

    /// An objective made without a title is called by its ID. A copy gives it
    /// one, after the `last` word of the command.
    pub fn untitled(&mut self, id: &str, last: Text<'_>) {
        let old = self.version < NEW_COMMANDS;
        let (class, key) = if old {
            (Class::Title, "old_name")
        } else {
            (Class::Text, "objective")
        };
        let unit = Unit::of(class, id);
        let answer = self.in_slot(Slot::Title(id.to_owned()), |visitor| {
            visitor.as_message(key, |visitor| {
                let answer = visitor.unit(&unit, visitor.lane, key, None, false);
                visitor.sketch_plain(id, last.at, class, None);
                answer
            })
        });
        if let Some(answer) = answer
            && let Some(Some(chosen)) = answer[0].texts.first()
            && chosen != id
        {
            let title = if old {
                chosen.clone()
            } else {
                serde_json::Value::from(chosen.as_str()).to_string()
            };
            let range = last.at..last.at + last.text.len();
            self.edits
                .put(range, format!("{} {title}", last.text), last.map);
        }
    }

    /// An objective's name before Java 1.13: the rest of the line, 32
    /// characters of it.
    pub fn old_objective(&mut self, document: Text<'_>) -> Parse<()> {
        self.raw_text(document, Class::Title, "old_name");
        Ok(())
    }

    /// Text a command takes as it stands, to the end of the line.
    fn raw_text(&mut self, document: Text<'_>, class: Class, key: &str) {
        let unit = Unit::of(class, document.text);
        let answer = self.as_message(key, |visitor| {
            let answer = visitor.unit(&unit, visitor.lane, key, None, false);
            visitor.sketch_plain(document.text, document.at, class, None);
            answer
        });
        if let Some(answer) = answer
            && let Some(Some(chosen)) = answer[0].texts.first()
        {
            if chosen.contains(char::is_control) || chosen.ends_with('\\') {
                self.found.refused.push(unit);
            } else {
                self.edits.put(
                    document.at..document.at + document.text.len(),
                    chosen.clone(),
                    document.map,
                );
            }
        }
    }

    pub(super) fn version(&self) -> i32 {
        self.version
    }
}
