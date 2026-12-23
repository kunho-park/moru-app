//! Who starts what: function tags, advancements, clicks and command blocks
//! run functions, functions run each other, now or later, and redstone runs
//! command blocks. Only what the files say outright is followed, and no way
//! goes round in circles.

use std::collections::{HashMap, HashSet};

use super::blocks::{Cell, Runs, Trigger};
use super::place::{Cuboid, Order, Started, Step, order};
use super::plan::FoundIn;
use super::redstone::Wiring;
use super::scan::Kind;
use super::visit::CommandAt;

/// A block, in one of [`Graph::dimensions`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Place {
    pub dimension: usize,
    pub at: [i32; 3],
}

/// Something that starts something, or is started.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Node {
    Function(String),
    /// With its `#`.
    Tag(String),
    Block(Place),
    /// What a player steps on or presses.
    Set(Trigger, Place),
    Advancement(String),
    Dialog(String),
    LootTable(String),
    /// `/trigger`, by its objective.
    Trigger(String),
    /// Index into [`Graph::clicks`].
    Click(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    Runs,
    Schedules,
    /// A signal gets there.
    Wires,
    /// The next command block of a chain.
    Chains,
}

#[derive(Debug)]
pub(super) struct Edge<'f> {
    pub from: Node,
    pub to: Node,
    pub how: How,
    /// The command that does it.
    pub order: Option<&'f Order>,
    /// Its line, in a function.
    pub line: u32,
    /// `None` when only the game knows.
    pub after: Option<u32>,
    /// What a command block has to find for its signal to go on.
    pub when: Vec<String>,
    pub area: Option<Cuboid>,
}

/// Words that run something when a player clicks them.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
struct Click {
    words: String,
    part: usize,
    line: Option<u32>,
    at: Option<[i32; 3]>,
}

/// One way something comes to run, the nearest edge first.
#[derive(Clone, Debug, Default)]
pub(super) struct Way<'g> {
    pub edges: Vec<&'g Edge<'g>>,
    /// Nothing the map says starts its far end.
    pub lost: bool,
}

/// How many of the ways something can run are told apart, and how far each
/// is followed.
const WAYS: usize = 3;
const STEPS: usize = 6;
const MOST_ON_A_ROUND: usize = 4_000;

pub(super) struct Graph<'f> {
    pub dimensions: Vec<&'f str>,
    pub commands: HashMap<Place, &'f CommandAt>,
    edges: Vec<Edge<'f>>,
    to: HashMap<Node, Vec<usize>>,
    from: HashMap<Node, Vec<usize>>,
    clicks: Vec<Click>,
    /// Objectives a click can set with `/trigger`.
    triggers: Vec<String>,
    /// Functions that schedule each other round and round.
    rounds: HashSet<Node>,
}

impl<'f> Graph<'f> {
    pub fn new(found: &'f [FoundIn]) -> Self {
        let mut graph = Graph {
            dimensions: Vec::new(),
            commands: HashMap::new(),
            edges: Vec::new(),
            to: HashMap::new(),
            from: HashMap::new(),
            clicks: Vec::new(),
            triggers: Vec::new(),
            rounds: HashSet::new(),
        };
        let mut wirings: Vec<Wiring<'f>> = Vec::new();
        for part in found {
            if matches!(part.source.kind, Kind::Region { .. }) {
                let dimension = graph.dimension(&part.area);
                wirings.resize_with(graph.dimensions.len(), Wiring::default);
                for wired in &part.found.wired {
                    wirings[dimension].add(wired);
                }
                for command in &part.found.commands {
                    let at = command.at;
                    graph.commands.insert(Place { dimension, at }, command);
                }
            }
        }
        for (index, part) in found.iter().enumerate() {
            for start in &part.found.starts {
                let Some(from) = graph.runner(index, part, &start.trail) else {
                    continue;
                };
                let order = order(&start.trail);
                let mut edges = Vec::new();
                let mut edge = |to, how, after| {
                    edges.push(Edge {
                        from: from.clone(),
                        to,
                        how,
                        order,
                        line: line(&start.trail).unwrap_or(0),
                        after,
                        when: Vec::new(),
                        area: None,
                    });
                };
                match &start.what {
                    Started::Function(id) => {
                        let how = if start.after == Some(0) {
                            How::Runs
                        } else {
                            How::Schedules
                        };
                        let to = if id.starts_with('#') {
                            Node::Tag(id.clone())
                        } else {
                            Node::Function(id.clone())
                        };
                        edge(to, how, start.after);
                    }
                    Started::Advancement(id) => {
                        edge(Node::Advancement(id.clone()), How::Runs, start.after);
                    }
                    Started::Dialog(id) => edge(Node::Dialog(id.clone()), How::Runs, start.after),
                    Started::LootTable(id) => {
                        edge(Node::LootTable(id.clone()), How::Runs, start.after);
                    }
                    Started::Trigger(objective) => {
                        edge(Node::Trigger(objective.clone()), How::Runs, start.after);
                        if !graph.triggers.contains(objective) {
                            graph.triggers.push(objective.clone());
                        }
                    }
                    Started::Power(cuboid) => {
                        let named = order.and_then(|order| order.dimension.as_deref());
                        let own = matches!(part.source.kind, Kind::Region { .. })
                            .then_some(part.area.as_str());
                        let reached = graph.powered(&wirings, *cuboid, named.or(own));
                        for (place, ticks) in reached {
                            let after = start.after.map(|after| after + ticks);
                            edge(Node::Block(place), How::Wires, after);
                        }
                    }
                }
                graph.edges.extend(edges);
            }
        }
        for (dimension, wiring) in wirings.iter().enumerate() {
            graph.wire(dimension, wiring);
        }
        for (index, edge) in graph.edges.iter().enumerate() {
            graph.to.entry(edge.to.clone()).or_default().push(index);
            graph.from.entry(edge.from.clone()).or_default().push(index);
        }
        graph.rounds = graph.go_round();
        graph
    }

