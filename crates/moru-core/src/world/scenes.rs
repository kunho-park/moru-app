//! What a player meets together, in the order it is met: signs beside each
//! other, a book, the lines a function or a row of command blocks prints one
//! after the other. And what the map says about them that they don't say
//! themselves, once for people and once for a model.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use super::blocks::{Cell, Runs, Side};
use super::flow::Beside;
use super::graph::{Edge, Graph, Node, Place, Way, line};
use super::place::{Cuboid, Step, Thing, brief};
use super::plan::{FoundIn, Plan, RowId, Settings, SiteRef, source_kind, spatial};
use super::scan::Kind;
use super::scores::Sidebar;
use super::slots::Slots;
use super::text::{Class, Named};
use super::typed::Typing;
use super::visit::{Lane, Role, Site};
use crate::scene::{Area, BlockKind, CommandBlock, RowRef, Scene, SceneKind, Shown, Unknown};

/// Signs no farther apart than this, in blocks, are read together.
const NEAR: i32 = 4;
/// A scene that has more is cut in two.
const MAX_ROWS: usize = 40;
const MAX_CHARS: usize = 6_000;
/// A function that runs so many others with text is a list of them, not a
/// scene.
const MAX_KIDS: usize = 6;
/// Functions in functions.
const MAX_DEPTH: usize = 48;
/// Places told of one row, and conditions of one place.
const MAX_SHOWN: usize = 12;
const MAX_WHEN: usize = 6;

/// A text in a group: where it is, and how many ticks after the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Met {
    pub at: SiteRef,
    pub ticks: u32,
}

/// Why texts are read together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Together {
    /// They hang or float near each other.
    Near,
    Commands,
    Functions,
    /// A book: its title and pages.
    Book,
    /// Items in one place: names and what stands below them.
    Items,
    Advancements,
    Dialog,
    /// Scoreboards, teams, boss bars, the map's own name.
    Level,
    Storage,
    /// A file of anything else.
    File,
}

pub(super) struct Group {
    pub together: Together,
    pub texts: Vec<Met>,
}

/// Which texts are read together, before any of them is a row.
pub(super) fn groups(
    found: &[FoundIn],
    graph: &Graph<'_>,
    slots: &Slots<'_>,
    sidebar: &Sidebar,
) -> Vec<Group> {
    let mut sorted = Sorted::default();
    for (document, part) in found.iter().enumerate() {
        for (index, site) in part.found.sites.iter().enumerate() {
            let read = match site.role {
                Role::Shown | Role::Loose => true,
                Role::Kept => site
                    .slot
                    .as_ref()
                    .is_some_and(|slot| slots.shows(slot, &site.unit.plain())),
                Role::Letter => true,
                Role::Scored => sidebar.stands_at((document, index), site),
                Role::Follows => false,
            };
            if read {
                sorted.add(part, (document, index), site);
            }
        }
    }
    sorted.groups(found, graph)
}

impl Settings {
    pub fn of(groups: &[Group]) -> Self {
        let mut of = HashMap::new();
        for (index, group) in groups.iter().enumerate() {
            of.extend(group.texts.iter().map(|met| (met.at, index)));
        }
        Settings {
            members: groups
                .iter()
                .map(|group| group.texts.iter().map(|met| met.at).collect())
                .collect(),
            of,
        }
    }
}

/// Where one item lies: the document, its chunk, and which of its items.
type ItemAt = (usize, usize, usize);

/// Texts by what brings them together.
#[derive(Default)]
struct Sorted {
    /// Per dimension.
    near: BTreeMap<String, Vec<SiteRef>>,
    blocks: BTreeMap<(String, [i32; 3]), Vec<SiteRef>>,
    functions: BTreeMap<String, Vec<SiteRef>>,
    books: BTreeMap<(usize, usize, usize), Vec<SiteRef>>,
    /// The lore below names, by what has the items.
    lore: BTreeMap<(usize, usize, String), Vec<SiteRef>>,
    names: HashMap<ItemAt, SiteRef>,
    files: BTreeMap<(u8, String), (Option<Together>, Vec<SiteRef>)>,
}

/// The innermost item on the way.
pub(super) fn item(site: &Site) -> Option<&super::place::Item> {
    site.trail.iter().rev().find_map(|step| match step {
        Step::Item(item) => Some(item),
        _ => None,
    })
}

