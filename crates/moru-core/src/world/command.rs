//! Minecraft's commands, old syntax and new: which arguments a player reads,
//! which items and entities they make, and which names they compare. A
//! command that isn't known is looked through for selectors and strings.
//! https://minecraft.wiki/w/Commands

use super::document::{At, Text};
use super::text::Class;
use super::visit::{Around, Lane, NEW_COMMANDS, Visitor, until};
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
}

/// What `data` reads or writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Block,
    Entity,
    Storage,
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
        let name = args.word()?;
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let name = name.strip_prefix('/').unwrap_or(name);
        match name {
            "execute" => self.execute(args),
            "return" => {
                if args.peek()? == "run" {
                    args.next()?;
                    return self.run(args.rest());
                }
                Ok(())
            }
            "tellraw" => {
                self.target(&mut args)?;
                self.component_argument(args.rest(), name)
            }
            "title" => {
                self.target(&mut args)?;
                match args.word()? {
                    kind @ ("title" | "subtitle" | "actionbar") => {
                        self.component_argument(args.rest(), kind)
                    }
                    _ => Ok(()),
                }
            }
            "say" | "me" | "teammsg" | "tm" => self.chat(args.rest(), name),
            "tell" | "msg" | "w" => {
                self.target(&mut args)?;
                self.chat(args.rest(), "tell")
            }
            "bossbar" => match args.word()? {
                "add" => {
                    args.skip(1)?;
                    self.component_argument(args.rest(), name)
                }
                "set" => {
                    args.skip(1)?;
                    if args.word()? == "name" {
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
                    self.component_argument(args.rest(), name)
                }
                "modify" => {
                    args.skip(1)?;
                    match args.word()? {
                        "displayName" => self.component_argument(args.rest(), name),
                        kind @ ("prefix" | "suffix") => self.component_argument(args.rest(), kind),
                        _ => Ok(()),
                    }
                }
                _ => self.others(args),
            },
            "scoreboard" => self.scoreboard(args),
            "dialog" => {
                if args.word()? != "show" {
                    return self.others(args);
                }
                self.target(&mut args)?;
                let dialog = args.rest();
                if !dialog.text.starts_with('{') {
                    return Ok(());
                }
                let value = dialog.value(value::parse_command(dialog.text, dialog.at)?);
                let lane = self.message_lane();
                self.within(name, |visitor| visitor.dialog(value, lane))
            }
            "give" => {
                self.target(&mut args)?;
                self.stack(&mut args)
            }
            "clear" => {
                self.target(&mut args)?;
                self.comparing(|visitor| visitor.stack(&mut args))
            }
            "replaceitem" => {
                self.holder(&mut args)?;
                args.skip(1)?;
                self.stack(&mut args)
            }
            "item" => self.item(args),
            "summon" => {
                let id = args.word()?;
                args.skip(3)?;
                self.entity_nbt(args.rest(), Some(id))
            }
            "entitydata" => {
                self.target(&mut args)?;
                self.entity_nbt(args.rest(), None)
            }
            "blockdata" => {
                args.skip(3)?;
                self.block_nbt(args.rest(), None)
            }
            "setblock" => {
                args.skip(3)?;
                self.block(&mut args)
            }
            "fill" => {
                args.skip(6)?;
                self.block(&mut args)
            }
            "testfor" => {
                self.target(&mut args)?;
                self.comparing(|visitor| visitor.entity_nbt(args.rest(), None))
            }
            "testforblock" => {
                args.skip(3)?;
                self.comparing(|visitor| visitor.block(&mut args))
            }
            "data" => self.data(args),
            "loot" => self.loot_command(args),
            "function" => {
                args.skip(1)?;
                let given = args.rest();
                if given.text.starts_with('{') {
                    self.strays(given.value(value::parse_command(given.text, given.at)?))
                } else {
                    self.others(args)
                }
            }
            _ => self.others(args),
        }
    }

    /// Whom a command is for.
    fn target(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.next()? {
            Some(target) => self.selector(target),
            None => Ok(()),
        }
    }

    /// `block <x> <y> <z>` or `entity <selector>`.
    fn holder(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.word()? {
            "block" => args.skip(3),
            "entity" => self.target(args),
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
        if argument.text.contains(['"', '\'', '{']) {
            match value::parse_command(argument.text, argument.at) {
                Ok(value) => self.strays(argument.value(value))?,
                Err(_) => self.found.unread.push(argument.text.to_owned()),
            }
        }
        Ok(())
    }

    // --- execute --------------------------------------------------------------

    fn execute(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let first = args.peek()?;
        if self.version() < NEW_COMMANDS || !EXECUTE.contains(&first) {
            return self.old_execute(args);
        }
        loop {
            match args.word()? {
                "run" => return self.run(args.rest()),
                "" => return Ok(()),
                "align" | "anchored" | "in" | "on" | "summon" => args.skip(1)?,
                "as" | "at" => self.target(&mut args)?,
                "facing" => match args.peek()? {
                    "entity" => {
                        args.skip(1)?;
                        self.target(&mut args)?;
                        args.skip(1)?;
                    }
                    _ => args.skip(3)?,
                },
                "positioned" => match args.peek()? {
                    "as" => {
                        args.skip(1)?;
                        self.target(&mut args)?;
                    }
                    "over" => args.skip(2)?,
                    _ => args.skip(3)?,
                },
                "rotated" => match args.peek()? {
                    "as" => {
                        args.skip(1)?;
                        self.target(&mut args)?;
                    }
                    _ => args.skip(2)?,
                },
                "if" | "unless" => self.comparing(|visitor| visitor.condition(&mut args))?,
                "store" => {
                    args.skip(1)?;
                    match args.word()? {
                        "block" => args.skip(6)?,
                        "entity" => {
                            self.target(&mut args)?;
                            args.skip(3)?;
                        }
                        "storage" => args.skip(4)?,
                        "score" => {
                            self.target(&mut args)?;
                            args.skip(1)?;
                        }
                        "bossbar" => args.skip(2)?,
                        _ => return Err("an unknown place to store"),
                    }
                }
                _ => return Err("an unknown execute argument"),
            }
        }
    }

    /// `execute <entity> <x> <y> <z> [detect <x> <y> <z> <block> <data>] <command>`.
    fn old_execute(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        self.target(&mut args)?;
        args.skip(3)?;
        if args.peek()? == "detect" {
            args.skip(6)?;
        }
        self.run(args.rest())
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
            "dimension" | "function" => args.skip(1),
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
                self.target(args)?;
                args.skip(1)?;
                match args.word()? {
                    "matches" => args.skip(1),
                    _ => {
                        self.target(args)?;
                        args.skip(1)
                    }
                }
            }
            "data" => {
                self.data_target(args)?;
                self.path(args)
            }
            "slots" => {
                self.holder(args)?;
                args.skip(1)
            }
            "items" => {
                self.holder(args)?;
                args.skip(1)?;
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
        while let Some(argument) = args.next()? {
            if argument.text.starts_with('{') {
                let value = value::parse_command(argument.text, argument.at)?;
                self.tag(argument.value(value), Some(&id))?;
            }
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
            for (key, value) in &components {
                if key.ends_with("custom_data") {
                    self.strays(*value)?;
                }
            }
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

    fn item(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let modify = match args.word()? {
            "modify" => true,
            "replace" => false,
            _ => return Err("an unknown item argument"),
        };
        self.holder(&mut args)?;
        args.skip(1)?;
        if !modify {
            match args.word()? {
                "with" => return self.stack(&mut args),
                "from" => {
                    self.holder(&mut args)?;
                    args.skip(1)?;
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
        while let Some(argument) = args.next()? {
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
                match target {
                    Target::Block => self.block_nbt(given, None),
                    Target::Entity => self.entity_nbt(given, None),
                    Target::Storage if given.text.starts_with('{') => {
                        let value = value::parse_command(given.text, given.at)?;
                        self.stored(given.value(value))
                    }
                    Target::Storage => Ok(()),
                }
            }
            "modify" => {
                let target = self.data_target(&mut args)?;
                let Some(path) = args.next()? else {
                    return Err("data without a path");
                };
                self.comparing(|visitor| visitor.path_filters(path))?;
                match args.word()? {
                    "insert" => args.skip(1)?,
                    "append" | "prepend" | "set" | "merge" => {}
                    _ => return Err("an unknown way to change data"),
                }
                match args.word()? {
                    "value" => {
                        let given = args.rest();
                        let value = value::parse_command(given.text, given.at)?;
                        self.set_data(target, path.text, given.value(value))
                    }
                    "from" | "string" => {
                        self.data_target(&mut args)?;
                        self.comparing(|visitor| visitor.path(&mut args))
                    }
                    _ => Err("an unknown data source"),
                }
            }
            "get" | "remove" => {
                self.data_target(&mut args)?;
                self.comparing(|visitor| visitor.path(&mut args))
            }
            _ => Err("an unknown data argument"),
        }
    }

    fn data_target(&mut self, args: &mut Arguments<'_>) -> Parse<Target> {
        Ok(match args.word()? {
            "block" => {
                args.skip(3)?;
                Target::Block
            }
            "entity" => {
                self.target(args)?;
                Target::Entity
            }
            "storage" => {
                args.skip(1)?;
                Target::Storage
            }
            _ => return Err("an unknown data target"),
        })
    }

    fn path(&mut self, args: &mut Arguments<'_>) -> Parse<()> {
        match args.next()? {
            Some(path) => self.path_filters(path),
            None => Ok(()),
        }
    }

    /// `Items[{tag:{display:{Name:'…'}}}].Count`: the NBT a path selects by.
    fn path_filters(&mut self, path: Text<'_>) -> Parse<()> {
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
                let value = value::parse_command(filter.text, filter.at)?;
                self.pattern(filter.value(value))?;
            }
            at = end;
        }
        Ok(())
    }

    /// A value put at `path`: what it is follows from the last name in it.
    fn set_data(&mut self, target: Target, path: &str, value: At<'_>) -> Parse<()> {
        if target == Target::Storage {
            return self.stored(value);
        }
        let around = if target == Target::Block {
            Around::Block
        } else {
            Around::Entity
        };
        let encoded = self.encoded();
        let names = path_names(path);
        let last = names.last().map_or("", |name| {
            name.strip_prefix("minecraft:").unwrap_or(name.as_str())
        });
        match last {
            "CustomName" => {
                let of = if target == Target::Block {
                    "container"
                } else {
                    "entity"
                };
                self.name(value, of, false)
            }
            "custom_name" | "item_name" => self.name(value, "item", false),
            "Name" if names.iter().any(|name| name == "display") => self.name(value, "item", false),
            "Lore" | "lore" if value.kind() == Kind::List => self.lore(value, None, encoded),
            "Lore" | "lore" => {
                self.component(value, Class::Lore, encoded, Lane::Items, "item.lore")
            }
            "text" if target == Target::Entity => {
                self.component(value, Class::Text, encoded, Lane::Displays, "text")
            }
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
            "" => self.tree(value, around, None),
            _ if value.kind() == Kind::String => self.strays(value),
            _ => self.tree(value, Around::Other, None),
        }
    }

    // --- scoreboard ----------------------------------------------------------------------

    fn scoreboard(&mut self, mut args: Arguments<'_>) -> Parse<()> {
        let old = self.version() < NEW_COMMANDS;
        match (args.word()?, args.word()?) {
            ("objectives", "add") => {
                args.skip(2)?;
                if old {
                    return self.old_objective(args.rest());
                }
                self.component_argument(args.rest(), "objective")
            }
            ("objectives", "modify") => {
                args.skip(1)?;
                match args.word()? {
                    "displayname" => self.component_argument(args.rest(), "objective"),
                    "numberformat" if args.word()? == "fixed" => {
                        self.component_argument(args.rest(), "score")
                    }
                    _ => Ok(()),
                }
            }
            ("players", "display") => {
                let kind = args.word()?;
                self.target(&mut args)?;
                args.skip(1)?;
                match kind {
                    "name" => self.component_argument(args.rest(), "score"),
                    "numberformat" if args.word()? == "fixed" => {
                        self.component_argument(args.rest(), "score")
                    }
                    _ => Ok(()),
                }
            }
            ("players", _) if old => {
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

/// The names an NBT path goes through, without its filters and indexes.
fn path_names(path: &str) -> Vec<String> {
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
