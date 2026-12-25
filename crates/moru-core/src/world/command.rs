//! Minecraft's commands, old syntax and new: which arguments a player reads,
//! which items and entities they make, and which names they compare. A
//! command that isn't known is looked through for selectors and strings.
//! https://minecraft.wiki/w/Commands

use super::document::{At, Text};
use super::look::sketch::Frame;
use super::place::{Cuboid, Order, Spot, Started, Step, Thing, brief, option, ticks};
use super::scores::Does;
use super::slots::{Slot, Use};
use super::text::Class;
use super::typed::{Kept, Puts};
use super::visit::{Around, DIRECT_COMPONENTS, Lane, NEW_COMMANDS, Visitor, named, until};
use crate::structured::datapack::command::after_fragment;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{self, Kind, Parse};

/// A command's arguments, by their place in it.
#[derive(Clone, Copy)]
struct Arguments<'a> {
    document: Text<'a>,
    at: usize,
}

impl<'a> Arguments<'a> {
    fn new(document: Text<'a>) -> Self {
        Arguments { document, at: 0 }
    }

    /// The next one, with the brackets and quotes it holds spaces in.
    fn next(&mut self) -> Parse<Option<Text<'a>>> {
        let bytes = self.document.text.as_bytes();
        while bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        let start = self.at;
        while bytes.get(self.at).is_some_and(|b| !b.is_ascii_whitespace()) {
            self.at = after_fragment(bytes, self.at, 0).ok_or("unbalanced quotes or brackets")?;
        }
        Ok((self.at > start).then(|| self.document.slice(start..self.at)))
    }

    fn peek(&self) -> Parse<&'a str> {
        Ok(self.clone().next()?.map_or("", |next| next.text))
    }

    fn word(&mut self) -> Parse<&'a str> {
        Ok(self.next()?.map_or("", |next| next.text))
    }

    fn skip(&mut self, count: usize) -> Parse<()> {
        for _ in 0..count {
            self.next()?;
        }
        Ok(())
    }

    fn rest(&self) -> Text<'a> {
        self.document
            .slice(self.at.min(self.document.text.len())..self.document.text.len())
            .trim()
    }

    /// What was read since `at`, as the command says it.
    fn since(&self, at: usize) -> String {
        brief(&self.document.text[at..self.at], CONDITION_CHARS)
    }
}

/// A condition longer than this is an NBT test, whose start says enough.
const CONDITION_CHARS: usize = 160;

/// What `data` reads or writes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Block(Option<[i32; 3]>),
    Entity(String),
    Storage(String),
}

impl Target {
    /// What is at `path`, for telling it from anything else.
    fn at(&self, path: &str) -> String {
        format!("{self:?} {path}")
    }

    /// Where the map keeps what is at `path`, unless the game does.
    fn slot(&self, path: &str) -> Option<Slot> {
        match self {
            Target::Storage(storage) => Some(Slot::stored(storage, path)),
            _ => Slot::own(path),
        }
    }
}

/// What powers what is around it.
fn powers(block: &str) -> bool {
    let (id, states) = block.split_once('[').unwrap_or((block, ""));
    match id.strip_prefix("minecraft:").unwrap_or(id) {
        "redstone_block" | "redstone_torch" | "redstone_wall_torch" => true,
        "lever" => states.contains("powered=true"),
        _ => false,
    }
}