/// The block or entity a trail starts at.
pub(super) fn outermost(site: &Site) -> Option<&Thing> {
    match site.trail.first() {
        Some(Step::Thing(thing)) => Some(thing),
        _ => None,
    }
}

/// Whether a command in the world runs on its own, not by a click on words.
fn by_command(site: &Site) -> bool {
    matches!(site.trail.get(1), Some(Step::Order(_)))
}

/// A name that floats in the air is a line of text.
pub(super) fn floats(site: &Site) -> bool {
    let stand = |id: &str| {
        matches!(
            id,
            "armor_stand" | "ArmorStand" | "area_effect_cloud" | "AreaEffectCloud" | "interaction"
        )
    };
    matches!(site.unit.class, Class::Name(Named::Entity))
        && item(site).is_none()
        && site
            .trail
            .iter()
            .rev()
            .find_map(|step| match step {
                Step::Thing(thing) => Some(stand(&thing.id)),
                _ => None,
            })
            .unwrap_or(false)
}

impl Sorted {
    fn add(&mut self, part: &FoundIn, at: SiteRef, site: &Site) {
        let document = at.0;
        let region = matches!(part.source.kind, Kind::Region { .. });
        let own_item = item(site).map(|item| (document, site.id.chunk, item.number));
        let book = (document, site.id.chunk, site.book);
        match site.unit.class {
            Class::Page | Class::Quill => {
                return self.books.entry(book).or_default().push(at);
            }
            Class::Title if site.lane == Lane::Books => {
                return self.books.entry(book).or_default().insert(0, at);
            }
            _ if site.beside == Some(Beside::Author) => {
                let texts = self.books.entry(book).or_default();
                let title = |at: &SiteRef| part.found.sites[at.1].unit.class == Class::Title;
                let below = usize::from(texts.first().is_some_and(title));
                return texts.insert(below, at);
            }
            Class::Lore => {
                let holder = match (region, outermost(site)) {
                    (true, Some(thing)) => format!("{:08}", thing.number),
                    _ => String::new(),
                };
                let holder = (document, site.id.chunk, holder);
                return self.lore.entry(holder).or_default().push(at);
            }
            Class::Name(_) if !floats(site) => {
                if let Some(item) = own_item {
                    self.names.entry(item).or_insert(at);
                }
                return;
            }
            _ => {}
        }
        // What a thing keeps in its data isn't read where it stands.
        if region && (by_command(site) || site.role != Role::Loose) {
            let Some(place) = site.at else { return };
            if by_command(site) {
                let block = (part.area.clone(), place);
                self.blocks.entry(block).or_default().push(at);
            } else {
                self.near.entry(part.area.clone()).or_default().push(at);
            }
            return;
        }
        let id = part.source.id.as_str();
        let folder = id.rsplit_once('/').map_or(id, |(folder, _)| folder);
        let (order, key, together) = match part.source.kind {
            Kind::Function => {
                return self.functions.entry(id.to_owned()).or_default().push(at);
            }
            Kind::Advancement => (0, format!("{}/{folder}", part.area), Together::Advancements),
            Kind::Dialog => (1, format!("{}/{id}", part.area), Together::Dialog),
            Kind::Described(field) => (2, format!("{}/{field}", part.area), Together::File),
            Kind::Level | Kind::Scoreboard | Kind::BossBars => (4, String::new(), Together::Level),
            Kind::Storage | Kind::Region { .. } => (5, part.source.path.clone(), Together::Storage),
            _ => (3, part.source.path.clone(), Together::File),
        };
        let file = self.files.entry((order, key)).or_default();
        file.0.get_or_insert(together);
        file.1.push(at);
    }

