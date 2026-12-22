//! Every place in a save where a player meets text, and every place a command
//! or a trade compares one. The same walk finds the text and puts the
//! translations in, so nothing is ever written where nothing was read.
//! https://minecraft.wiki/w/Block_entity_format
//! https://minecraft.wiki/w/Entity_format
//! https://minecraft.wiki/w/Data_component_format

use std::fmt::Write as _;

use super::document::{At, Edits, HasEdits, Located, Text};
use super::flow;
use super::nbt::{LIST, Tag};
use super::sentence::Part;
use super::text::{Answer, Answers, Board, Class, Unit, slug, worded};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{self, Kind, Parse};

/// 25w02a, Java 1.21.5: components in NBT are NBT, no longer JSON in strings.
pub(super) const DIRECT_COMPONENTS: i32 = 4298;
/// 17w45a, Java 1.13: the new command syntax.
pub(super) const NEW_COMMANDS: i32 = 1444;
/// Deeper than any real item or entity nests.
const MAX_DEPTH: usize = 96;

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
}

/// One unit where it was met.
#[derive(Debug)]
pub(super) struct Site {
    pub unit: Unit,
    pub lane: Lane,
    pub key: String,
    pub at: Option<[i32; 3]>,
    pub role: Role,
    /// A command, a trade or a predicate matches things by this text.
    pub compared: bool,
    /// Which of the document's books a title or a page is from.
    pub book: usize,
}

/// What reading a document turned up.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub sites: Vec<Site>,
    /// Names selectors and locks look for; `false` where they can't be
    /// written in another language.
    pub wanted: Vec<(String, bool)>,
    /// Strings in commands and storage whose use can't be known.
    pub strays: Vec<String>,
    /// Commands and files this reader can't follow.
    pub unread: Vec<String>,
    /// Units whose translation had no valid spelling where they stand.
    pub refused: Vec<Unit>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
            && self.wanted.is_empty()
            && self.strays.is_empty()
            && self.unread.is_empty()
    }
}

/// What a compound is, when its place says so.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Around {
    Entity,
    Block,
    Other,
}

pub(super) struct Visitor<'a> {
    /// The translations to put in; without them the walk only looks.
    answers: Option<&'a Answers>,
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
    depth: usize,
    books: usize,
}

impl HasEdits for Visitor<'_> {
    fn edits(&mut self) -> &mut Edits {
        &mut self.edits
    }
}