fn bare(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

const EXECUTE: [&str; 14] = [
    "align",
    "anchored",
    "as",
    "at",
    "facing",
    "if",
    "in",
    "on",
    "positioned",
    "rotated",
    "run",
    "store",
    "summon",
    "unless",
];

impl Visitor<'_> {
    pub(super) fn run(&mut self, document: Text<'_>) -> Parse<()> {
        let mut args = Arguments::new(document);
        // What runs a command can run one that does, thousands of times in one
        // command block.
        let name = loop {
            let name = bare(args.word()?);
            let name = name.strip_prefix('/').unwrap_or(name);
            let next = match name {
                "execute" => self.execute(args)?,
                "return" if args.peek()? == "run" => {
                    args.next()?;
                    Some(args.rest())
                }
                "return" => None,
                _ => break name,
            };
            match next {
                Some(next) => args = Arguments::new(next),
                None => return Ok(()),
            }
        };
        match name {
            "tellraw" => {
                self.addressed(&mut args, "tellraw")?;
                self.component_argument(args.rest(), name)
            }
            "title" => {
                self.addressed(&mut args, "title")?;
                let kind = match args.word()? {
                    "title" => "title",
                    "subtitle" => "subtitle",
                    "actionbar" => "actionbar",
                    _ => return Ok(()),
                };
                self.order().name = kind;
                self.component_argument(args.rest(), kind)
            }
            "say" | "me" | "teammsg" | "tm" => {
                self.order().name = match name {
                    "say" => "say",
                    "me" => "me",
                    _ => "teammsg",
                };
                let speaker = self.order().runner.as_deref();
                if let Some(speaker) = speaker.and_then(|runner| option(runner, "name")) {
                    let speaker = speaker.to_owned();
                    self.found.speakers.push(speaker);
                }
                self.chat(args.rest(), name)
            }
            "tell" | "msg" | "w" => {
                self.addressed(&mut args, "tell")?;
                self.chat(args.rest(), "tell")
            }
            "kick" => {
                self.addressed(&mut args, "kick")?;
                self.chat(args.rest(), name)
            }
            "bossbar" => match args.word()? {
                "add" => {
                    self.of_bar(args.word()?);
                    self.order().name = "bossbar";
                    self.component_argument(args.rest(), name)
                }
                "set" => {
                    self.of_bar(args.word()?);
                    if args.word()? == "name" {
                        self.order().name = "bossbar";
                        self.component_argument(args.rest(), name)
                    } else {
                        self.others(args)
                    }
                }
                _ => Ok(()),
            },
            "team" => match args.word()? {
                "add" => {
                    args.skip(1)?;
                    self.order().name = "team";
                    self.component_argument(args.rest(), name)
                }
                "modify" => {
                    args.skip(1)?;
                    self.order().name = "team";
                    match args.word()? {
                        "displayName" => self.component_argument(args.rest(), name),
                        kind @ ("prefix" | "suffix") => self.component_argument(args.rest(), kind),
                        _ => Ok(()),
                    }
                }
                "join" => {
                    args.skip(1)?;
                    self.team_members(args)
                }
                "leave" => self.team_members(args),
                _ => self.others(args),
            },
            // Java 1.12: who gets the results of a block's or a mob's commands.
            "stats" => {
                match args.word()? {
                    "block" => args.skip(3)?,
                    _ => self.target(&mut args)?,
                }
                if args.word()? == "set" {
                    args.skip(1)?;
                    self.score(&mut args, Does::Gives)?;
                }
                Ok(())
            }
            "scoreboard" => {
                self.order().name = "scoreboard";
                self.scoreboard(args)
            }
            "dialog" => {
                if args.word()? != "show" {
                    return self.others(args);
                }
                self.addressed(&mut args, "dialog")?;
                let dialog = args.rest();
                if !dialog.text.starts_with('{') {
                    if let Some(id) = named(dialog.text) {
                        self.start(Started::Dialog(id), Some(0));
                    }
                    return Ok(());
                }
                self.opened(dialog.value(value::parse_command(dialog.text, dialog.at)?))
            }
            "give" => {
                self.addressed(&mut args, "give")?;
                self.stack(&mut args)
            }
            "clear" => {
                self.target(&mut args)?;
                self.comparing(|visitor| visitor.stack(&mut args))
            }
            "replaceitem" => {
                self.order().name = "item";
                let whom = self.carrier(&mut args)?;
                args.skip(1)?;
                self.stack_for(whom, &mut args)
            }
            "item" => {
                self.order().name = "item";
                self.item(args)
            }
            "summon" => {
                let id = args.word()?;
                self.order().name = "summon";
                let at = self.position(&mut args)?;
                self.making(at.block(), |visitor| {
                    visitor.entity_nbt(args.rest(), Some(id))
                })
            }
            "entitydata" => {
                let whom = args.peek()?.to_owned();
                self.target(&mut args)?;
                self.order().name = "data";
                self.of_entity(whom, |visitor| visitor.entity_nbt(args.rest(), None))
            }
            "blockdata" => {
                self.order().name = "data";
                let at = self.position(&mut args)?;
                self.switched_on(at, args.rest().text);
                self.making(at.block(), |visitor| visitor.block_nbt(args.rest(), None))
            }
            "setblock" => {
                self.order().name = "setblock";
                let at = self.position(&mut args)?;
                if let Some(at) = at.block().filter(|_| args.peek().is_ok_and(powers)) {
                    self.start(Started::Power(Cuboid { from: at, to: at }), Some(0));
                }
                self.making(at.block(), |visitor| visitor.block(&mut args))
            }
            "fill" => {
                self.order().name = "setblock";
                let corners = [self.position(&mut args)?, self.position(&mut args)?];
                if let [Spot::At(from), Spot::At(to)] = corners
                    && args.peek().is_ok_and(powers)
                {
                    let size = [0, 1, 2].map(|axis| to[axis] - from[axis]);
                    self.start(Started::Power(Cuboid::along(from, size)), Some(0));
                }
                self.block(&mut args)
            }
            "testfor" => {
                self.target(&mut args)?;
                self.asks(&args);
                self.comparing(|visitor| visitor.entity_nbt(args.rest(), None))
            }
            "testforblock" | "testforblocks" => {
                self.asks(&Arguments {
                    at: args.document.text.len(),
                    ..args
                });
                if name == "testforblocks" {
                    return Ok(());
                }
                args.skip(3)?;
                self.comparing(|visitor| visitor.block(&mut args))
            }
            "data" => {
                self.order().name = "data";
                self.data(args)
            }
            "loot" => {
                self.order().name = "loot";
                self.loot_command(args)
            }
            "function" => self.function(args),
            "schedule" => {
                if args.word()? == "function"
                    && let Some(id) = named(args.word()?)
                {
                    let after = ticks(args.word()?);
                    self.start(Started::Function(id), after);
                }
                Ok(())
            }
            "trigger" => {
                let objective = args.word()?.to_owned();
                self.start(Started::Trigger(objective), Some(0));
                Ok(())
            }
            "advancement" => {
                let granted = args.word()? == "grant";
                self.target(&mut args)?;
                if granted
                    && args.word()? == "only"
                    && let Some(id) = named(args.word()?)
                {
                    self.start(Started::Advancement(id), Some(0));
                }
                Ok(())
            }
            _ => self.others(args),
        }
    }

    /// The command being read.
    pub(super) fn order(&mut self) -> &mut Order {
        self.changed();
        self.trail
            .iter_mut()
            .rev()
            .find_map(|step| match step {
                Step::Order(order) => Some(&mut **order),
                _ => None,
            })
            .expect("a command is read as a step of the way")
    }

    /// Whom the command `name` is for.
    fn addressed(&mut self, args: &mut Arguments<'_>, name: &'static str) -> Parse<()> {
        let whom = args.peek()?.to_owned();
        self.target(args)?;
        let area = self.area.take();
        let order = self.order();
        order.name = name;
        order.to = Some(order.runs_as(whom));
        order.area = order.area.or(area);
        Ok(())
    }

    /// The command so far only tests something, which a comparator beside its
    /// block or the next block of its chain can tell.
    fn asks(&mut self, args: &Arguments<'_>) {
        let test = args.since(0);
        let area = self.area.take();
        let order = self.order();
        order.area = order.area.or(area);
        order.when.push(test);
    }

    /// `<x> <y> <z>`, from where the command runs.
    fn position(&mut self, args: &mut Arguments<'_>) -> Parse<Spot> {
        let base = match self.order().spot {
            Spot::At(at) => at.map(Some),
            Spot::Unknown => [None; 3],
        };
        let mut at = [0.0; 3];
        let mut known = true;
        for (axis, base) in base.into_iter().enumerate() {
            let word = args.word()?;
            let place = match word.strip_prefix('~') {
                Some("") => base,
                Some(more) => base.zip(more.parse::<f64>().ok()).map(|(at, by)| at + by),
                None => word.parse().ok(),
            };
            match place {
                Some(place) => at[axis] = place,
                None => known = false,
            }
        }
        Ok(if known { Spot::At(at) } else { Spot::Unknown })
    }

    /// Read what a command puts at `at`.
    fn making(
        &mut self,
        at: Option<[i32; 3]>,
        read: impl FnOnce(&mut Self) -> Parse<()>,
    ) -> Parse<()> {
        self.standing = Some((at, String::new()));
        let result = read(self);
        self.standing = None;
        result
    }

    /// Read what a command does to whomever `selector` finds.
    fn of_entity(
        &mut self,
        selector: String,
        read: impl FnOnce(&mut Self) -> Parse<()>,
    ) -> Parse<()> {
        self.standing = Some((None, selector));
        let result = read(self);
        self.standing = None;
        result
    }

    /// `{auto:1b}` runs a command block without redstone.
    fn switched_on(&mut self, at: Spot, nbt: &str) {
        let on = nbt.replace([' ', '"'], "").to_ascii_lowercase();
        if let Some(at) = at.block()
            && ["auto:1", "auto:true"].iter().any(|auto| on.contains(auto))
        {
            self.start(Started::Power(Cuboid { from: at, to: at }), Some(0));
        }
    }

    fn function(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let id = named(args.word()?);
        let given = args.rest();
        // Java 1.12 had a condition after the name.
        if self.version() < NEW_COMMANDS && !given.text.is_empty() {
            args.skip(1)?;
            self.target(&mut args)?;
            let when = brief(given.text, CONDITION_CHARS);
            self.order().when.push(when);
        }
        if let Some(id) = &id {
            self.start(Started::Function(id.clone()), Some(0));
        }
        if given.text.starts_with('{') {
            let value = given.value(value::parse_command(given.text, given.at)?);
            return self.given(id.as_deref(), value);
        }
        if args.peek()? == "with" {
            args.skip(1)?;
            let source = self.data_target(&mut args)?;
            let becomes = match id {
                Some(id) => Use::Arguments(id),
                None => Use::Other,
            };
            let slot = source.slot(args.peek()?);
            self.found.uses.extend(slot.map(|slot| (slot, becomes)));
            return self.path(&mut args, &source);
        }
        self.others(args)
    }

    /// Whom a command is for.
    fn target(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.next()? {
            Some(target) => self.selector(target),
            None => Ok(()),
        }
    }

    /// Who joins or leaves a team.
    fn team_members(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        while let Some(who) = args.next()? {
            self.holder(who, "", Does::Joins)?;
        }
        Ok(())
    }

    /// Whose score, and in which objective.
    fn score(&mut self, args: &mut Arguments<'_>, does: Does) -> Parse<()> {
        match args.next()? {
            Some(who) => {
                let objective = args.word()?;
                self.holder(who, objective, does)
            }
            None => Ok(()),
        }
    }

    /// `block <x> <y> <z>` or `entity <selector>`: the selector, if any.
    fn carrier<'t>(&mut self, args: &mut Arguments<'t>) -> Parse<&'t str> {
        match args.word()? {
            "block" => args.skip(3).map(|()| ""),
            "entity" => {
                let whom = args.peek()?;
                self.target(args)?;
                Ok(whom)
            }
            _ => Err("neither a block nor an entity"),
        }
    }

    /// Arguments of a command this reader has no use for.
    fn others(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        while let Some(argument) = args.next()? {
            self.other(argument)?;
        }
        Ok(())
    }

    fn other(&mut self, argument: Text<'_>) -> Parse<()> {
        if argument.text.starts_with('@') {
            return self.selector(argument);
        }
        let bytes = argument.text.as_bytes();
        let mut at = 0;
        // `block{block_state:{…}}`: what is in brackets or quotes is read.
        while at < bytes.len() {
            let end = after_fragment(bytes, at, 0).ok_or("unbalanced quotes or brackets")?;
            if matches!(bytes[at], b'"' | b'\'' | b'{')
                || (bytes[at] == b'[' && argument.text[at..end].contains(['"', '\'', '{']))
            {
                let part = argument.slice(at..end);
                match value::parse_command(part.text, part.at) {
                    Ok(value) => self.strays(part.value(value))?,
                    Err(_) => self.unread(part.text),
                }
            }
            at = end;
        }
        Ok(())
    }

    // --- execute --------------------------------------------------------------

    /// What it does to the command it runs, and that command.
    fn execute<'t>(&mut self, mut args: Arguments<'t>) -> Parse<Option<Text<'t>>> {
        let first = args.peek()?;
        if self.version() < NEW_COMMANDS || !EXECUTE.contains(&first) {
            return self.old_execute(args);
        }
        loop {
            let from = args.at;
            match args.word()? {
                "run" => return Ok(Some(args.rest())),
                "" => return Ok(None),
                "align" | "anchored" => args.skip(1)?,
                "in" => {
                    let dimension = bare(args.word()?).to_owned();
                    self.order().dimension = Some(dimension);
                }
                "on" => {
                    let relation = args.word()?;
                    let order = self.order();
                    let whose = order.runner.as_deref().unwrap_or("@s");
                    order.runner = Some(format!("the {relation} of {whose}"));
                }
                "summon" => {
                    let id = bare(args.word()?).to_owned();
                    self.order().runner = Some(id);
                }
                word @ ("as" | "at") => {
                    let whom = args.peek()?.to_owned();
                    self.target(&mut args)?;
                    let area = self.area.take();
                    let order = self.order();
                    order.area = order.area.or(area);
                    let whom = order.runs_as(whom);
                    if word == "as" {
                        order.runner = Some(whom);
                    } else {
                        order.moved = Some(format!("at {}", brief(&whom, CONDITION_CHARS)));
                        order.spot = Spot::Unknown;
                    }
                }
                "facing" => match args.peek()? {
                    "entity" => {
                        args.skip(1)?;
                        self.target(&mut args)?;
                        args.skip(1)?;
                    }
                    _ => args.skip(3)?,
                },
                "positioned" => {
                    let spot = match args.peek()? {
                        "as" => {
                            args.skip(1)?;
                            self.target(&mut args)?;
                            Spot::Unknown
                        }
                        "over" => {
                            args.skip(2)?;
                            Spot::Unknown
                        }
                        _ => self.position(&mut args)?,
                    };
                    let moved = args.since(from);
                    let order = self.order();
                    order.spot = spot;
                    order.moved = Some(moved);
                }
                "rotated" => match args.peek()? {
                    "as" => {
                        args.skip(1)?;
                        self.target(&mut args)?;
                    }
                    _ => args.skip(2)?,
                },
                word @ ("if" | "unless") => {
                    self.area = None;
                    self.comparing(|visitor| visitor.condition(&mut args))?;
                    let test = args.since(from);
                    let area = self.area.take().filter(|_| word == "if");
                    let order = self.order();
                    order.area = order.area.or(area);
                    // Words that only mean something beside whom it runs.
                    let near = test.contains(['~', '^']) || test.contains("distance=");
                    order.when.push(match &order.moved {
                        Some(moved) if near => format!("{moved} {test}"),
                        _ => test,
                    });
                }
                "store" => {
                    self.stores_success |= args.word()? == "success";
                    match args.word()? {
                        kind @ ("block" | "entity") => {
                            match kind {
                                "block" => args.skip(3)?,
                                _ => self.target(&mut args)?,
                            }
                            if picks_map(args.word()?) {
                                self.numbered_map(None);
                            }
                            args.skip(2)?;
                        }
                        "storage" => args.skip(4)?,
                        "score" => self.score(&mut args, Does::Gives)?,
                        "bossbar" => args.skip(2)?,
                        _ => return Err("an unknown place to store"),
                    }
                }
                _ => return Err("an unknown execute argument"),
            }
        }
    }

    /// `execute <entity> <x> <y> <z> [detect <x> <y> <z> <block> <data>] <command>`.
    fn old_execute<'t>(&mut self, mut args: Arguments<'t>) -> Parse<Option<Text<'t>>> {
        let whom = args.peek()?.to_owned();
        self.target(&mut args)?;
        let area = self.area.take();
        let order = self.order();
        order.area = order.area.or(area);
        let whom = order.runs_as(whom);
        order.moved = Some(format!("at {}", brief(&whom, CONDITION_CHARS)));
        order.runner = Some(whom);
        order.spot = Spot::Unknown;
        let spot = self.position(&mut args)?;
        self.order().spot = spot;
        let from = args.at;
        if args.peek()? == "detect" {
            args.skip(6)?;
            let test = args.since(from);
            let order = self.order();
            order.when.push(match &order.moved {
                Some(moved) => format!("{moved} {test}"),
                None => test,
            });
        }
        Ok(Some(args.rest()))
    }

    fn condition(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.word()? {
            "block" => {
                args.skip(3)?;
                match args.next()? {
                    Some(block) => self.block_state(block),
                    None => Ok(()),
                }
            }
            "blocks" => args.skip(10),
            "biome" => args.skip(4),
            "loaded" => args.skip(3),
            "dimension" => args.skip(1),
            "function" => {
                if let Some(id) = named(args.word()?) {
                    self.start(Started::Function(id), Some(0));
                }
                Ok(())
            }
            "stopwatch" => args.skip(2),
            "entity" => self.target(args),
            "predicate" => match args.next()? {
                Some(inline) if inline.text.starts_with(['{', '[']) => {
                    let value = value::parse_command(inline.text, inline.at)?;
                    self.predicate(inline.value(value))
                }
                _ => Ok(()),
            },
            "score" => {
                self.score(args, Does::Asks)?;
                match args.word()? {
                    "matches" => args.skip(1),
                    _ => self.score(args, Does::Asks),
                }
            }
            "data" => {
                let target = self.data_target(args)?;
                self.path(args, &target)
            }
            "slots" => {
                self.carrier(args)?;
                self.slots(args)
            }
            "items" => {
                self.carrier(args)?;
                self.slots(args)?;
                match args.next()? {
                    Some(item) => self.item_argument(item).map(|_| ()),
                    None => Ok(()),
                }
            }
            _ => Err("an unknown condition"),
        }
    }

    // --- items ------------------------------------------------------------------

    /// An item, its count, and before Java 1.13 its data value and tag.
    fn stack(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        let Some(item) = args.next()? else {
            return Ok(());
        };
        let id = self.item_argument(item)?;
        let (mut numbers, mut data) = (0, "0");
        while let Some(argument) = args.next()? {
            if argument.text.starts_with('{') {
                let value = value::parse_command(argument.text, argument.at)?;
                self.tag(argument.value(value), Some(&id))?;
                continue;
            }
            numbers += 1;
            if numbers == 2 {
                data = argument.text;
            }
        }
        if self.version() < NEW_COMMANDS && matches!(bare(&id), "filled_map" | "358") {
            self.numbered_map(data.parse().ok());
        }
        Ok(())
    }

    /// [`Self::stack`], for a slot of what `selector` finds.
    fn stack_for(&mut self, selector: &str, args: &mut Arguments<'_>) -> Parse<()> {
        let before = self.found.maps.len();
        self.stack(args)?;
        if let [Some(map)] = self.found.maps[before..] {
            self.put_into(selector.to_owned(), map);
        }
        Ok(())
    }

    /// `paper[custom_name='…']` or `paper{display:{…}}`: an item as commands
    /// write it, or the test for one. The answer is its ID.
    fn item_argument(&mut self, item: Text<'_>) -> Parse<String> {
        let bytes = item.text.as_bytes();
        let end = item.text.find(['[', '{']).unwrap_or(item.text.len());
        let id = item.text[..end].to_owned();
        let mut at = end;
        if bytes.get(at) == Some(&b'[') {
            let close = after_fragment(bytes, at, 0).ok_or("unbalanced brackets")?;
            let components = self.component_list(item.slice(at + 1..close - 1))?;
            self.item_component_list(&components, Some(&id))?;
            at = close;
        }
        if bytes.get(at) == Some(&b'{') {
            let tag = item.slice(at..item.text.len());
            self.tag(
                tag.value(value::parse_command(tag.text, tag.at)?),
                Some(&id),
            )?;
        }
        Ok(id)
    }

    /// `custom_name='…',lore=[…],!damage`; a test also has `~` and `|`.
    fn component_list<'t>(&mut self, list: Text<'t>) -> Parse<Vec<(String, At<'t>)>> {
        let bytes = list.text.as_bytes();
        let mut found = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let end = until(bytes, at, b",|")?;
            let one = list.slice(at..end).trim();
            at = end + 1;
            let Some(sign) = one.text.find(['=', '~']) else {
                continue;
            };
            let key = one.text[..sign].trim().trim_start_matches('!');
            let given = one.slice(sign + 1..one.text.len()).trim();
            if given.text.is_empty() {
                return Err("a component without a value");
            }
            let value = value::parse_command(given.text, given.at)?;
            found.push((key.to_owned(), given.value(value)));
        }
        Ok(found)
    }

    /// Slots of something. Since Java 26.3 these can go by what is in them.
    fn slots(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.next()? {
            Some(source) if source.text.starts_with('{') => {
                let value = value::parse_command(source.text, source.at)?;
                self.comparing(|visitor| visitor.predicate(source.value(value)))
            }
            _ => Ok(()),
        }
    }

    fn item(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let modify = match args.word()? {
            "modify" => true,
            "replace" | "override" | "fill" => false,
            _ => return Err("an unknown item argument"),
        };
        let whom = self.carrier(&mut args)?;
        self.slots(&mut args)?;
        if !modify {
            match args.word()? {
                "with" => return self.stack_for(whom, &mut args),
                "from" => {
                    self.carrier(&mut args)?;
                    self.slots(&mut args)?;
                }
                _ => return Err("an unknown item source"),
            }
        }
        let modifier = args.rest();
        if modifier.text.starts_with(['{', '[']) {
            let value = value::parse_command(modifier.text, modifier.at)?;
            self.loot(modifier.value(value))?;
        }
        Ok(())
    }

    fn loot_command(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let mut before = "";
        while let Some(argument) = args.next()? {
            if std::mem::replace(&mut before, argument.text) == "loot"
                && let Some(id) = named(argument.text).filter(|id| !id.contains(['{', '@']))
            {
                self.start(Started::LootTable(id), Some(0));
            }
            if argument.text.starts_with('{') {
                let value = value::parse_command(argument.text, argument.at)?;
                self.loot(argument.value(value))?;
            } else {
                self.other(argument)?;
            }
        }
        Ok(())
    }

    // --- blocks and entities --------------------------------------------------------

    /// A block to place, with old syntax's data value and tag after it, and
    /// `fill`'s test for what to replace.
    fn block(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        let Some(block) = args.next()? else {
            return Ok(());
        };
        self.block_state(block)?;
        let mut replaces = false;
        while let Some(argument) = args.next()? {
            if argument.text.starts_with('{') {
                self.block_nbt(argument, Some(block.text))?;
            } else if replaces && argument.text.contains('{') {
                self.comparing(|visitor| visitor.block_state(argument))?;
            }
            replaces = argument.text == "replace";
        }
        Ok(())
    }

    /// `oak_sign[rotation=8]{front_text:{…}}`.
    fn block_state(&mut self, block: Text<'_>) -> Parse<()> {
        let bytes = block.text.as_bytes();
        let end = until(bytes, 0, b"{")?;
        if end == bytes.len() {
            return Ok(());
        }
        let id = block.text[..end].split('[').next().unwrap_or_default();
        self.block_nbt(block.slice(end..block.text.len()), Some(id))
    }

    fn block_nbt(&mut self, nbt: Text<'_>, id: Option<&str>) -> Parse<()> {
        self.nbt(nbt, Around::Block, id)
    }

    fn entity_nbt(&mut self, nbt: Text<'_>, id: Option<&str>) -> Parse<()> {
        self.nbt(nbt, Around::Entity, id)
    }

    fn nbt(&mut self, nbt: Text<'_>, around: Around, id: Option<&str>) -> Parse<()> {
        if !nbt.text.starts_with('{') {
            return Ok(());
        }
        let value = value::parse_command(nbt.text, nbt.at)?;
        self.tree(nbt.value(value), around, id)
    }

    // --- data -------------------------------------------------------------------------

    fn data(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        match args.word()? {
            "merge" => {
                let target = self.data_target(&mut args)?;
                let given = args.rest();
                let to = target.at("");
                let lines = given.text.starts_with('{') && !matches!(target, Target::Block(_));
                match target {
                    Target::Block(at) => {
                        if let Some(at) = at {
                            self.switched_on(Spot::in_block(at), given.text);
                        }
                        self.making(at, |visitor| visitor.block_nbt(given, None))
                    }
                    Target::Entity(whom) => {
                        self.of_entity(whom, |visitor| visitor.entity_nbt(given, None))
                    }
                    Target::Storage(storage) if given.text.starts_with('{') => {
                        let value = value::parse_command(given.text, given.at)?;
                        self.stored(given.value(value), &Slot::stored(&storage, ""))
                    }
                    Target::Storage(_) => Ok(()),
                }?;
                if lines {
                    let value = value::parse_command(given.text, given.at)?;
                    self.renews(given.value(value), &to)?;
                }
                Ok(())
            }
            "modify" => {
                let target = self.data_target(&mut args)?;
                let Some(path) = args.next()? else {
                    return Err("data without a path");
                };
                self.path_filters(path, &target)?;
                let own = target.slot(path.text);
                // Setting what is there already does nothing, which tells
                // whether two texts are the same.
                if self.stores_success
                    && let Some(own) = &own
                {
                    self.found.uses.push((own.clone(), Use::Other));
                }
                let to = target.at(path.text);
                let puts = match args.word()? {
                    "insert" => match args.word()? {
                        "0" => Some(Puts::Before),
                        "-1" => Some(Puts::Behind),
                        _ => None,
                    },
                    "append" => Some(Puts::Behind),
                    "prepend" => Some(Puts::Before),
                    "set" => Some(Puts::First),
                    "merge" => None,
                    _ => return Err("an unknown way to change data"),
                };
                match args.word()? {
                    "value" => {
                        let given = args.rest();
                        if let Target::Block(Some(at)) = target
                            && path.text == "auto"
                        {
                            self.switched_on(Spot::in_block(at), &format!("auto:{}", given.text));
                        }
                        let value = given.value(value::parse_command(given.text, given.at)?);
                        let read = |visitor: &mut Self| visitor.set_data(target, path.text, value);
                        let alone = self.numbered(read)?;
                        let Some(puts) = puts else { return Ok(()) };
                        let line = Kept {
                            to,
                            name: path_names(path.text).pop().unwrap_or_default(),
                            slot: own,
                        };
                        self.puts(value, &line, puts, alone)
                    }
                    from @ ("from" | "string") => {
                        if puts == Some(Puts::First) {
                            self.begins(&to);
                        }
                        if picks_map(path.text) {
                            self.numbered_map(None);
                        }
                        let source = self.data_target(&mut args)?;
                        let taken = args.peek()?;
                        match (source.slot(taken), own) {
                            (Some(slot), Some(own)) => {
                                let becomes = match from {
                                    "from" => Use::To(own),
                                    _ => Use::Piece(own),
                                };
                                self.found.uses.push((slot, becomes));
                            }
                            (Some(slot), None) => {
                                let becomes = self.shown_at(&target, path.text);
                                self.found.uses.push((slot, becomes));
                            }
                            // A whole thing, with what the map gave it in it.
                            (None, Some(own)) if holds_own(taken) => {
                                let inside = [
                                    own.member("data"),
                                    own.member("tag"),
                                    own.member("components").member("minecraft:custom_data"),
                                ];
                                let whole = Slot::Own(Vec::new());
                                let copies = inside.map(|to| (whole.clone(), Use::To(to)));
                                self.found.uses.extend(copies);
                            }
                            (None, _) => {}
                        }
                        self.path(&mut args, &source)
                    }
                    _ => Err("an unknown data source"),
                }
            }
            "remove" => {
                let target = self.data_target(&mut args)?;
                self.begins(&target.at(args.peek()?));
                self.path(&mut args, &target)
            }
            // The length of a text, at most.
            "get" => {
                let target = self.data_target(&mut args)?;
                self.path(&mut args, &target)
            }
            _ => Err("an unknown data argument"),
        }
    }

    /// What a plain string becomes at `path` of a block or an entity: words
    /// on a screen where the game reads any string as a component.
    fn shown_at(&self, target: &Target, path: &str) -> Use {
        let names = path_names(path);
        let last = names.last().map_or("", |name| bare(name));
        let shown = match last {
            "text" => matches!(target, Target::Entity(_)),
            "CustomName" | "custom_name" | "messages" => true,
            _ => false,
        };
        if shown && self.version() >= DIRECT_COMPONENTS {
            Use::Words
        } else {
            Use::Other
        }
    }

    fn data_target(&mut self, args: &mut Arguments<'_>) -> Parse<Target> {
        Ok(match args.word()? {
            "block" => Target::Block(self.position(args)?.block()),
            "entity" => {
                let whom = args.peek()?.to_owned();
                self.target(args)?;
                Target::Entity(whom)
            }
            "storage" => Target::Storage(args.word()?.to_owned()),
            _ => return Err("an unknown data target"),
        })
    }

    /// A path into `target` that a command goes by.
    fn path(&mut self, args: &mut Arguments<'_>, target: &Target) -> Parse<()> {
        match args.next()? {
            Some(path) => self.path_filters(path, target),
            None => Ok(()),
        }
    }

    /// `Items[{tag:{display:{Name:'…'}}}].Count`: the NBT a path selects by.
    fn path_filters(&mut self, path: Text<'_>, target: &Target) -> Parse<()> {
        let bytes = path.text.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let filter = match bytes[at] {
                b'{' => Some(at),
                b'[' if bytes.get(at + 1) == Some(&b'{') => Some(at + 1),
                _ => None,
            };
            let end = after_fragment(bytes, at, 0).ok_or("unbalanced brackets")?;
            if let Some(start) = filter {
                let filter = path.slice(start..if start == at { end } else { end - 1 });
                let slot = target.slot(&path.text[..at]);
                // A macro may ask for anything.
                if let Some(slot) = slot.clone().filter(|_| filter.text.contains("$(")) {
                    self.found.uses.push((slot, Use::Other));
                }
                let value = value::parse_command(filter.text, filter.at)?;
                if let Some(slot) = slot {
                    self.tested(filter.value(value), &slot)?;
                }
                self.comparing(|visitor| visitor.pattern(filter.value(value)))?;
            }
            at = end;
        }
        Ok(())
    }

    /// A value put at `path`: what it is follows from the last name in it.
    fn set_data(&mut self, target: Target, path: &str, value: At<'_>) -> Parse<()> {
        let (around, id, at) = match target {
            Target::Storage(storage) => {
                return self.stored(value, &Slot::stored(&storage, path));
            }
            Target::Block(at) => (Around::Block, String::new(), at),
            Target::Entity(whom) => (Around::Entity, whom, None),
        };
        let dimension = self.order().dimension.clone();
        let thing = Thing {
            id,
            block: around == Around::Block,
            at,
            dimension,
            number: self.next_thing(),
        };
        self.of_thing(thing, |visitor| visitor.set_value(around, path, value))
    }

    fn set_value(&mut self, around: Around, path: &str, value: At<'_>) -> Parse<()> {
        let encoded = self.encoded();
        let names = path_names(path);
        let last = names.last().map_or("", |name| bare(name));
        let own = |name: &String| matches!(bare(name), "data" | "custom_data");
        let own = around == Around::Entity && names.iter().any(own);
        // Of a mob in a spawner, or who rides another.
        let holders = names.iter().rev().skip(1);
        let inside = holders
            .map(|name| Around::at(bare(name)))
            .find(|inside| *inside != Around::Other)
            .unwrap_or(around);
        let component = names
            .iter()
            .rev()
            .nth(1)
            .is_some_and(|name| name == "components");
        match last {
            _ if let Some(slot) = Slot::own(path).filter(|_| own) => self.own_data(value, slot),
            "CustomName" if around == Around::Block => self.name(value, "container", false),
            "CustomName" => {
                let hidden = self.names_a_tag(value, None)?;
                self.name(value, "entity", hidden)
            }
            "custom_name" | "item_name" => self.name(value, "item", false),
            "Name" if names.iter().any(|name| name == "display") => self.name(value, "item", false),
            "Lore" | "lore" if value.kind() == Kind::List => self.lore(value, None, encoded),
            "Lore" | "lore" => {
                self.component(value, Class::Lore, encoded, Lane::Items, "item.lore")
            }
            "text" | "description" if inside == Around::Entity => {
                self.component(value, Class::Text, encoded, Lane::Displays, last)
            }
            "Lock" if value.kind() == Kind::String => self.opens_for(value),
            "front_text" | "back_text" => self.sign_side(value, None, "front"),
            "messages" if value.kind() == Kind::List => self.sign_lines(value, None, "front"),
            "messages" | "Text1" | "Text2" | "Text3" | "Text4" => {
                self.sign(&[value], None, "front", encoded)
            }
            "Command" => self.nested_command(value),
            "pages" if value.kind() == Kind::List => self.pages(value, None, true),
            "pages" => self.component(value, Class::Page, encoded, Lane::Books, "book.page.1"),
            "tag" => self.tag(value, None),
            "components" => self.item_components(value, None),
            _ if value.kind() == Kind::Other && picks_map(path) => {
                self.map_item(value);
                Ok(())
            }
            "" => self.tree(value, around, None),
            _ if component => self.item_component_list(&[(last.to_owned(), value)], None),
            _ if value.kind() == Kind::String => self.strays(value),
            _ => self.tree(value, Around::at(last), None),
        }
    }

    // --- scoreboard ----------------------------------------------------------------------

    fn scoreboard(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let old = self.version() < NEW_COMMANDS;
        match (args.word()?, args.word()?) {
            ("objectives", "add") => {
                let id = args.word()?;
                let criterion = args.next()?;
                match criterion {
                    Some(last) if args.rest().text.is_empty() => {
                        self.untitled(id, last);
                        Ok(())
                    }
                    _ if old => self.old_objective(args.rest()),
                    _ => self.component_argument(args.rest(), "objective"),
                }
            }
            ("objectives", "modify") => {
                args.skip(1)?;
                match args.word()? {
                    "displayname" => self.component_argument(args.rest(), "objective"),
                    "numberformat" if args.word()? == "fixed" => self.framed(
                        || Frame::Number,
                        |visitor| visitor.component_argument(args.rest(), "score"),
                    ),
                    _ => Ok(()),
                }
            }
            ("objectives", "setdisplay") => {
                let slot = args.word()?;
                self.displayed(slot.as_bytes(), args.word()?);
                Ok(())
            }
            ("teams", "join") => {
                args.skip(1)?;
                self.team_members(args)
            }
            ("teams", "leave") => self.team_members(args),
            ("players", "display") => {
                let kind = args.word()?;
                let names = kind == "name" && {
                    let mut args = args;
                    args.skip(2)?;
                    !args.rest().text.is_empty()
                };
                self.score(&mut args, if names { Does::Covers } else { Does::Asks })?;
                match kind {
                    "name" => self.component_argument(args.rest(), "score"),
                    "numberformat" if args.word()? == "fixed" => self.framed(
                        || Frame::Number,
                        |visitor| visitor.component_argument(args.rest(), "score"),
                    ),
                    _ => Ok(()),
                }
            }
            ("players", kind) => {
                if old && kind == "test" {
                    self.asks(&Arguments {
                        at: args.document.text.len(),
                        ..args
                    });
                }
                let gives = matches!(kind, "set" | "add" | "remove" | "enable" | "operation");
                self.score(&mut args, if gives { Does::Gives } else { Does::Asks })?;
                if kind == "operation" {
                    let swaps = args.word()? == "><";
                    self.score(&mut args, if swaps { Does::Gives } else { Does::Asks })?;
                }
                // Java 1.12 matches NBT after the number.
                while let Some(argument) = args.next()? {
                    if argument.text.starts_with('{') {
                        self.comparing(|visitor| visitor.entity_nbt(argument, None))?;
                    } else {
                        self.other(argument)?;
                    }
                }
                Ok(())
            }
            _ => self.others(args),
        }
    }
}