    fn groups(self, found: &[FoundIn], graph: &Graph<'_>) -> Vec<Group> {
        let site = |(document, index): SiteRef| &found[document].found.sites[index];
        let all = |together: Together, texts: Vec<SiteRef>| Group {
            together,
            texts: texts.into_iter().map(|at| Met { at, ticks: 0 }).collect(),
        };
        let mut groups = Vec::new();
        for lore in self.lore.values() {
            // Each item's name, then what it says.
            let mut texts = Vec::with_capacity(2 * lore.len());
            for &at in lore {
                let named = item(site(at))
                    .and_then(|item| self.names.get(&(at.0, site(at).id.chunk, item.number)));
                texts.extend(named);
                texts.push(at);
            }
            groups.push(all(Together::Items, texts));
        }
        groups.extend(
            self.books
                .into_values()
                .map(|book| all(Together::Book, book)),
        );
        for (dimension, texts) in self.near {
            let faces: HashMap<[i32; 3], Side> = found
                .iter()
                .filter(|part| part.area == dimension)
                .flat_map(|part| &part.found.faces)
                .filter_map(|(at, face)| Some((*at, (*face)?)))
                .collect();
            let mut things: BTreeMap<[i32; 3], Vec<SiteRef>> = BTreeMap::new();
            for at in texts {
                if let Some(place) = site(at).at {
                    things.entry(place).or_default().push(at);
                }
            }
            for cluster in clusters(things.keys().copied().collect()) {
                let texts = walls(cluster, &faces)
                    .iter()
                    .flat_map(|at| things[at].iter().copied())
                    .collect();
                groups.push(all(Together::Near, texts));
            }
        }
        groups.extend(command_groups(self.blocks, graph));
        groups.extend(function_groups(self.functions, found, graph));
        groups.extend(
            self.files
                .into_values()
                .map(|(together, texts)| all(together.unwrap_or(Together::File), texts)),
        );
        groups
    }
}

/// Places in lumps in which each is near another, the lumps along the way a
/// player might walk.
fn clusters(places: Vec<[i32; 3]>) -> Vec<Vec<[i32; 3]>> {
    let mut cells: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for (index, at) in places.iter().enumerate() {
        cells
            .entry(at.map(|at| at.div_euclid(NEAR)))
            .or_default()
            .push(index);
    }
    let mut lump: Vec<Option<usize>> = vec![None; places.len()];
    let mut lumps: Vec<Vec<[i32; 3]>> = Vec::new();
    for start in 0..places.len() {
        if lump[start].is_some() {
            continue;
        }
        let number = lumps.len();
        let mut own = Vec::new();
        let mut next = vec![start];
        lump[start] = Some(number);
        while let Some(index) = next.pop() {
            let at = places[index];
            own.push(at);
            let cell = at.map(|at| at.div_euclid(NEAR));
            for near in (Cuboid {
                from: cell.map(|at| at - 1),
                to: cell.map(|at| at + 1),
            })
            .blocks()
            {
                for &other in cells.get(&near).into_iter().flatten() {
                    let apart =
                        (0..3).any(|axis| places[other][axis].abs_diff(at[axis]) > NEAR as u32);
                    if lump[other].is_none() && !apart {
                        lump[other] = Some(number);
                        next.push(other);
                    }
                }
            }
        }
        own.sort_unstable();
        lumps.push(own);
    }
    lumps.sort_by_key(|lump| spatial(lump[0]));
    lumps
}

/// Signs as someone in front of them reads them: wall by wall, from the top
/// down and from left to right. What floats has its lines above each other.
fn walls(places: Vec<[i32; 3]>, faces: &HashMap<[i32; 3], Side>) -> Vec<[i32; 3]> {
    let mut walls: BTreeMap<(u8, i32, i32), Vec<[i32; 3]>> = BTreeMap::new();
    for at @ [x, _, z] in places {
        let wall = match faces.get(&at) {
            Some(Side::North) => (0, z, 0),
            Some(Side::South) => (1, z, 0),
            Some(Side::West) => (2, x, 0),
            Some(Side::East) => (3, x, 0),
            _ => (4, x, z),
        };
        walls.entry(wall).or_default().push(at);
    }
    for ((side, ..), signs) in &mut walls {
        signs.sort_by_key(|[x, y, z]| {
            let across = match side {
                0 => -x,
                1 => *x,
                2 => *z,
                3 => -z,
                _ => 0,
            };
            (Reverse(*y), across)
        });
    }
    let mut walls: Vec<Vec<[i32; 3]>> = walls.into_values().collect();
    walls.sort_by_key(|signs| spatial(signs[0]));
    walls.concat()
}

