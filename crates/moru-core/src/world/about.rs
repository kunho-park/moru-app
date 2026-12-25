//! What the texts of a scene don't say themselves, in a few English words for
//! a model: where they show, to whom, what starts them, and at each text what
//! holds only for it.

use super::flow::Beside;
use super::graph::{Node, Way};
use super::place::{Step, brief, order};
use super::plan::{FoundIn, RowId, SiteRef};
use super::scan::Kind;
use super::scenes::{
    Group, Met, Teller, Together, Told, floats, item, outermost, speaker, visible_name,
};
use super::sentence::Part;
use super::text::{Board, Class, Named};
use super::visit::{Lane, Role, Site};
use crate::scene::SAID_BY;

/// Conditions a scene and one of its texts are told with, and how long each
/// may be.
const SCENE_WHEN: usize = 4;
const TEXT_WHEN: usize = 3;
const WHEN_CHARS: usize = 80;
const TYPED: &str = "typed out letter by letter";

/// What is told of one text. What a whole scene shares goes into `about`, the
/// rest stands at each text.
#[derive(Default)]
pub(super) struct Facts {
    /// What kind of text it is: `title`, `button`.
    what: String,
    /// The function it is in.
    source: String,
    to: String,
    starts: String,
    when: Vec<String>,
    own: Vec<String>,
}

/// `3 s`, `0.5 s`, `2 min`.
fn seconds(ticks: u32) -> String {
    let tenths = ticks.div_ceil(2);
    match (tenths / 600, tenths % 10) {
        (0, 0) => format!("{} s", tenths / 10),
        (0, rest) => format!("{}.{rest} s", tenths / 10),
        (minutes, _) => format!("{minutes} min"),
    }
}

/// A dimension as a person calls it.
fn called(dimension: &str) -> String {
    match dimension {
        "overworld" => "the overworld".to_owned(),
        "the_nether" => "the Nether".to_owned(),
        "the_end" => "the End".to_owned(),
        other => format!("the dimension {other}"),
    }
}

fn block([x, y, z]: [i32; 3]) -> String {
    format!("{x} {y} {z}")
}

/// `strength_potion` in words.
fn words(id: &str) -> String {
    id.replace('_', " ")
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A condition in fewer words than its command has: `if score @p quest
/// matches 3` is `quest = 3`.
fn condition(when: &str) -> String {
    let when = when.replace("minecraft:", "");
    let when = when.strip_prefix("execute ").unwrap_or(&when);
    let split = |word: &str| {
        when.strip_prefix(&word[1..])
            .map(|test| ("", test))
            .or_else(|| when.split_once(word))
    };
    let (place, not, test) = match (split(" if "), split(" unless ")) {
        (Some((place, test)), _) => (place, "", test),
        (None, Some((place, test))) => (place, "not ", test),
        (None, None) => return brief(when, WHEN_CHARS),
    };
    let score = test.strip_prefix("score ").and_then(|score| {
        let parts: Vec<&str> = score.split_whitespace().collect();
        match *parts.as_slice() {
            [who, what, "matches", range] => {
                let range = match range.split_once("..") {
                    Some((from, "")) => format!("≥ {from}"),
                    Some(("", to)) => format!("≤ {to}"),
                    Some((from, to)) => format!("= {from} to {to}"),
                    None => format!("= {range}"),
                };
                // Who has a score says something when it isn't a player.
                Some(if who.starts_with('@') || who == what {
                    format!("{what} {range}")
                } else {
                    format!("{who} {what} {range}")
                })
            }
            _ => None,
        }
    });
    let test = score.as_deref().unwrap_or(test);
    let not = if test.starts_with("entity ") && !not.is_empty() {
        "no "
    } else {
        not
    };
    let space = if place.is_empty() { "" } else { " " };
    brief(&format!("{place}{space}{not}{test}"), WHEN_CHARS)
}

/// The value every one of `facts` has, when they agree and it says something.
fn shared<'f>(facts: &'f [Facts], of: impl Fn(&'f Facts) -> &'f str) -> Option<&'f str> {
    let first = of(facts.first()?);
    let agree = facts.iter().all(|other| of(other) == first);
    (agree && !first.is_empty()).then_some(first)
}