/// Whether `path` leads to the number of a map item.
fn picks_map(path: &str) -> bool {
    match path_names(path).as_slice() {
        [.., tag, map] if tag == "tag" => map == "map",
        [.., last] => bare(last) == "map_id",
        [] => false,
    }
}

/// Whether `path` leads to an item, or a thing as a whole.
fn holds_own(path: &str) -> bool {
    const ITEMS: [&str; 9] = [
        "SelectedItem",
        "Inventory",
        "EnderItems",
        "Items",
        "HandItems",
        "ArmorItems",
        "equipment",
        "Item",
        "item",
    ];
    let names = path_names(path);
    names
        .last()
        .is_none_or(|last| ITEMS.contains(&last.as_str()))
}

/// The names an NBT path goes through, without its filters and indexes.
pub(super) fn path_names(path: &str) -> Vec<String> {
    let bytes = path.as_bytes();
    let mut names = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'.' => at += 1,
            b'[' | b'{' => at = after_fragment(bytes, at, 0).unwrap_or(bytes.len()),
            b'"' | b'\'' => {
                let end = value::quoted_len(&bytes[at..]).map_or(bytes.len(), |len| at + len);
                names.push(path[at + 1..(end - 1).max(at + 1)].to_owned());
                at = end;
            }
            _ => {
                let end = path[at..]
                    .find(['.', '[', '{'])
                    .map_or(bytes.len(), |len| at + len);
                names.push(path[at..end].to_owned());
                at = end;
            }
        }
    }
    names
}