/// What command blocks print, in the order a signal or a chain gets to them.
fn command_groups(
    mut blocks: BTreeMap<(String, [i32; 3]), Vec<SiteRef>>,
    graph: &Graph<'_>,
) -> Vec<Group> {
    let places: BTreeMap<Place, (String, [i32; 3])> = blocks
        .keys()
        .filter_map(|key| {
            let dimension = graph.dimensions.iter().position(|name| *name == key.0)?;
            Some((
                Place {
                    dimension,
                    at: key.1,
                },
                key.clone(),
            ))
        })
        .collect();
    // First what nothing else in the world starts, then what goes round.
    let mut all: Vec<Place> = graph.commands.keys().copied().collect();
    all.sort_unstable();
    let in_world = |node: &Node| matches!(node, Node::Block(_) | Node::Set(..));
    let (starts, rest): (Vec<Node>, Vec<Node>) = graph
        .wired()
        .into_iter()
        .chain(all.into_iter().map(Node::Block))
        .partition(|node| !graph.starters(node).iter().any(|edge| in_world(&edge.from)));
    let mut taken: HashSet<Node> = HashSet::new();
    let mut groups: Vec<(Place, Group)> = Vec::new();
    for start in starts.into_iter().chain(rest) {
        let mut queue = BinaryHeap::from([Reverse((0, 0))]);
        let mut nodes = vec![start];
        let mut texts = Vec::new();
        let mut first = None;
        while let Some(Reverse((ticks, index))) = queue.pop() {
            let node = nodes[index].clone();
            if !taken.insert(node.clone()) {
                continue;
            }
            if let Node::Block(place) = &node
                && let Some(own) = places.get(place).and_then(|key| blocks.remove(key))
            {
                first.get_or_insert(*place);
                texts.extend(own.into_iter().map(|at| Met { at, ticks }));
            }
            for edge in graph.started(&node) {
                if matches!(edge.to, Node::Block(_)) && !taken.contains(&edge.to) {
                    nodes.push(edge.to.clone());
                    let after = ticks.saturating_add(edge.after.unwrap_or(0));
                    queue.push(Reverse((after, nodes.len() - 1)));
                }
            }
        }
        if let Some(first) = first {
            groups.push((
                first,
                Group {
                    together: Together::Commands,
                    texts,
                },
            ));
        }
    }
    // A command block whose block is gone from the world, or a minecart.
    groups.extend(blocks.into_iter().filter_map(|((name, at), own)| {
        let dimension = graph.dimensions.iter().position(|known| *known == name)?;
        let texts = own.into_iter().map(|at| Met { at, ticks: 0 }).collect();
        Some((
            Place { dimension, at },
            Group {
                together: Together::Commands,
                texts,
            },
        ))
    }));
    groups.sort_by_key(|(place, _)| (place.dimension, spatial(place.at)));
    groups.into_iter().map(|(_, group)| group).collect()
}

/// What functions print: each with the ones only it runs or schedules, in
/// the order that happens.
fn function_groups(
    texts: BTreeMap<String, Vec<SiteRef>>,
    found: &[FoundIn],
    graph: &Graph<'_>,
) -> Vec<Group> {
    // The one function that runs another, when there is just one.
    let mut functions: Vec<&str> = found
        .iter()
        .filter(|part| part.source.kind == Kind::Function)
        .map(|part| part.source.id.as_str())
        .collect();
    functions.sort_unstable();
    functions.dedup();
    let mut parent: HashMap<&str, String> = HashMap::new();
    let mut kids: HashMap<String, Vec<&str>> = HashMap::new();
    for &id in &functions {
        if let [
            Edge {
                from: Node::Function(from),
                ..
            },
        ] = graph.starters(&Node::Function(id.to_owned())).as_slice()
        {
            parent.insert(id, from.clone());
            kids.entry(from.clone()).or_default().push(id);
        }
    }
    // Which functions print something, themselves or by one below them.
    let mut speaks: HashSet<&str> = HashSet::new();
    for id in texts.keys() {
        let mut next = Some(id.as_str());
        while let Some(id) = next {
            next = match functions.binary_search(&id) {
                Ok(at) if speaks.insert(functions[at]) => parent.get(id).map(String::as_str),
                _ => None,
            };
        }
    }
    let mut hubs: HashSet<&str> = HashSet::new();
    for &id in &functions {
        let speaking = kids.get(id).into_iter().flatten();
        let speaking = speaking.filter(|kid| speaks.contains(*kid)).count();
        let ticks = graph
            .starters(&Node::Function(id.to_owned()))
            .iter()
            .any(|edge| edge.from == Node::Tag("#minecraft:tick".to_owned()));
        if speaking >= MAX_KIDS || (ticks && speaking > 1) {
            hubs.insert(id);
        }
    }
    let mut runs = Reading {
        texts: &texts,
        found,
        graph,
        parent: &parent,
        hubs: &hubs,
        taken: HashSet::new(),
    };
    let is_start = |id: &&&str| {
        parent
            .get(**id)
            .is_none_or(|from| hubs.contains(from.as_str()))
    };
    // Functions that only run each other have no start of their own.
    let starts = functions.iter().filter(is_start);
    let mut groups = Vec::new();
    for id in starts.chain(functions.iter()) {
        let mut texts = Vec::new();
        runs.follow(id, 0, 0, &mut texts);
        if !texts.is_empty() {
            texts.sort_by_key(|met| met.ticks);
            groups.push(Group {
                together: Together::Functions,
                texts,
            });
        }
    }
    groups
}