/// `Chat messages`, or what else `kind` is.
fn messages(kind: Option<&str>) -> &'static str {
    match kind {
        Some("chat") => "Chat messages",
        Some("title") => "Titles",
        Some("action bar") => "Action bar messages",
        Some("boss bar") => "Boss bar names",
        Some("floating text") => "Floating texts",
        Some(TYPED) => "Lines typed out letter by letter, with marks where they pause,",
        _ => "Messages",
    }
}

/// `<@p> Hello`: the player's own name in the brackets.
fn says_player(site: &Site) -> bool {
    let [line] = site.unit.lines.as_slice() else {
        return false;
    };
    let shown: Vec<&Part> = line
        .iter()
        .filter(|part| part.text().is_none_or(|text| !text.is_empty()))
        .take(3)
        .collect();
    matches!(shown.as_slice(), [open, Part::Value, close]
        if open.text().is_some_and(|text| text.trim_end().ends_with('<'))
            && close.text().is_some_and(|text| text.trim_start().starts_with('>')))
}

impl Teller<'_, '_> {
    pub fn facts(&self, together: Together, at: SiteRef, told: &Told<'_>) -> Facts {
        let site = self.site(at);
        let mut own = Vec::new();
        if let Some(name) = speaker(site) {
            own.push(format!("{SAID_BY}{name}"));
        } else if says_player(site) {
            own.push(format!("{SAID_BY}the player"));
        }
        let clicks = |part: &Part| {
            matches!(
                part,
                Part::Text {
                    event: Some("click"),
                    ..
                }
            )
        };
        if site.unit.lines.iter().flatten().any(clicks) {
            own.push("can be clicked".to_owned());
        }
        if self.typed.contains(&at) {
            own.push(TYPED.to_owned());
        }
        let to = match (&told.shown.to, order(&site.trail)) {
            (Some(to), _) => self.whom(to, told.way.as_ref()),
            (None, Some(order)) if matches!(order.name, "say" | "me") => self.whom("@a", None),
            _ => String::new(),
        };
        Facts {
            what: self.what(together, at),
            source: match told.shown.file {
                Some(_) => self.found[at.0].source.id.clone(),
                None => String::new(),
            },
            to,
            starts: self.starts(at, told),
            when: told.shown.when.iter().map(|when| condition(when)).collect(),
            own,
        }
    }

    /// Whom a selector finds, for the ones everyone writes.
    fn whom(&self, selector: &str, way: Option<&Way<'_>>) -> String {
        let far = way.and_then(|way| way.edges.last()).map(|edge| &edge.from);
        match (selector, far) {
            ("@a", _) => "all players".to_owned(),
            ("@p", _) => "the nearest player".to_owned(),
            ("@s", Some(Node::Advancement(_))) => "the player who earned it".to_owned(),
            ("@s", Some(Node::Click(_))) => "the player who clicked".to_owned(),
            ("@s", _) => "the player it runs for".to_owned(),
            _ => brief(selector, WHEN_CHARS),
        }
    }