impl<'a> Visitor<'a> {
    pub fn new(answers: Option<&'a Answers>, version: i32, lane: Lane, role: Role) -> Self {
        Visitor {
            answers,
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
            depth: 0,
            books: 0,
        }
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
        let mut beside = Vec::new();
        for node in nodes {
            let mut line = None;
            self.flows(*node, encoded, &mut |parts| {
                match line {
                    None => line = Some(parts),
                    Some(_) => beside.push(Unit {
                        class: Class::Text,
                        lines: vec![parts],
                    }),
                }
                None
            })?;
            lines.push(line.unwrap_or_default());
        }
        for node in nodes {
            self.events(*node, encoded)?;
        }
        let unit = Unit { class, lines };
        let answer = self.unit(&unit, lane, key);
        let hover = format!("{key}.hover");
        let answers: Vec<Option<Answer>> = beside
            .iter()
            .map(|unit| self.unit(unit, lane, &hover))
            .collect();
        if answer.is_none() && answers.iter().all(Option::is_none) {
            return Ok(());
        }
        let mut units = beside.iter().zip(answers);
        for (index, node) in nodes.iter().enumerate() {
            let mut written = Vec::new();
            let refused = self.flows(*node, encoded, &mut |_| {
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
    fn unit(&mut self, unit: &Unit, lane: Lane, key: &str) -> Option<Answer> {
        if !unit.texts().any(worded) {
            return None;
        }
        let answer = self
            .answers
            .and_then(|answers| answers.of(unit, self.role == Role::Loose));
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
        self.found.sites.push(Site {
            unit: unit.clone(),
            lane,
            key: site,
            at: self.at,
            role: self.role,
            compared: self.compared,
            book: self.books,
        });
        answer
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
        choose: &mut dyn FnMut(Vec<Part>) -> Option<Vec<Option<String>>>,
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
        if let Some(chosen) =
            choose(vec![Part::plain(&text)]).and_then(|mut new| new.swap_remove(0))
        {
            if encoded && Read::of(&chosen, true) != Read::Plain {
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
        choose: &mut dyn FnMut(Vec<Part>) -> Option<Vec<Option<String>>>,
    ) -> Parse<Vec<usize>> {
        let mut refused = Vec::new();
        for (index, flow) in flow::read(node)?.into_iter().enumerate() {
            let (parts, nodes): (Vec<Part>, Vec<Option<N>>) = flow
                .into_iter()
                .map(|piece| (piece.part, piece.node))
                .unzip();
            let Some(new) = choose(parts) else { continue };
            for (node, new) in nodes.into_iter().zip(new) {
                if let (Some(node), Some(new)) = (node, new) {
                    node.replace(&mut self.edits, &new, escapes);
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
        self.flows(node, encoded, &mut |parts| {
            plain.get_or_insert_with(|| parts.iter().filter_map(Part::text).collect::<String>());
            None
        })?;
        Ok(plain.unwrap_or_default())
    }

    /// A string the game never reads as a component.
    fn string<N: Located>(&mut self, node: N, class: Class, lane: Lane, key: &str) -> Parse<()> {
        if node.kind() != Kind::String {
            return Ok(());
        }
        let Some(text) = node.string()? else {
            return Ok(());
        };
        let unit = Unit::of(class, &text);
        if let Some(answer) = self.unit(&unit, lane, key)
            && let Some(Some(chosen)) = answer[0].first()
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
                node.members(&mut |key, value| match key {
                    "clickEvent" | "click_event" => visitor.click(value),
                    "hoverEvent" | "hover_event" => visitor.hover(value),
                    "extra" | "with" | "separator" => visitor.event_fields(value),
                    "selector" | "entity" => visitor.selector_string(value),
                    "score" => {
                        let [name] = value.fields(["name"])?;
                        name.map_or(Ok(()), |name| visitor.selector_string(name))
                    }
                    _ => Ok(()),
                })
            }),
            _ => Ok(()),
        }
    }

    fn click<N: Located>(&mut self, event: N) -> Parse<()> {
        let [action, value, command] = event.fields(["action", "value", "command"])?;
        let runs = match &action {
            Some(action) => action.string()?.as_deref() == Some("run_command"),
            None => false,
        };
        match command.or(value) {
            Some(command) if runs => self.nested_command(command),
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
                // Before Java 1.16 the item's SNBT was a string.
                Some(item) if item.kind() == Kind::String => self.snbt(item, Around::Other),
                Some(item) => self.hovered_item(item),
                None => self.hovered_item(event),
            },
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

    /// A string holding SNBT.
    fn snbt<N: Located>(&mut self, node: N, around: Around) -> Parse<()> {
        if node.kind() != Kind::String {
            return self.tree(node, around, None);
        }
        node.open(self, &mut |visitor, document| {
            let value = value::parse_command(document.text, document.at)?;
            visitor.tree(document.value(value), around, None)
        })?;
        Ok(())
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
            return Err("nested too deep");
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
        Ok(())
    }

    /// A block entity or an entity with coordinates of its own.
    fn placed(&mut self, thing: Tag<'_>, around: Around) -> Parse<()> {
        self.at = position(thing);
        self.key.clear();
        if let Some([x, y, z]) = self.at {
            write!(self.key, "{x}_{y}_{z}").expect("writing to a String");
        }
        self.tree(thing, around, None)
    }

    pub fn tree<N: Located>(&mut self, node: N, around: Around, id: Option<&str>) -> Parse<()> {
        match node.kind() {
            Kind::List => {
                self.nested(|visitor| node.items(&mut |item| visitor.tree(item, around, None)))
            }
            Kind::Object => self.nested(|visitor| visitor.compound(node, around, id)),
            _ => Ok(()),
        }
    }

    /// Anything the game or a mod keeps: names, signs, books and commands are
    /// told by their keys, and what nests in it is looked through.
    fn compound<N: Located>(&mut self, node: N, around: Around, id: Option<&str>) -> Parse<()> {
        let [own, shown] = node.fields(["id", "CustomNameVisible"])?;
        let own = id_of(&own)?;
        let id = own
            .as_deref()
            .or(id)
            .map(|id| id.strip_prefix("minecraft:").unwrap_or(id));
        let encoded = self.encoded();
        node.members(&mut |key, value| match key {
            "front_text" => self.sign_side(value, id, "front"),
            "back_text" => self.sign_side(value, id, "back"),
            "Text1" => {
                let lines = node.fields(["Text1", "Text2", "Text3", "Text4"])?;
                let lines: Vec<N> = lines.into_iter().flatten().collect();
                self.sign(&lines, id, "front", true)
            }
            "Text2" | "Text3" | "Text4" => {
                let [first] = node.fields(["Text1"])?;
                if first.is_some() {
                    return Ok(());
                }
                self.sign(&[value], id, "front", true)
            }
            "CustomName" | "custom_name" => {
                let hidden = match id {
                    Some("marker" | "interaction" | "area_effect_cloud" | "AreaEffectCloud") => {
                        true
                    }
                    // An armor stand shows its name only when told to; the rest
                    // of the time commands use it to find the stand.
                    Some("armor_stand" | "ArmorStand") => !shown.is_some_and(N::is_true),
                    _ => false,
                };
                let of = if around == Around::Block {
                    "container"
                } else {
                    "entity"
                };
                self.name(value, of, hidden)
            }
            "text" if around == Around::Entity => {
                self.component(value, Class::Text, encoded, Lane::Displays, "text")
            }
            "Command" => {
                let lane = self.lane;
                if matches!(lane, Lane::Signs | Lane::Displays) {
                    self.lane = Lane::Commands;
                }
                let result = self.nested_command(value);
                self.lane = lane;
                result
            }
            "tag" if value.kind() == Kind::Object => self.tag(value, id),
            "components" if value.kind() == Kind::Object => self.item_components(value, id),
            // A container opens for the item with this name.
            "Lock" if value.kind() == Kind::String => {
                if let Some(name) = value.string()?.filter(|name| !name.is_empty()) {
                    let name = name.into_owned();
                    self.wanted(value, name, true);
                }
                Ok(())
            }
            "lock" | "buy" | "buyB" => {
                // A trade shows what it asks for, and compares it too.
                let before = (self.role, self.compared);
                self.compared = true;
                if key == "lock" {
                    self.role = Role::Follows;
                }
                let result = self.tree(value, Around::Other, None);
                (self.role, self.compared) = before;
                result
            }
            // What a command block printed last, and data no one draws.
            "LastOutput"
            | "last_output"
            | "data"
            | "custom_data"
            | "minecraft:custom_data"
            | "PublicBukkitValues"
            | "BukkitValues" => Ok(()),
            "SpawnData" | "SpawnPotentials" | "Passengers" | "Riding" | "entity" | "Entity"
            | "EntityTag" | "entity_data" | "EntityData" => self.tree(value, Around::Entity, None),
            "BlockEntityTag" | "block_entity_data" | "TileEntityData" => {
                self.tree(value, Around::Block, None)
            }
            _ => self.tree(value, Around::Other, None),
        })
    }

    pub fn sign_side<N: Located>(&mut self, side: N, id: Option<&str>, key: &str) -> Parse<()> {
        let [messages] = side.fields(["messages"])?;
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
        lines.truncate(4);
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
            hanging: id.is_some_and(|id| id.contains("hanging_sign")),
            ..Board::default()
        };
        for line in lines {
            board.bold |= self.is_bold(*line, encoded)?;
            // Java 1.8 made every line a component.
            board.old |= self.game == 0
                && line
                    .string()?
                    .is_some_and(|line| !line.is_empty() && Read::of(&line, true) == Read::Plain);
        }
        self.components(
            lines,
            Class::Sign(board),
            encoded,
            Lane::Signs,
            &board.key(side),
        )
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
        let result = self.component(node, Class::Name, encoded, Lane::Names, &key);
        self.role = role;
        result
    }

    /// An item's `tag` before Java 1.20.5.
    pub fn tag<N: Located>(&mut self, tag: N, id: Option<&str>) -> Parse<()> {
        let id = id.map(|id| id.strip_prefix("minecraft:").unwrap_or(id));
        let [display, title] = tag.fields(["display", "title"])?;
        let mut label = None;
        if let Some(display) = display {
            let [name, lore] = display.fields(["Name", "Lore"])?;
            if let Some(name) = name {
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
        self.books += 1;
        tag.members(&mut |key, value| match key {
            "pages" if book => self.pages(value, label.as_deref(), true),
            "pages" if id == Some("writable_book") => self.pages(value, label.as_deref(), false),
            "title" if book => self.title(value, label.as_deref()),
            "display" | "pages" | "title" | "author" | "filtered_title" | "filtered_pages" => {
                Ok(())
            }
            "BlockEntityTag" => self.tree(value, Around::Block, id),
            "EntityTag" => self.tree(value, Around::Entity, None),
            _ => self.tree(value, Around::Other, None),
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
        let label = label.as_deref().or(id);
        for (key, value) in components {
            match bare(key).as_str() {
                "custom_name" | "item_name" => self.name(*value, "item", false)?,
                "lore" => self.lore(*value, label, encoded)?,
                "written_book_content" => self.book(*value, label, true)?,
                "writable_book_content" => self.book(*value, label, false)?,
                "entity_data" | "bucket_entity_data" => self.tree(*value, Around::Entity, None)?,
                "block_entity_data" => self.tree(*value, Around::Block, id)?,
                "lock" => self.comparing(|visitor| visitor.predicate(*value))?,
                "custom_data" => {}
                _ => self.tree(*value, Around::Other, None)?,
            }
        }
        Ok(())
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
        let [title, pages] = content.fields(["title", "pages"])?;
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
        if let Some(title) = title {
            self.title(title, label)?;
        }
        pages.map_or(Ok(()), |pages| self.pages(pages, label, written))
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
        pages.items(&mut |page| {
            number += 1;
            let Some(page) = raw(page)? else {
                return Ok(());
            };
            if written {
                let key = format!("{book}.page.{number}");
                self.component(page, Class::Page, encoded, Lane::Books, &key)
            } else {
                let key = format!("{book}.quill.{number}");
                self.string(page, Class::Quill, Lane::Books, &key)
            }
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
            self.level_text(old.or(new), "name")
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

    /// Objectives, teams and the scores that show a text of their own.
    /// Their IDs, and the names of who holds a score, are never text, and an
    /// objective nobody named is called by its ID.
    pub fn scoreboard_file(&mut self, data: Tag<'_>) -> Parse<()> {
        let [objectives, teams, scores, slots] =
            data.fields(["Objectives", "Teams", "PlayerScores", "DisplaySlots"])?;
        let displayed: Vec<_> = slots
            .into_iter()
            .flat_map(Tag::compound)
            .filter_map(|(_, objective)| Tag::string(objective))
            .collect();
        for (list, of) in [
            (objectives, "objective"),
            (teams, "team"),
            (scores, "score"),
        ] {
            for thing in list.into_iter().flat_map(Tag::list) {
                let [id, name, prefix, suffix, display, format] = thing.fields([
                    "Name",
                    "DisplayName",
                    "MemberNamePrefix",
                    "MemberNameSuffix",
                    "display",
                    "format",
                ])?;
                let id = id.and_then(Tag::string).unwrap_or_default();
                self.at_key(&format!("{of}.{}", slug(&id)));
                let mut name = name.or(display);
                if let Some(shown) = name
                    && !displayed.contains(&id)
                    && self.plain_text(shown, true)? == id
                {
                    name = None;
                }
                self.scoreboard_text(name, "name")?;
                self.scoreboard_text(prefix, "prefix")?;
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
                self.name(name, "container", false)?;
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
        if writable && let Some(chosen) = self.answers.and_then(|answers| answers.name(&name)) {
            node.replace(&mut self.edits, chosen, self.escapes);
            if std::mem::take(&mut self.edits.refused) {
                self.found.refused.push(Unit::of(Class::Name, &name));
            }
        }
        self.found.wanted.push((name, writable));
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
                "nbt" => {
                    let value = operand.value(value::parse_command(operand.text, operand.at)?);
                    self.comparing(|visitor| visitor.tree(value, Around::Entity, None))?;
                }
                _ => {}
            }
        }
        Ok(())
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
        if writable && let Some(chosen) = self.answers.and_then(|answers| answers.name(&name)) {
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
                    let plain = self.plain_text(node, true)?;
                    if plain != text {
                        self.found.strays.push(plain);
                    }
                    self.found.strays.push(text);
                }
                Ok(())
            }
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.strays(item))),
            Kind::Object => {
                self.nested(|visitor| node.members(&mut |_, value| visitor.strays(value)))
            }
            Kind::Other => Ok(()),
        }
    }

    // --- command storage ------------------------------------------------------

    /// What a map keeps in command storage: items and components are what
    /// they are anywhere, and a plain string could be an ID.
    pub fn stored<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::String => {
                let text = node
                    .string()?
                    .map(|text| text.into_owned())
                    .unwrap_or_default();
                let component = text.trim_start().starts_with(['{', '['])
                    && Read::of(&text, true) == Read::Json;
                if component {
                    self.loose(node)
                } else {
                    self.strays(node)
                }
            }
            Kind::List => self.nested(|visitor| {
                let mut index = 0;
                node.items(&mut |item| {
                    index += 1;
                    visitor.within(&format!("{index}"), |visitor| visitor.stored(item))
                })
            }),
            Kind::Object => {
                let [text, id, tag, components, name] =
                    node.fields(["text", "id", "tag", "components", "CustomName"])?;
                if text.is_some_and(|text| text.kind() == Kind::String) {
                    return self.loose(node);
                }
                if name.is_some() || (id.is_some() && (tag.is_some() || components.is_some())) {
                    return self.tree(node, Around::Entity, None);
                }
                self.nested(|visitor| {
                    node.members(&mut |key, value| {
                        visitor.within(&slug(key), |visitor| visitor.stored(value))
                    })
                })
            }
            Kind::Other => Ok(()),
        }
    }

    fn loose<N: Located>(&mut self, node: N) -> Parse<()> {
        let role = std::mem::replace(&mut self.role, Role::Loose);
        let result = self.component(node, Class::Text, true, Lane::Storage, "text");
        self.role = role;
        result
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
        let result = self.loot_entry(node);
        self.key = key;
        result
    }

    fn loot_entry<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.loot_entry(item))),
            Kind::Object => self.nested(|visitor| {
                let [function, name] = node.fields(["function", "name"])?;
                if let Some(function) = id_of(&function)? {
                    visitor.loot_function(node, &function)?;
                } else if let Some(name) = id_of(&name)? {
                    visitor.key = slug(name.rsplit(['/', ':']).next().unwrap_or(&name));
                }
                node.members(&mut |key, value| match key {
                    "pools" | "entries" | "children" | "functions" | "modifier" | "on_pass"
                    | "on_fail" => visitor.loot_entry(value),
                    "value" if value.kind() == Kind::Object => visitor.loot_entry(value),
                    "conditions" | "condition" | "predicate" | "item_filter" => {
                        visitor.comparing(|visitor| visitor.predicate(value))
                    }
                    _ => Ok(()),
                })
            }),
            _ => Ok(()),
        }
    }

    fn loot_function<N: Located>(&mut self, node: N, function: &str) -> Parse<()> {
        let [name, lore, pages, title, components, tag] =
            node.fields(["name", "lore", "pages", "title", "components", "tag"])?;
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
                self.component(name, Class::Name, false, Lane::Names, &key)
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
            ("set_book_cover", ..) => match title.map(raw).transpose()?.flatten() {
                Some(title) => {
                    let label = title.string()?.map(|title| title.into_owned());
                    self.title(title, label.as_deref())
                }
                None => Ok(()),
            },
            ("set_components", ..) => match components {
                Some(components) => {
                    let label = self.key.clone();
                    self.item_components(components, Some(&label))
                }
                None => Ok(()),
            },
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
            _ => Ok(()),
        }
    }

    /// Conditions on items and entities: their names have to match what the
    /// map gives out.
    pub fn predicate<N: Located>(&mut self, node: N) -> Parse<()> {
        match node.kind() {
            Kind::List => self.nested(|visitor| node.items(&mut |item| visitor.predicate(item))),
            Kind::Object => self.nested(|visitor| {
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
                    | "custom_data" => visitor.strays(value),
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

    /// A dialog since Java 1.21.6, from a file or a command.
    pub fn dialog<N: Located>(&mut self, node: N, lane: Lane) -> Parse<()> {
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
                    _ => visitor.within(&slug(key), |visitor| visitor.dialog(value, lane)),
                })
            }),
            _ => Ok(()),
        }
    }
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
        let object = start.starts_with('{') || (start.starts_with('[') && start.contains('{'));
        if !(object || (encoded && start.starts_with(['"', '[']))) {
            return Read::Plain;
        }
        if serde_json::from_str::<&serde_json::value::RawValue>(text).is_ok()
            || (object && value::parse_command(text, 0).is_ok())
        {
            Read::Json
        } else if encoded && start.starts_with('{') {
            Read::Broken
        } else {
            Read::Plain
        }
    }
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

fn id_of<N: Located>(id: &Option<N>) -> Parse<Option<String>> {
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
        let mark = self.edits.mark();
        let (sites, wanted, strays) = (
            self.found.sites.len(),
            self.found.wanted.len(),
            self.found.strays.len(),
        );
        let key = self.key.clone();
        let state = (self.role, self.compared, self.escapes, self.depth);
        if self.run(document).is_err() {
            self.edits.back_to(mark);
            self.found.sites.truncate(sites);
            self.found.wanted.truncate(wanted);
            self.found.strays.truncate(strays);
            (self.role, self.compared, self.escapes, self.depth) = state;
            self.key = key;
            self.found.unread.push(document.text.to_owned());
        }
    }

    /// A component as a command takes it.
    pub fn component_argument(&mut self, document: Text<'_>, key: &str) -> Parse<()> {
        if document.text.is_empty() {
            return Ok(());
        }
        let value: At<'_> = document.value(value::parse_command(document.text, document.at)?);
        let escapes = std::mem::replace(&mut self.escapes, true);
        let result = self.component(value, Class::Text, false, self.lane, key);
        self.escapes = escapes;
        result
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
                self.found.unread.push(selector.to_owned());
            }
            from = end.max(start + 1);
        }
        self.raw_text(document, Class::Chat, key);
        Ok(())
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
        if let Some(answer) = self.unit(&unit, self.lane, key)
            && let Some(Some(chosen)) = answer[0].first()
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

    pub(super) fn message_lane(&self) -> Lane {
        self.lane
    }
}