struct Reading<'a, 'f> {
    texts: &'a BTreeMap<String, Vec<SiteRef>>,
    found: &'a [FoundIn],
    graph: &'a Graph<'f>,
    parent: &'a HashMap<&'a str, String>,
    hubs: &'a HashSet<&'a str>,
    taken: HashSet<String>,
}

impl Reading<'_, '_> {
    /// The texts of a function, with those of the functions it runs where it
    /// runs them.
    fn follow(&mut self, id: &str, ticks: u32, depth: usize, met: &mut Vec<Met>) {
        enum Event<'e> {
            Text(SiteRef),
            Runs(&'e str, u32),
        }
        if depth > MAX_DEPTH || !self.taken.insert(id.to_owned()) {
            return;
        }
        let texts = self.texts.get(id).into_iter().flatten().map(|&at| {
            let site = &self.found[at.0].found.sites[at.1];
            (line(&site.trail).unwrap_or(0), Event::Text(at))
        });
        let mut events: Vec<(u32, Event<'_>)> = texts.collect();
        if !self.hubs.contains(id) {
            for edge in self.graph.started(&Node::Function(id.to_owned())) {
                if let Node::Function(to) = &edge.to
                    && self.parent.get(to.as_str()).is_some_and(|from| from == id)
                {
                    let after = ticks.saturating_add(edge.after.unwrap_or(0));
                    events.push((edge.line, Event::Runs(to, after)));
                }
            }
        }
        events.sort_by_key(|(line, _)| *line);
        for (_, event) in events {
            match event {
                Event::Text(at) => met.push(Met { at, ticks }),
                Event::Runs(to, ticks) => self.follow(to, ticks, depth + 1, met),
            }
        }
    }
}

// --- from groups to scenes ----------------------------------------------------

/// How the place of a text comes to be read, for people and for the model.
pub(super) struct Told<'g> {
    pub shown: Shown,
    /// The way it comes to run, and how many ways there are.
    pub way: Option<Way<'g>>,
    pub ways: usize,
}

pub(super) struct Teller<'a, 'f> {
    pub found: &'f [FoundIn],
    pub graph: &'a Graph<'f>,
    pub sidebar: &'a Sidebar,
    /// The node that runs each text's command.
    pub runners: HashMap<SiteRef, Node>,
    /// What each villager, chest or stand is called.
    pub called: HashMap<ItemAt, String>,
    /// What each item is called.
    pub items: HashMap<ItemAt, String>,
    /// Texts that commands type out.
    pub typed: HashSet<SiteRef>,
}