    /// What kind of text it is.
    fn what(&self, together: Together, at: SiteRef) -> String {
        let site = self.site(at);
        match site.beside {
            Some(Beside::Hover) => return "tooltip".to_owned(),
            Some(Beside::Argument) => return "put into another text".to_owned(),
            Some(Beside::Separator) => return "put between names".to_owned(),
            Some(Beside::Author) => return "the author of a book".to_owned(),
            None => {}
        }
        let last = site.key.rsplit('.').next().unwrap_or_default();
        let named = item(site).map_or("", |item| item.id.as_str());
        match site.unit.class {
            Class::Sign(board) => {
                let sort = if board.hanging {
                    "hanging sign"
                } else {
                    "sign"
                };
                let back = site.key.contains("back");
                return if back {
                    format!("back of a {sort}")
                } else {
                    sort.to_owned()
                };
            }
            Class::Page | Class::Quill => return format!("page {last}"),
            Class::Title if site.lane == Lane::Books => return "title".to_owned(),
            Class::Lore => {
                let name =
                    item(site).and_then(|item| self.items.get(&(at.0, site.id.chunk, item.number)));
                return match name {
                    Some(name) if !name.is_empty() => format!("description of \"{name}\""),
                    _ if named.is_empty() => "description of an item".to_owned(),
                    _ => format!("description of an item, {}", words(named)),
                };
            }
            Class::Name(_) if floats(site) => return "floating text".to_owned(),
            Class::Name(Named::Item) if named.is_empty() => return "item".to_owned(),
            Class::Name(Named::Item) => return format!("item, {}", words(named)),
            Class::Name(_) => {
                let thing = site.trail.iter().rev().find_map(|step| match step {
                    Step::Thing(thing) if !thing.id.is_empty() => Some(words(&thing.id)),
                    _ => None,
                });
                return thing.unwrap_or_else(|| "a name".to_owned());
            }
            Class::Kept => return "put into a message".to_owned(),
            Class::Typed => return TYPED.to_owned(),
            Class::Holder => {
                return match self.sidebar_line(at) {
                    Some(line) => format!("on the sidebar, in the line \"{line}\""),
                    None => "a line of the sidebar".to_owned(),
                };
            }
            _ => {}
        }
        if together == Together::Near {
            return "floating text".to_owned();
        }
        if site.role == Role::Loose {
            return "shown later".to_owned();
        }
        let by_key = match last {
            "prefix" | "old_prefix" => "before players' names",
            "suffix" | "old_suffix" => "after players' names",
            "title" | "external_title" => "title",
            "description" => "description",
            "label" => "button",
            "tooltip" => "tooltip",
            "text" => "floating text",
            "score" => "shown for a score",
            "author" => "who made it",
            "subtitle" => "subtitle of a sound",
            "chat" | "narration" => "around what somebody says in the chat",
            "error_message" => "why a bed can't be used",
            _ => "",
        };
        if matches!(last, "prefix" | "old_prefix" | "suffix" | "old_suffix")
            && let Some(line) = self.sidebar_line(at)
        {
            return format!("on the sidebar, in the line \"{line}\"");
        }
        let or = |other: &'static str| if by_key.is_empty() { other } else { by_key };
        match order(&site.trail).map_or("", |order| order.name) {
            "tellraw" | "tell" | "say" | "me" | "teammsg" => "chat",
            "title" => "title",
            "subtitle" => "subtitle",
            "actionbar" => "action bar",
            "bossbar" => "boss bar",
            "kick" => "why a player has to leave",
            "scoreboard" => "scoreboard title",
            "team" => or("team name"),
            "summon" | "data" => "floating text",
            _ => match site.key.split('.').next().unwrap_or_default() {
                "level" if site.lane == Lane::Level => "the map's name",
                "bossbar" if site.lane == Lane::Level => "boss bar",
                "objective" if site.lane == Lane::Level => or("scoreboard title"),
                "team" if site.lane == Lane::Level => or("team name"),
                _ => by_key,
            },
        }
        .to_owned()
    }