    /// The functions on a way from what one schedules back to itself.
    fn go_round(&self) -> HashSet<Node> {
        let mut rounds = HashSet::new();
        let mut seen = HashSet::new();
        for edge in &self.edges {
            if edge.how != How::Schedules || !seen.insert((&edge.from, &edge.to)) {
                continue;
            }
            // Breadth first, and back along the way it was found.
            let mut from: HashMap<&Node, &Node> = HashMap::new();
            let mut next = vec![&edge.to];
            let mut at = 0;
            while at < next.len() && next.len() < MOST_ON_A_ROUND {
                let node = next[at];
                at += 1;
                if *node == edge.from {
                    rounds.insert(node.clone());
                    let mut way = node;
                    while let Some(before) = from.get(way) {
                        rounds.insert((*before).clone());
                        way = before;
                    }
                    break;
                }
                for edge in self.started(node) {
                    if edge.to != *next[0] && !from.contains_key(&edge.to) {
                        from.insert(&edge.to, node);
                        next.push(&edge.to);
                    }
                }
            }
        }
        rounds
    }

    /// Whether `node` runs again and again once it has run.
    pub fn repeats(&self, node: &Node) -> bool {
        self.rounds.contains(node)
            || match node {
                Node::Tag(id) => id == "#minecraft:tick",
                Node::Block(place) => self.commands.get(place).is_some_and(|command| {
                    matches!(
                        command.cell,
                        Cell::Command {
                            runs: Runs::Always,
                            ..
                        }
                    )
                }),
                _ => false,
            }
    }

    pub fn dimension(&mut self, name: &'f str) -> usize {
        self.dimensions
            .iter()
            .position(|known| *known == name)
            .unwrap_or_else(|| {
                self.dimensions.push(name);
                self.dimensions.len() - 1
            })
    }