/// The scenes of a map: every row in exactly one, in reading order.
pub(super) fn scenes<'f>(
    found: &'f [FoundIn],
    graph: &mut Graph<'f>,
    sidebar: &Sidebar,
    plan: &Plan,
    groups: &[Group],
    typings: &[Typing],
) -> Vec<Scene> {
    let mut rows: HashMap<SiteRef, Vec<RowId>> = HashMap::new();
    for (row, places) in plan.places.iter().enumerate() {
        for place in places {
            rows.entry(*place).or_default().push(row);
        }
    }
    let mut runners = HashMap::new();
    for &at in rows.keys() {
        let part = &found[at.0];
        let trail = &part.found.sites[at.1].trail;
        if let Some(node) = graph.runner(at.0, part, trail) {
            runners.insert(at, node);
        }
    }
    let teller = Teller {
        found,
        graph,
        sidebar,
        runners,
        called: HashMap::new(),
        items: HashMap::new(),
        typed: typings.iter().map(|typing| typing.whole).collect(),
    }
    .with_names();

    let mut taken = vec![false; plan.places.len()];
    let mut scenes = Vec::new();
    for group in groups {
        let mut own: Vec<(RowId, Met)> = Vec::new();
        for met in &group.texts {
            for &row in rows.get(&met.at).into_iter().flatten() {
                // A speaker's name is a name, wherever it is said.
                let (path, ..) = plan.source(row);
                let class = teller.site(met.at).unit.class;
                let speaks =
                    path == super::plan::NAMES && !matches!(class, Class::Name(_) | Class::Holder);
                if !speaks && !std::mem::replace(&mut taken[row], true) {
                    own.push((row, *met));
                }
            }
        }
        for part in parted(own, plan) {
            scenes.push(teller.scene(group, &part, plan));
        }
    }
    // Names nothing else says anything about, in the order of their list.
    let mut names: Vec<(RowId, Met)> = Vec::new();
    for (row, places) in plan.places.iter().enumerate() {
        if !taken[row]
            && let Some(&at) = places.first()
        {
            names.push((row, Met { at, ticks: 0 }));
        }
    }
    let names: Vec<Scene> = parted(names, plan)
        .iter()
        .map(|part| teller.names(part, plan))
        .collect();
    names.into_iter().chain(scenes).collect()
}