    /// The line of the sidebar that a text of a team in the scoreboard's file
    /// is a part of: what stands before the name, the name, what follows it.
    fn sidebar_line(&self, at: SiteRef) -> Option<String> {
        let sites = &self.found[at.0].found.sites;
        let parts = |site: &'_ Site| -> Option<(String, String)> {
            let (team, part) = site.key.rsplit_once('.')?;
            Some((team.to_owned(), part.to_owned()))
        };
        let (team, _) = parts(&sites[at.1]).filter(|(team, _)| team.starts_with("team."))?;
        let of_team = |site: &&Site| parts(site).is_some_and(|(own, _)| own == team);
        let before = sites[..at.1].iter().rev().take_while(of_team).count();
        let mut line = String::new();
        let mut named = false;
        for (index, site) in sites.iter().enumerate().skip(at.1 - before) {
            let Some((_, part)) = parts(site).filter(|(own, _)| *own == team) else {
                break;
            };
            match part.as_str() {
                "score" if !named && self.sidebar.stands_at((at.0, index), site) => named = true,
                "prefix" | "old_prefix" | "suffix" | "old_suffix" => {}
                _ => continue,
            }
            line.push_str(&visible_name(site));
        }
        named.then(|| brief(&line, 2 * WHEN_CHARS))
    }

    /// What makes it run, from the far end of the way.
    fn starts(&self, at: SiteRef, told: &Told<'_>) -> String {
        let Some(way) = &told.way else {
            return String::new();
        };
        let nodes = way.edges.iter().map(|edge| &edge.from);
        let repeats = self
            .runners
            .get(&at)
            .into_iter()
            .chain(nodes)
            .any(|node| self.graph.repeats(node));
        let Some(first) = way.edges.first() else {
            return if repeats {
                "Checked all the time.".to_owned()
            } else {
                String::new()
            };
        };
        let mut far = &way.edges[way.edges.len() - 1].from;
        // A click that sets what a condition waits for.
        let own = order(&self.site(at).trail);
        let trigger = own
            .into_iter()
            .chain(way.edges.iter().filter_map(|edge| edge.order))
            .find_map(|order| self.graph.awaited(order));
        if let Some(trigger) = &trigger
            && let [click] = self.graph.starters(trigger).as_slice()
        {
            far = &click.from;
        }
        let through = match &first.from {
            Node::Function(id) if first.from != *far => format!(", through function {id}"),
            _ => String::new(),
        };
        let more = if told.ways > 1 {
            ", and in other ways"
        } else {
            ""
        };
        let how = match far {
            Node::Set(kind, place) => {
                let does = match kind.name() {
                    "button" => "presses a button",
                    "lever" => "pulls a lever",
                    "pressure_plate" => "steps on a pressure plate",
                    "tripwire" => "walks through a tripwire",
                    "trapped_chest" => "opens a trapped chest",
                    "target" => "hits a target block",
                    _ => return format!("Runs by a {}{through}{more}.", words(kind.name())),
                };
                format!("Runs when a player {does} at {}", block(place.at))
            }
            Node::Click(_) => {
                let name = self.graph.name(far);
                match name.strip_prefix("click ").unwrap_or_default().trim() {
                    "" => "Runs after a click in the chat".to_owned(),
                    text => format!("Runs after a click on \"{text}\""),
                }
            }
            Node::Advancement(id) => format!("Runs when a player earns the advancement {id}"),
            Node::Trigger(objective) => format!("Runs after /trigger {objective}"),
            Node::Block(place) if repeats => {
                format!(
                    "Checked all the time by a command block at {}",
                    block(place.at)
                )
            }
            _ if repeats => "Checked all the time".to_owned(),
            Node::Tag(id) if id == "#minecraft:load" => "Runs when the map loads".to_owned(),
            Node::Tag(id) => format!("Started by {id}"),
            Node::Block(place) => {
                format!("Started by a command block at {}", block(place.at))
            }
            Node::Function(id) => format!("Started by function {id}"),
            Node::Dialog(id) => format!("Started from the dialog {id}"),
            Node::LootTable(id) => format!("Started by the loot table {id}"),
        };
        format!("{how}{through}{more}.")
    }

    /// The words around a scene, and those at each of its texts.
    pub fn about(
        &self,
        group: &Group,
        part: &[(RowId, Met)],
        facts: &[Facts],
    ) -> (String, Vec<String>) {
        let together = group.together;
        let commands = matches!(together, Together::Commands | Together::Functions);
        let what = shared(facts, |facts| &facts.what);
        let mut about = self.setting(group, part, facts, what);
        let to = shared(facts, |facts| &facts.to);
        let mut when: Vec<&String> = Vec::new();
        if commands {
            if let Some(first) = facts.iter().find(|facts| !facts.starts.is_empty()) {
                about.push(' ');
                about.push_str(&first.starts);
            }
            if let Some(to) = to {
                about.push_str(&format!(" Shown to {to}."));
            }
            let every = |when: &&String| facts.iter().all(|facts| facts.when.contains(when));
            when.extend(facts[0].when.iter().filter(every));
            if !when.is_empty() {
                let told: Vec<&str> = when
                    .iter()
                    .take(SCENE_WHEN)
                    .map(|one| one.as_str())
                    .collect();
                about.push_str(&format!(" Only if {}.", told.join(", ")));
            }
        }
        if facts.iter().any(|facts| facts.what == "title") && together != Together::Book {
            about.push_str(
                " A title fits about 20 Latin, 15 Korean or 13 full-width characters, \
                 a subtitle twice that.",
            );
        }
        // What a page or a name is called stands at it even when it is alone.
        let named = matches!(
            together,
            Together::Book | Together::Items | Together::Dialog | Together::Level
        );
        let mut before = part[0].1.ticks;
        let notes: Vec<String> = facts
            .iter()
            .zip(part)
            .map(|(facts, (_, met))| {
                let mut note: Vec<String> = Vec::new();
                if (named || what.is_none()) && !facts.what.is_empty() {
                    note.push(facts.what.clone());
                }
                note.extend(facts.own.iter().cloned());
                if commands {
                    if met.ticks > before {
                        note.push(format!("{} later", seconds(met.ticks - before)));
                    }
                    before = met.ticks;
                    if to.is_none() && !facts.to.is_empty() {
                        note.push(format!("to {}", facts.to));
                    }
                    let own = facts.when.iter().filter(|one| !when.contains(one));
                    let own: Vec<&str> = own.take(TEXT_WHEN).map(String::as_str).collect();
                    if !own.is_empty() {
                        note.push(format!("if {}", own.join(", ")));
                    }
                }
                note.join("; ")
            })
            .collect();
        let silent = notes.iter().all(String::is_empty);
        (about, if silent { Vec::new() } else { notes })
    }

    /// Where the texts are and what they are.
    fn setting(
        &self,
        group: &Group,
        part: &[(RowId, Met)],
        facts: &[Facts],
        what: Option<&str>,
    ) -> String {
        let first = self.site(part[0].1.at);
        let found = &self.found[part[0].1.at.0];
        match group.together {
            Together::Near => self.near(part, found),
            Together::Commands => format!(
                "{} from command blocks in {} near {}.",
                messages(what),
                called(&found.area),
                block(first.at.unwrap_or_default())
            ),
            Together::Functions => {
                let mut ids: Vec<&str> = Vec::new();
                for facts in facts {
                    if !ids.contains(&facts.source.as_str()) {
                        ids.push(&facts.source);
                    }
                }
                let what = messages(what);
                match ids.as_slice() {
                    [first, .., last] => format!("{what} of functions {first} to {last}."),
                    ids => format!("{what} of function {}.", ids.join("")),
                }
            }
            Together::Book => {
                let title = group
                    .texts
                    .iter()
                    .map(|met| self.site(met.at))
                    .find(|site| site.unit.class == Class::Title)
                    .map(visible_name);
                let sort = match first.unit.class {
                    Class::Quill => "book and quill",
                    _ => "book",
                };
                let sort = match title {
                    Some(title) => format!("The {sort} \"{title}\""),
                    None => format!("A {sort}"),
                };
                format!(
                    "{sort}: 14 lines a page, of about 19 Latin, 14 Korean or 12 full-width \
                     characters."
                )
            }
            Together::Items => format!(
                "Items {}. The text below a name keeps its number of lines.",
                self.held(first, found)
            ),
            Together::Advancements => format!(
                "Advancements of the data pack {}, each title with its description.",
                found.area.split('/').next().unwrap_or_default()
            ),
            Together::Dialog => {
                format!("The dialog screen {}, from top to bottom.", found.source.id)
            }
            Together::Level => "What the scoreboard, teams and boss bars show.".to_owned(),
            Together::Storage => "Texts the map keeps in its data and shows later.".to_owned(),
            Together::File => {
                let sort = match found.source.kind {
                    Kind::PackMeta => {
                        return "What the map's resource pack says of itself.".to_owned();
                    }
                    Kind::Ending => {
                        return "What scrolls by after the End, line after line. %1$s is the \
                                player's name."
                            .to_owned();
                    }
                    Kind::Splashes => {
                        return "Lines of which one stands across the title screen.".to_owned();
                    }
                    Kind::Credits => return "Headings of the credits.".to_owned(),
                    Kind::Sounds => return "What the subtitles call the map's sounds.".to_owned(),
                    Kind::Structure => "Texts of the building",
                    Kind::Described(_) => "Descriptions in",
                    _ => "Texts in",
                };
                format!("{sort} {}.", found.source.path)
            }
        }
    }

    fn near(&self, part: &[(RowId, Met)], found: &FoundIn) -> String {
        let sites = || part.iter().map(|(_, met)| self.site(met.at));
        let boards: Vec<Board> = sites()
            .filter_map(|site| match site.unit.class {
                Class::Sign(board) => Some(board),
                _ => None,
            })
            .collect();
        let sort = match (boards.len(), part.len()) {
            (0, 1) => "floating text",
            (0, _) => "floating texts",
            (1, 1) => "a sign",
            (signs, all) if signs == all => "signs",
            _ => "signs and floating texts",
        };
        let at = sites().find_map(|site| site.at).unwrap_or_default();
        let mut about = format!(
            "{} in {} {} {}",
            capital(sort),
            called(&found.area),
            if part.len() == 1 { "at" } else { "near" },
            block(at)
        );
        if part.len() > 1 {
            about.push_str(", close together, in reading order");
        }
        if !boards.is_empty() {
            let hanging = boards.iter().filter(|board| board.hanging).count();
            about.push_str(match hanging {
                0 => {
                    ". A sign has 4 lines of about 15 Latin, 11 Korean or 10 full-width characters"
                }
                some if some == boards.len() => {
                    ". A hanging sign has 4 lines of about 10 Latin, 7 Korean or 6 full-width \
                     characters"
                }
                _ => {
                    ". A sign has 4 lines of about 15 Latin, 11 Korean or 10 full-width \
                     characters, a hanging one of 10, 7 or 6"
                }
            });
        }
        about.push('.');
        about
    }

    /// What has the items: a chest, someone who sells them, a command.
    fn held(&self, site: &Site, found: &FoundIn) -> String {
        let command = site
            .trail
            .iter()
            .position(|step| matches!(step, Step::Order(_)));
        if let Some(command) = command {
            let source = match (&found.source.kind, site.at) {
                (Kind::Function, _) => format!("function {}", found.source.id),
                (Kind::Region { .. }, Some(at)) => format!("the command block at {}", block(at)),
                _ => format!("a command in {}", found.source.path),
            };
            let maker = site.trail[command..].iter().find_map(|step| match step {
                Step::Thing(thing) if !thing.id.is_empty() => Some(brief(&words(&thing.id), 60)),
                _ => None,
            });
            return match maker {
                Some(thing) => format!("of the {thing} from {source}"),
                None => format!("from {source}"),
            };
        }
        if found.source.kind == Kind::Loot {
            return format!("of the loot table {}", found.source.id);
        }
        let (Some(thing), Some(at)) = (outermost(site), site.at) else {
            return format!("in {}", found.source.path);
        };
        let document = self.found.iter().position(|part| std::ptr::eq(part, found));
        let name = document
            .and_then(|document| self.called.get(&(document, site.id.chunk, thing.number)))
            .map_or_else(String::new, |name| format!(" \"{name}\""));
        format!(
            "{} the {}{name} at {} in {}",
            if thing.block { "in" } else { "of" },
            words(&thing.id),
            block(at),
            called(&found.area)
        )
    }

    /// What has a name, in a list of them.
    pub fn owner(&self, at: SiteRef) -> String {
        match self.site(at).unit.class {
            Class::Name(_) | Class::Holder => self.what(Together::File, at),
            _ => "speaks in chat".to_owned(),
        }
    }
}