    /// The command blocks a redstone block in one of the blocks of `cuboid`
    /// starts. A command that doesn't say its dimension counts where only one
    /// has anything there.
    fn powered(
        &self,
        wirings: &[Wiring<'_>],
        cuboid: Cuboid,
        dimension: Option<&str>,
    ) -> Vec<(Place, u32)> {
        if cuboid.volume() > 512 {
            return Vec::new();
        }
        let mut found = Vec::new();
        for (index, wiring) in wirings.iter().enumerate() {
            if dimension.is_some_and(|name| self.dimensions[index] != name) {
                continue;
            }
            let mut reached: HashMap<[i32; 3], u32> = HashMap::new();
            for at in cuboid.blocks() {
                let itself = Place {
                    dimension: index,
                    at,
                };
                let blocks = if self.commands.contains_key(&itself) {
                    vec![(at, 0)]
                } else {
                    wiring.after_power(at)
                };
                for (at, ticks) in blocks {
                    let first = reached.entry(at).or_insert(ticks);
                    *first = ticks.min(*first);
                }
            }
            if !reached.is_empty() {
                found.push((index, reached));
            }
        }
        if dimension.is_none() && found.len() > 1 {
            return Vec::new();
        }
        let mut found: Vec<(Place, u32)> = found
            .into_iter()
            .flat_map(|(dimension, reached)| {
                reached
                    .into_iter()
                    .map(move |(at, ticks)| (Place { dimension, at }, ticks))
            })
            .collect();
        found.sort_by_key(|(place, ticks)| (*ticks, *place));
        found
    }

    /// The edges that follow from how the blocks of a dimension stand.
    fn wire(&mut self, dimension: usize, wiring: &Wiring<'_>) {
        let mut blocks: Vec<(Place, &CommandAt)> = self
            .commands
            .iter()
            .filter(|(place, _)| place.dimension == dimension)
            .map(|(place, command)| (*place, *command))
            .collect();
        blocks.sort_by_key(|(place, _)| *place);
        let wires = |from: Node, to: [i32; 3], ticks| Edge {
            from,
            to: Node::Block(Place { dimension, at: to }),
            how: How::Wires,
            order: None,
            line: 0,
            after: Some(ticks),
            when: Vec::new(),
            area: None,
        };
        for (place, command) in blocks {
            let (when, area) = match &command.test {
                Some((when, area)) => (when.clone(), *area),
                None => (vec![format!("{} does something", command.says)], None),
            };
            for (to, ticks) in wiring.after_command(place.at) {
                self.edges.push(Edge {
                    when: when.clone(),
                    area,
                    ..wires(Node::Block(place), to, ticks)
                });
            }
            if let Some(next) = wiring.next_in_chain(place.at) {
                let conditional = matches!(
                    wiring.cell(next),
                    Cell::Command {
                        conditional: true,
                        ..
                    }
                );
                self.edges.push(Edge {
                    how: How::Chains,
                    when: if conditional { when } else { Vec::new() },
                    area: area.filter(|_| conditional),
                    ..wires(Node::Block(place), next, 0)
                });
            }
        }
        for (at, kind, on) in wiring.triggers() {
            let from = Node::Set(kind, Place { dimension, at });
            for (to, ticks) in wiring.after_trigger(at, on) {
                self.edges.push(wires(from.clone(), to, ticks));
            }
        }
    }

    /// What runs the innermost command of `trail`; `None` when it isn't in
    /// one, or in something this graph doesn't know.
    pub fn runner(&mut self, index: usize, part: &'f FoundIn, trail: &[Step]) -> Option<Node> {
        let last = trail
            .iter()
            .rposition(|step| matches!(step, Step::Order(_)))
            .or_else(|| (!matches!(part.source.kind, Kind::Region { .. })).then_some(0))?;
        let own = || {
            let id = part.source.id.clone();
            Some(match part.source.kind {
                Kind::Function => Node::Function(id),
                Kind::FunctionTag => Node::Tag(format!("#{id}")),
                Kind::Advancement => Node::Advancement(id),
                Kind::Dialog => Node::Dialog(id),
                Kind::Loot => Node::LootTable(id),
                // Java 1.12's game rule for a function that runs every tick.
                Kind::Level => Node::Tag("#minecraft:tick".to_owned()),
                _ => return None,
            })
        };
        for (at, step) in trail[..last].iter().enumerate().rev() {
            match step {
                Step::Click(words) => {
                    let click = Click {
                        words: words.clone(),
                        part: index,
                        line: line(trail),
                        at: trail[..at].iter().find_map(|step| match step {
                            Step::Thing(thing) => thing.at,
                            _ => None,
                        }),
                    };
                    let known = self.clicks.iter().position(|known| *known == click);
                    return Some(Node::Click(known.unwrap_or_else(|| {
                        self.clicks.push(click);
                        self.clicks.len() - 1
                    })));
                }
                Step::Thing(thing) => {
                    let dimension = thing.dimension.as_deref().or_else(|| {
                        matches!(part.source.kind, Kind::Region { .. })
                            .then_some(part.area.as_str())
                    });
                    if let (Some(at), Some(name)) = (thing.at, dimension)
                        && let Some(dimension) =
                            self.dimensions.iter().position(|known| *known == name)
                    {
                        return Some(Node::Block(Place { dimension, at }));
                    }
                }
                _ => {}
            }
        }
        own()
    }

    /// Whether something runs without anything that starts it.
    fn runs_itself(&self, node: &Node) -> bool {
        match node {
            Node::Tag(id) => matches!(id.as_str(), "#minecraft:load" | "#minecraft:tick"),
            Node::Set(..) | Node::Click(_) | Node::Advancement(_) => true,
            Node::Block(place) => self.commands.get(place).is_some_and(|command| {
                command.always
                    && !matches!(
                        command.cell,
                        Cell::Command {
                            runs: Runs::InChain,
                            ..
                        }
                    )
            }),
            _ => false,
        }
    }

    /// The first edge from each thing that starts `node`.
    pub fn starters(&self, node: &Node) -> Vec<&Edge<'f>> {
        let mut seen = HashSet::new();
        self.to
            .get(node)
            .into_iter()
            .flatten()
            .map(|&index| &self.edges[index])
            .filter(|edge| edge.from != *node && seen.insert(&edge.from))
            .collect()
    }