/// Rows in lots a model can take at once, cut where something else begins.
fn parted(rows: Vec<(RowId, Met)>, plan: &Plan) -> Vec<Vec<(RowId, Met)>> {
    let mut parts = Vec::new();
    let mut part: Vec<(RowId, Met)> = Vec::new();
    let mut chars = 0;
    for (row, met) in rows {
        let own = plan.source(row).2.chars().count();
        if part.len() == MAX_ROWS || (!part.is_empty() && chars + own > MAX_CHARS) {
            // A pause, or another function, in the second half is a better
            // place to stop than the last line that fits.
            let half = part.len() / 2;
            let cut = (half + 1..part.len()).rev().find(|&at| {
                let (before, after) = (&part[at - 1].1, &part[at].1);
                before.ticks != after.ticks || before.at.0 != after.at.0
            });
            let rest = part.split_off(cut.unwrap_or(part.len()));
            parts.push(std::mem::replace(&mut part, rest));
            chars = part
                .iter()
                .map(|(row, _)| plan.source(*row).2.chars().count())
                .sum();
        }
        chars += own;
        part.push((row, met));
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

impl<'f> Teller<'_, 'f> {
    pub fn site(&self, at: SiteRef) -> &'f Site {
        &self.found[at.0].found.sites[at.1]
    }

    fn with_names(mut self) -> Self {
        for (document, part) in self.found.iter().enumerate() {
            for site in &part.found.sites {
                if !matches!(site.unit.class, Class::Name(_)) {
                    continue;
                }
                let name = brief(&visible_name(site), 60);
                match site.trail.last() {
                    Some(Step::Item(item)) => {
                        let at = (document, site.id.chunk, item.number);
                        self.items.entry(at).or_insert(name);
                    }
                    Some(Step::Thing(thing)) => {
                        let at = (document, site.id.chunk, thing.number);
                        self.called.entry(at).or_insert(name);
                    }
                    _ => {}
                }
            }
        }
        self
    }

    /// Where a text is read, once for each way it comes to be.
    fn told(&self, at: SiteRef) -> Vec<Told<'_>> {
        let part = &self.found[at.0];
        let site = self.site(at);
        let region = matches!(part.source.kind, Kind::Region { .. });
        let own = super::place::order(&site.trail);
        let first_order = site
            .trail
            .iter()
            .position(|step| matches!(step, Step::Order(_)));
        // The thing that shows it, which for a command is the one it makes.
        let thing = site.trail[first_order.unwrap_or(0)..]
            .iter()
            .rev()
            .find_map(|step| match step {
                Step::Thing(thing) => Some(thing),
                _ => None,
            });
        let mut shown = Shown {
            holder: source_kind(site).to_owned(),
            at: thing.and_then(|thing| thing.at),
            back: site.key.contains("back") && matches!(site.unit.class, Class::Sign(_)),
            to: own.and_then(|order| order.to.clone()),
            when: own.map_or_else(Vec::new, |order| order.when.clone()),
            ..Shown::default()
        };
        let mut area = own.and_then(|order| order.area);
        if region {
            let made = thing.and_then(|thing| thing.dimension.clone());
            shown.dimension = made.or_else(|| {
                (first_order.is_none() || shown.at.is_some()).then(|| part.area.clone())
            });
        } else {
            shown.dimension = thing.and_then(|thing| thing.dimension.clone());
            shown.file = Some(part.source.path.clone());
            shown.line = line(&site.trail);
        }
        if first_order.is_some() && thing.is_some() && shown.at.is_none() {
            shown.unknown.push(Unknown::Place);
        }
        if region && by_command(site) {
            shown.block = self.command_block(site, &part.area);
        }
        let Some(node) = self.runners.get(&at) else {
            shown.unknown.extend(self.arguments(site, &shown.when));
            return vec![Told {
                shown,
                way: None,
                ways: 0,
            }];
        };
        let (ways, count) = self.graph.ways(node);
        let mut told = Vec::new();
        for way in ways {
            let mut one = shown.clone();
            let mut to = shown.to.clone();
            let mut after = Some(0u32);
            let mut awaited = own.and_then(|order| self.graph.awaited(order));
            for edge in &way.edges {
                one.via.push(self.graph.name(&edge.from));
                after = after
                    .zip(edge.after)
                    .map(|(all, more)| all.saturating_add(more));
                one.when.extend(edge.when.iter().cloned());
                area = area.or(edge.area);
                if let Some(order) = edge.order {
                    one.when.extend(order.when.iter().cloned());
                    area = area.or(order.area);
                    awaited = awaited.or_else(|| self.graph.awaited(order));
                    if to.as_deref() == Some("@s")
                        && let Some(runner) = &order.runner
                    {
                        to = Some(runner.clone());
                    }
                }
            }
            if let Some(trigger) = awaited {
                one.via.push(self.graph.name(&trigger));
                let clicks = self.graph.starters(&trigger);
                if let [click] = clicks.as_slice() {
                    one.via.push(self.graph.name(&click.from));
                }
            } else if way.lost {
                one.unknown.push(Unknown::Start);
            }
            one.when.truncate(MAX_WHEN);
            one.after = after.filter(|after| *after > 0);
            one.to = to;
            one.area = area.map(|Cuboid { from, to }| Area {
                dimension: match region {
                    true => Some(part.area.clone()),
                    false => None,
                },
                from,
                to,
            });
            if after.is_none() {
                one.unknown.push(Unknown::Argument);
            }
            one.unknown.extend(self.arguments(site, &one.when));
            one.unknown.sort_unstable();
            one.unknown.dedup();
            told.push(Told {
                shown: one,
                way: Some(way),
                ways: count,
            });
        }
        told
    }

    fn arguments(&self, site: &Site, when: &[String]) -> Option<Unknown> {
        let mut texts = site.unit.texts().chain(when.iter().map(String::as_str));
        texts
            .any(|text| text.contains("$("))
            .then_some(Unknown::Argument)
    }

    fn command_block(&self, site: &Site, area: &str) -> Option<CommandBlock> {
        let thing = outermost(site)?;
        let at = thing.at?;
        if !thing.block {
            return Some(CommandBlock {
                dimension: area.to_owned(),
                at,
                kind: Some(BlockKind::Minecart),
                redstone: false,
                conditional: false,
            });
        }
        let dimension = self
            .graph
            .dimensions
            .iter()
            .position(|name| *name == area)?;
        let command = self.graph.commands.get(&Place { dimension, at })?;
        let (kind, conditional) = match command.cell {
            Cell::Command {
                runs, conditional, ..
            } => (
                Some(match runs {
                    Runs::Once => BlockKind::Impulse,
                    Runs::Always => BlockKind::Repeating,
                    Runs::InChain => BlockKind::Chain,
                }),
                conditional,
            ),
            _ => (None, false),
        };
        Some(CommandBlock {
            dimension: area.to_owned(),
            at,
            kind,
            redstone: !command.always,
            conditional,
        })
    }

    fn scene(&self, group: &Group, part: &[(RowId, Met)], plan: &Plan) -> Scene {
        let mut shown = Vec::new();
        let mut facts = Vec::with_capacity(part.len());
        for (index, (row, met)) in part.iter().enumerate() {
            let places = &plan.places[*row];
            let others = places.iter().filter(|place| **place != met.at);
            let mut told = 0;
            for &at in std::iter::once(&met.at).chain(others) {
                for one in self.told(at) {
                    if at == met.at && facts.len() == index {
                        facts.push(self.facts(group.together, at, &one));
                    }
                    if told < MAX_SHOWN {
                        told += 1;
                        shown.push(Shown {
                            row: index,
                            ..one.shown
                        });
                    }
                }
                if told >= MAX_SHOWN {
                    break;
                }
            }
        }
        let (about, notes) = self.about(group, part, &facts);
        Scene {
            id: id(part, plan),
            kind: self.kind(group.together, part),
            rows: refs(part, plan),
            about,
            notes,
            shown,
        }
    }

    fn kind(&self, together: Together, part: &[(RowId, Met)]) -> SceneKind {
        let said = || part.iter().any(|(_, met)| speaks(self.site(met.at)));
        match together {
            Together::Book => SceneKind::Book,
            Together::Items => SceneKind::Tooltip,
            Together::Advancements => SceneKind::Advancement,
            Together::Dialog | Together::Level => SceneKind::Interface,
            Together::Commands | Together::Functions if said() => SceneKind::Dialogue,
            _ => SceneKind::World,
        }
    }

    fn names(&self, part: &[(RowId, Met)], plan: &Plan) -> Scene {
        let mut shown = Vec::new();
        for (index, (row, _)) in part.iter().enumerate() {
            let told = plan.places[*row].iter().flat_map(|at| self.told(*at));
            shown.extend(told.take(MAX_SHOWN).map(|one| Shown {
                row: index,
                ..one.shown
            }));
        }
        Scene {
            id: id(part, plan),
            kind: SceneKind::Names,
            rows: refs(part, plan),
            about: "Names of items, mobs and places on the map.".to_owned(),
            notes: part.iter().map(|(_, met)| self.owner(met.at)).collect(),
            shown,
        }
    }
}