    /// How `node` comes to run, a few ways when there are several, and how
    /// many there are.
    pub fn ways(&self, node: &Node) -> (Vec<Way<'_>>, usize) {
        let near = self.starters(node);
        let count = near.len();
        if near.is_empty() {
            let lost = !self.runs_itself(node);
            return (
                vec![Way {
                    edges: Vec::new(),
                    lost,
                }],
                0,
            );
        }
        let ways = near
            .into_iter()
            .take(WAYS)
            .map(|edge| {
                let mut seen = HashSet::from([node, &edge.from]);
                let mut edges = vec![edge];
                let mut lost = false;
                while edges.len() < STEPS {
                    let far = &edges[edges.len() - 1].from;
                    let mut next = self.starters(far);
                    if next.is_empty() {
                        lost = !self.runs_itself(far);
                    }
                    next.retain(|edge| !seen.contains(&edge.from));
                    if next.len() > 1 {
                        // Of several, the one that needs nothing else.
                        next.retain(|edge| self.runs_itself(&edge.from));
                    }
                    let &[one] = next.as_slice() else { break };
                    seen.insert(&one.from);
                    edges.push(one);
                }
                Way { edges, lost }
            })
            .collect();
        (ways, count)
    }

    /// The objective `order` waits for that a click can set.
    pub fn awaited(&self, order: &Order) -> Option<Node> {
        let texts = || {
            let whom = [&order.runner, &order.to, &order.moved];
            order.when.iter().chain(whom.into_iter().flatten())
        };
        let word = |c: char| c.is_alphanumeric() || "_-.+".contains(c);
        self.triggers
            .iter()
            .find(|objective| {
                texts().any(|text| {
                    text.split(|c: char| !word(c))
                        .any(|part| part == objective.as_str())
                })
            })
            .map(|objective| Node::Trigger(objective.clone()))
    }

    /// What players set off that starts something, in a fixed order.
    pub fn wired(&self) -> Vec<Node> {
        let mut nodes: Vec<&Node> = self
            .from
            .keys()
            .filter(|node| matches!(node, Node::Set(..)))
            .collect();
        nodes.sort_by_key(|node| match node {
            Node::Set(_, place) => Some(*place),
            _ => None,
        });
        nodes.into_iter().cloned().collect()
    }

    /// What `node` starts, in the order its commands stand.
    pub fn started(&self, node: &Node) -> impl Iterator<Item = &Edge<'f>> {
        self.from
            .get(node)
            .into_iter()
            .flatten()
            .map(|&index| &self.edges[index])
    }

    /// As [`crate::scene::Shown::via`] names it.
    pub fn name(&self, node: &Node) -> String {
        let place = |what: &str, place: &Place| {
            let [x, y, z] = place.at;
            format!("{what} {} {x} {y} {z}", self.dimensions[place.dimension])
        };
        match node {
            Node::Function(id) => format!("function {id}"),
            Node::Tag(id) => id.clone(),
            Node::Block(at) => place("block", at),
            Node::Set(kind, at) => place(kind.name(), at),
            Node::Advancement(id) => format!("advancement {id}"),
            Node::Dialog(id) => format!("dialog {id}"),
            Node::LootTable(id) => format!("loot_table {id}"),
            Node::Trigger(objective) => format!("trigger {objective}"),
            Node::Click(index) => format!("click {}", self.clicks[*index].words),
        }
    }
}

/// The function's line a trail goes through.
pub(super) fn line(trail: &[Step]) -> Option<u32> {
    trail.iter().find_map(|step| match step {
        Step::Line(number) => Some(*number),
        _ => None,
    })
}