fn id(part: &[(RowId, Met)], plan: &Plan) -> String {
    let (path, key, _) = plan.source(part[0].0);
    format!("{path}#{key}")
}

fn refs(part: &[(RowId, Met)], plan: &Plan) -> Vec<RowRef> {
    part.iter()
        .map(|(row, _)| {
            let (file, key, _) = plan.source(*row);
            RowRef {
                file: file.to_owned(),
                key: key.to_owned(),
            }
        })
        .collect()
}

pub(super) fn visible_name(site: &Site) -> String {
    let mut name = String::new();
    let shown = site.unit.shown();
    let mut chars = shown.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            name.push(c);
        }
    }
    name
}

/// Who says a text: the name in angle brackets before it.
pub(super) fn speaker(site: &Site) -> Option<String> {
    if !matches!(site.unit.class, Class::Text | Class::Chat) {
        return None;
    }
    let sentences = site.unit.sentences();
    let name = sentences.iter().find_map(|sentence| sentence.speaker())?;
    Some(name.to_owned())
}

/// Whether someone says it: `<Guide> Hello`, `[Guide] Hello there`, or
/// `Guide: Hello there, friend`.
fn speaks(site: &Site) -> bool {
    if speaker(site).is_some() {
        return true;
    }
    let shown = visible_name(site);
    let named = |name: &str| {
        let words = name.split_whitespace().count();
        (1..=3).contains(&words) && name.chars().any(char::is_alphabetic)
    };
    let words = |text: &str| text.split_whitespace().count();
    match shown.trim_start().strip_prefix('[') {
        Some(rest) => rest
            .split_once(']')
            .is_some_and(|(name, said)| named(name) && words(said) > 1),
        None => shown
            .split_once(": ")
            .is_some_and(|(name, said)| named(name) && words(said) > 2),
    }
}
