//! Follows every text of a jar's classes from where it is written to what
//! becomes of it.
//!
//! The code of each method is gone through once with values that stand for
//! themselves: what an instruction gives is a node, and where it goes next is
//! an edge, be it a parameter, a field, a list or a call to somebody else's
//! code. All methods together make one graph, and what becomes of a text is
//! what the ends of its ways say ([`uses`]).
//!
//! Values that others are put into, such as lists and functions, have two
//! nodes: what comes out of them, and, at the next number, what goes in. A
//! list handed to a method that fills it gets what went in there back that
//! way.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use rayon::prelude::*;

use super::opcodes::{self as op, u16_at};
use super::shape;
use super::uses::{self, Rule, Uses};
use crate::jar::class_file::{ACC_STATIC, ClassFile, Member};

/// What a value holds; the number after it is what is put into it.
type Node = u32;

const NOTHING: Node = 0;
/// Set in the nodes of one class until those of all are put together.
const LOCAL: Node = 1 << 31;
/// The nodes for what can become of a text, one for each bit of [`Uses`].
const USES: Node = 2;
/// Any colour. Compilers since Java 19 make a string of it before they join it
/// to a text, so by its type nobody would know it there.
const COLOR: Node = USES + 2 * Uses::BITS;
const FIRST_FREE: Node = COLOR + 2;

/// Slots of all blocks of one method; no compiler writes a method with more.
const MAX_SLOTS: usize = 4 * 1024 * 1024;
/// How often the instructions of a method may be gone through on average
/// until its loops settle. Two or three times is usual.
const MAX_ROUNDS: usize = 64;
/// Ancestors of a class looked at for a method it has from them.
const MAX_ANCESTORS: usize = 64;
/// The sentences made of one that the code chooses words for. Somebody
/// translates each of them.
const MAX_SENTENCES: usize = 4;

/// A text as a class has it.
pub struct Text<'a> {
    /// With `\1` for each value of a joined one.
    pub text: Cow<'a, str>,
    pub class: &'a str,
    pub method: &'a str,
    /// Everything that becomes of it.
    pub uses: Uses,
    /// It is shown right where it is written, on no other way.
    pub is_direct: bool,
    /// What it is a part of, with the other parts and `\1` for values.
    pub whole: Option<String>,
    /// Methods outside the jar it goes into that are not known here.
    pub outside: Vec<Member<'a>>,
}

/// Every text written in `classes`, by class and place.
pub fn texts<'a>(
    classes: &'a [ClassFile<'a>],
    interrupted: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<Text<'a>>> {
    let program = Program::new(classes);
    let found = classes
        .par_iter()
        .map(|class| (!interrupted()).then(|| Walk::new(&program, class).run()))
        .collect::<Option<Vec<_>>>()?;
    (!interrupted()).then(|| program.end(found))
}

#[derive(Clone, Copy)]
struct MethodAt {
    /// What it gives. The parameters follow, two numbers each.
    gives: Node,
    is_static: bool,
}

impl MethodAt {
    fn parameter(self, index: usize) -> Node {
        self.gives + 2 + 2 * index as Node
    }
}

/// The classes of a jar, and the nodes that more than one of them can name.
struct Program<'a> {
    classes: &'a [ClassFile<'a>],
    by_name: HashMap<&'a str, &'a ClassFile<'a>>,
    methods: HashMap<Member<'a>, MethodAt>,
    fields: HashMap<(&'a str, &'a str), Node>,
    size: Node,
}

impl<'a> Program<'a> {
    fn new(classes: &'a [ClassFile<'a>]) -> Self {
        let mut size = FIRST_FREE;
        let mut methods = HashMap::new();
        let mut fields = HashMap::new();
        for class in classes {
            for method in &class.methods {
                let member = Member {
                    owner: class.name,
                    name: method.name,
                    desc: method.desc,
                };
                let at = MethodAt {
                    gives: size,
                    is_static: method.access & ACC_STATIC != 0,
                };
                methods.insert(member, at);
                size += 2 + 2 * arguments(method.desc).count() as Node;
            }
            for field in &class.fields {
                fields.insert((class.name, *field), size);
                size += 2;
            }
        }
        Program {
            classes,
            by_name: classes.iter().map(|class| (class.name, class)).collect(),
            methods,
            fields,
            size,
        }
    }

    /// The classes and interfaces `name` is made from, nearest first, as far
    /// as they are in the jar; `each` gets those that are not.
    fn ancestors(&self, name: &'a str, mut outside: impl FnMut(&'a str)) -> Vec<&'a ClassFile<'a>> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        let mut next = std::collections::VecDeque::from([name]);
        while let Some(name) = next.pop_front() {
            if name.is_empty() || found.len() == MAX_ANCESTORS || !seen.insert(name) {
                continue;
            }
            match self.by_name.get(name) {
                Some(class) => {
                    found.push(*class);
                    next.push_back(class.superclass);
                    next.extend(&class.interfaces);
                }
                None => outside(name),
            }
        }
        found
    }

    /// Who does what a call says, in the jar.
    fn method(&self, call: Member<'a>) -> Option<MethodAt> {
        if let Some(at) = self.methods.get(&call) {
            return Some(*at);
        }
        self.ancestors(call.owner, |_| {}).iter().find_map(|class| {
            let inherited = Member {
                owner: class.name,
                ..call
            };
            self.methods.get(&inherited).copied()
        })
    }

    fn field(&self, field: Member<'a>) -> Option<Node> {
        let known = self.fields.get(&(field.owner, field.name)).copied();
        known.or_else(|| {
            let ancestors = self.ancestors(field.owner, |_| {});
            let mut owners = ancestors.iter().map(|class| (class.name, field.name));
            owners.find_map(|field| self.fields.get(&field).copied())
        })
    }

    /// The edges between what a class overrides and what it overrides it
    /// with, and what the game does with methods it calls itself.
    fn inherited(&self, class: &'a ClassFile<'a>) -> Vec<(Node, Node)> {
        let mut edges = Vec::new();
        let ancestors = self.ancestors(class.name, |_| {});
        let is_debug = mixes_into(class).any(uses::is_debug_screen);
        for method in &class.methods {
            let member = Member {
                owner: class.name,
                name: method.name,
                desc: method.desc,
            };
            let at = self.methods[&member];
            let mut uses = if is_debug { uses::DEBUG } else { 0 };
            if is_text(gives(method.desc)) {
                uses |= uses::given(method.name).unwrap_or(0);
            }
            edges.extend(ends(uses).flat_map(|end| [(at.gives, end), (at.gives + 1, end)]));
            if let Some((index, uses)) = uses::filled(method.name) {
                edges.extend(ends(uses).map(|end| (at.parameter(index) + 1, end)));
            }
            let explains = uses::is_comment(method.name);
            for index in 0..arguments(method.desc).count() {
                let parameter = at.parameter(index);
                if explains {
                    edges.extend(ends(uses::SETTING).map(|end| (parameter, end)));
                }
                edges.push((parameter + 1, parameter));
                if is_debug {
                    edges.extend(ends(uses::DEBUG).map(|end| (parameter + 1, end)));
                }
            }
            if at.is_static || method.name.starts_with('<') {
                continue;
            }
            for ancestor in &ancestors[1..] {
                let overridden = Member {
                    owner: ancestor.name,
                    ..member
                };
                if let Some(above) = self.methods.get(&overridden) {
                    edges.push((at.gives, above.gives));
                    edges.push((above.gives + 1, at.gives + 1));
                    for index in 0..arguments(method.desc).count() {
                        edges.push((above.parameter(index), at.parameter(index)));
                        edges.push((at.parameter(index) + 1, above.parameter(index) + 1));
                    }
                }
            }
        }
        for field in &class.fields {
            let at = self.fields[&(class.name, *field)];
            edges.push((at + 1, at));
        }
        edges
    }

    /// Puts together what was found in each class and says what becomes of
    /// every text.
    fn end(&self, found: Vec<Found<'a>>) -> Vec<Text<'a>> {
        let mut edges: Vec<(Node, Node)> = self
            .classes
            .par_iter()
            .flat_map_iter(|class| self.inherited(class))
            .collect();
        let mut size = self.size;
        let mut texts = Vec::new();
        let mut outside: Vec<(Node, Member<'a>)> = Vec::new();
        for class in found {
            let place = |node: Node| {
                if node & LOCAL == 0 {
                    node
                } else {
                    size + (node ^ LOCAL)
                }
            };
            edges.extend(
                class
                    .edges
                    .iter()
                    .map(|&(from, to)| (place(from), place(to))),
            );
            outside.extend(
                class
                    .outside
                    .into_iter()
                    .map(|(member, node)| (place(node), member)),
            );
            texts.extend(
                class
                    .texts
                    .into_iter()
                    .map(|(node, text)| (place(node), text)),
            );
            size += class.size;
        }
        let into = Incoming::new(size, &edges);
        let mut uses = vec![0 as Uses; size as usize];
        let mut next: Vec<Node> = (0..Uses::BITS).map(|bit| USES + 2 * bit).collect();
        for (bit, &node) in next.iter().enumerate() {
            uses[node as usize] = 1 << bit;
        }
        while let Some(node) = next.pop() {
            let ends = uses[node as usize];
            for &from in into.of(node) {
                let known = &mut uses[from as usize];
                if *known | ends != *known {
                    *known |= ends;
                    next.push(from);
                }
            }
        }
        let shown = USES + 2 * uses::SHOWN.trailing_zeros();
        let direct: HashSet<Node> = into.of(shown).iter().copied().collect();
        for (node, text) in &mut texts {
            text.uses = uses[*node as usize];
            text.is_direct = direct.contains(node);
        }
        into.reached_from(&outside, &mut texts);
        texts.into_iter().map(|(_, text)| text).collect()
    }
}

/// The edges of the graph by where they end.
struct Incoming {
    starts: Vec<u32>,
    from: Vec<Node>,
}

impl Incoming {
    fn new(size: Node, edges: &[(Node, Node)]) -> Self {
        let mut starts = vec![0; size as usize + 1];
        for &(_, to) in edges {
            starts[to as usize + 1] += 1;
        }
        for at in 1..starts.len() {
            starts[at] += starts[at - 1];
        }
        let mut free = starts.clone();
        let mut from = vec![NOTHING; edges.len()];
        for &(start, to) in edges {
            let place = &mut free[to as usize];
            from[*place as usize] = start;
            *place += 1;
        }
        Incoming { starts, from }
    }

    fn of(&self, node: Node) -> &[Node] {
        let node = node as usize;
        &self.from[self.starts[node] as usize..self.starts[node + 1] as usize]
    }

    /// Notes with each text that nobody is known to show which calls outside
    /// the jar it goes into.
    fn reached_from<'a>(&self, outside: &[(Node, Member<'a>)], texts: &mut [(Node, Text<'a>)]) {
        const STEPS: usize = 20_000;
        let by_node: HashMap<Node, usize> = texts
            .iter()
            .enumerate()
            .filter(|(_, (_, text))| text.uses & uses::SHOWN == 0)
            .map(|(index, (node, _))| (*node, index))
            .collect();
        let mut seen = HashSet::new();
        for &(end, member) in outside {
            seen.clear();
            let mut next = vec![end];
            while let Some(node) = next.pop() {
                if seen.len() > STEPS || !seen.insert(node) {
                    continue;
                }
                if let Some(&index) = by_node.get(&node) {
                    let known = &mut texts[index].1.outside;
                    if !known.contains(&member) {
                        known.push(member);
                    }
                }
                next.extend(self.of(node));
            }
        }
    }
}

/// The classes a mixin goes into.
fn mixes_into<'c>(class: &'c ClassFile<'_>) -> impl Iterator<Item = &'c str> {
    use crate::jar::class_file::Value;
    let values = class
        .annotations
        .iter()
        .filter(|annotation| annotation.desc == super::MIXIN)
        .flat_map(|annotation| annotation.values.iter());
    values
        .flat_map(|(_, value)| value.each())
        .filter_map(|value| match value {
            Value::Text(name) => Some(name.as_ref()),
            Value::Class(desc) => Some(desc.trim_start_matches('L').trim_end_matches(';')),
            _ => None,
        })
}

fn ends(uses: Uses) -> impl Iterator<Item = Node> {
    (0..Uses::BITS)
        .filter(move |bit| uses & 1 << bit != 0)
        .map(|bit| USES + 2 * bit)
}

/// The descriptors of a method's arguments.
fn arguments(desc: &str) -> impl Iterator<Item = &str> {
    let mut rest = desc.strip_prefix('(').unwrap_or_default();
    std::iter::from_fn(move || {
        let start = rest.find(|c| c != '[')?;
        let end = match rest.as_bytes()[start] {
            b'L' => rest.find(';')? + 1,
            b')' => return None,
            _ => start + rest[start..].chars().next()?.len_utf8(),
        };
        let argument = &rest[..end];
        rest = &rest[end..];
        Some(argument)
    })
}

fn is_reference(desc: &str) -> bool {
    desc.starts_with(['L', '['])
}

/// How many places of the stack a value takes.
fn places(desc: &str) -> usize {
    match desc.as_bytes().first() {
        Some(b'V') | None => 0,
        Some(b'J' | b'D') => 2,
        _ => 1,
    }
}

/// A class's name without what a descriptor has around it; an array keeps
/// its brackets.
fn class_of(desc: &str) -> &str {
    match desc.strip_prefix('L') {
        Some(name) => name.trim_end_matches(';'),
        None => desc,
    }
}

#[derive(Default)]
struct Found<'a> {
    /// How many nodes it has of its own.
    size: Node,
    edges: Vec<(Node, Node)>,
    texts: Vec<(Node, Text<'a>)>,
    outside: Vec<(Member<'a>, Node)>,
}

struct Argument<'a> {
    desc: &'a str,
    /// A text, or something that texts are in.
    is_text: bool,
}

enum Does {
    Own(MethodAt),
    Known(Rule),
    Unknown,
}

/// A call, as the constant that names it says.
struct Call<'a> {
    member: Member<'a>,
    arguments: Vec<Argument<'a>>,
    gives: &'a str,
    does: Does,
}

/// Goes through the methods of one class.
struct Walk<'p, 'a> {
    program: &'p Program<'a>,
    class: &'a ClassFile<'a>,
    is_debug: bool,
    found: Found<'a>,
    calls: HashMap<u16, Rc<Call<'a>>>,
    method: &'a str,
    /// The nodes an instruction made, so that going through it again makes no
    /// others.
    made: HashMap<(usize, u8), Node>,
    /// The parts of each builder and component, in the order one block of the
    /// code adds them.
    parts: HashMap<(Node, usize), Vec<(usize, Node)>>,
    /// What one block of the code puts into each array of texts it makes.
    arrays: HashMap<(Node, usize), Vec<(usize, Node)>>,
    /// The lists among what has parts, where each part is a line.
    lists: HashSet<Node>,
    /// What each value can be that more than one way leads to.
    chosen: HashMap<Node, Vec<Node>>,
    block: usize,
}

/// Which values the stack and the local variables have where a block begins.
struct Entry {
    slots: Vec<Node>,
    /// Slots whose node was made for this block, because more than one value
    /// can be in them.
    joined: Vec<bool>,
}

/// One method while its blocks are gone through.
struct Blocks<'c> {
    code: &'c [u8],
    locals: usize,
    /// Which block begins at a place of the code.
    at: Vec<u32>,
    entries: Vec<Option<Entry>>,
    next: BTreeSet<usize>,
}

const NO_BLOCK: u32 = u32::MAX;

impl<'p, 'a> Walk<'p, 'a> {
    fn new(program: &'p Program<'a>, class: &'a ClassFile<'a>) -> Self {
        Walk {
            program,
            class,
            is_debug: mixes_into(class).any(uses::is_debug_screen),
            found: Found::default(),
            calls: HashMap::new(),
            method: "",
            made: HashMap::new(),
            parts: HashMap::new(),
            arrays: HashMap::new(),
            lists: HashSet::new(),
            chosen: HashMap::new(),
            block: 0,
        }
    }

    fn run(mut self) -> Found<'a> {
        for index in 0..self.class.methods.len() {
            self.method = self.class.methods[index].name;
            self.made.clear();
            self.parts.clear();
            self.arrays.clear();
            self.lists.clear();
            self.chosen.clear();
            let first = self.found.texts.len();
            // A method that can't be read is one whose texts nobody finds.
            let _ = self.method(index);
            self.wholes(first);
        }
        self.found
    }

    fn node(&mut self) -> Node {
        let node = LOCAL | self.found.size;
        self.found.size += 2;
        node
    }

    /// The node the instruction at `at` makes, `which` of them.
    fn made(&mut self, at: usize, which: u8) -> Node {
        if let Some(&node) = self.made.get(&(at, which)) {
            return node;
        }
        let node = self.node();
        self.made.insert((at, which), node);
        node
    }

    /// `to` can be what `from` is. What a function is given later is only an
    /// end that things go into, so nothing comes back from there.
    fn flow(&mut self, from: Node, to: Node) {
        if from != NOTHING && from != to {
            self.found.edges.push((from, to));
            if from & 1 == 0 {
                self.found.edges.push((to + 1, from + 1));
            }
        }
    }

    /// `value` is put into `holder`.
    fn put(&mut self, value: Node, holder: Node) {
        if value != NOTHING && holder != NOTHING {
            self.found.edges.push((value, holder | 1));
        }
    }

    fn meets(&mut self, value: Node, uses: Uses) {
        if value != NOTHING {
            self.found.edges.extend(ends(uses).map(|end| (value, end)));
        }
    }

    /// A value that others are put into and come out of again.
    fn holder(&mut self, at: usize) -> Node {
        let is_new = !self.made.contains_key(&(at, 0));
        let node = self.made(at, 0);
        if is_new {
            self.found.edges.push((node + 1, node));
        }
        node
    }

    /// One value that is any of `values`.
    fn join(&mut self, at: usize, which: u8, values: impl IntoIterator<Item = Node>) -> Node {
        let mut one = NOTHING;
        let mut joined = NOTHING;
        for value in values {
            if value == NOTHING || value == one {
                continue;
            }
            if one == NOTHING {
                one = value;
                continue;
            }
            if joined == NOTHING {
                joined = self.made(at, which);
                self.flow(one, joined);
            }
            self.flow(value, joined);
        }
        if joined == NOTHING { one } else { joined }
    }

    fn text(&mut self, at: usize, which: u8, text: Cow<'a, str>) -> Node {
        if let Some(&node) = self.made.get(&(at, which)) {
            return node;
        }
        let node = self.made(at, which);
        self.found.texts.push((
            node,
            Text {
                text,
                class: self.class.name,
                method: self.method,
                uses: 0,
                is_direct: false,
                whole: None,
                outside: Vec::new(),
            },
        ));
        node
    }

    fn method(&mut self, index: usize) -> Option<()> {
        let method = &self.class.methods[index];
        let code = method.code.as_ref()?;
        let at = self.program.methods[&Member {
            owner: self.class.name,
            name: method.name,
            desc: method.desc,
        }];
        let (locals, stack) = (usize::from(code.locals), usize::from(code.stack));

        // Where instructions begin, and where blocks do.
        const INSTRUCTION: u8 = 1;
        const BLOCK: u8 = 2;
        let mut begins = vec![0_u8; code.bytes.len()];
        let mut place = 0;
        while place < code.bytes.len() {
            begins[place] |= INSTRUCTION;
            let (mut is_jump, mut fits) = (false, true);
            let goes_on = op::jumps(code.bytes, place, |to| {
                is_jump = true;
                match begins.get_mut(to) {
                    Some(begin) => *begin |= BLOCK,
                    None => fits = false,
                }
            })?;
            place += op::length(code.bytes, place)?;
            if !fits {
                return None;
            }
            if (is_jump || !goes_on) && place < code.bytes.len() {
                begins[place] |= BLOCK;
            }
        }
        *begins.first_mut()? |= BLOCK;
        for handler in &code.handlers {
            for place in [handler.start, handler.target] {
                *begins.get_mut(usize::from(place))? |= BLOCK;
            }
            if let Some(end) = begins.get_mut(usize::from(handler.end)) {
                *end |= BLOCK;
            }
        }
        let mut starts = Vec::new();
        let mut blocks = Blocks {
            code: code.bytes,
            locals,
            at: vec![NO_BLOCK; begins.len()],
            entries: Vec::new(),
            next: BTreeSet::from([0]),
        };
        for (place, begin) in begins.iter().enumerate() {
            if begin & BLOCK != 0 {
                if begin & INSTRUCTION == 0 {
                    return None;
                }
                blocks.at[place] = starts.len() as u32;
                starts.push(place);
            }
        }
        if starts.len().saturating_mul(locals + stack + 1) > MAX_SLOTS
            || starts.len().saturating_mul(code.handlers.len()) > MAX_SLOTS
        {
            return None;
        }
        blocks.entries.resize_with(starts.len(), || None);

        let mut slots = vec![NOTHING; locals];
        let mut local = usize::from(!at.is_static);
        for (index, argument) in arguments(method.desc).enumerate() {
            if is_reference(argument) {
                *slots.get_mut(local)? = at.parameter(index);
            }
            local += places(argument);
        }
        blocks.enter(self, 0, &slots);

        let mut rounds = MAX_ROUNDS * code.bytes.len();
        let mut targets = Vec::new();
        while let Some(block) = blocks.next.pop_first() {
            self.block = block;
            let start = starts[block];
            slots.clone_from(&blocks.entries[block].as_ref()?.slots);
            let handlers: Vec<usize> = code
                .handlers
                .iter()
                .filter(|handler| (handler.start..handler.end).contains(&(start as u16)))
                .map(|handler| usize::from(handler.target))
                .collect();
            for &handler in &handlers {
                blocks.fail(self, handler, &slots);
            }
            let mut place = start;
            loop {
                rounds = rounds.checked_sub(1)?;
                let stored = self.step(&mut slots, &blocks, place, at)?;
                if slots.len() > locals + stack {
                    return None;
                }
                if stored {
                    for &handler in &handlers {
                        blocks.fail(self, handler, &slots);
                    }
                }
                targets.clear();
                let goes_on = op::jumps(code.bytes, place, |to| targets.push(to))?;
                place += op::length(code.bytes, place)?;
                for &target in &targets {
                    blocks.enter(self, target, &slots)?;
                }
                if !goes_on {
                    break;
                }
                if *blocks.at.get(place)? != NO_BLOCK {
                    blocks.enter(self, place, &slots)?;
                    break;
                }
            }
        }
        Some(())
    }

    /// Does what the instruction at `at` does. Whether it stored a value in a
    /// local variable.
    fn step(
        &mut self,
        slots: &mut Vec<Node>,
        blocks: &Blocks,
        at: usize,
        method: MethodAt,
    ) -> Option<bool> {
        let code = blocks.code;
        let locals = blocks.locals;
        let opcode = code[at];
        let pop = |slots: &mut Vec<Node>| {
            if slots.len() > locals {
                slots.pop()
            } else {
                None
            }
        };
        let local = |slots: &mut Vec<Node>, index: usize| (index < locals).then(|| slots[index]);
        match opcode {
            op::LDC | op::LDC_W => {
                let index = match opcode {
                    op::LDC => u16::from(code[at + 1]),
                    _ => u16_at(code, at + 1)? as u16,
                };
                let node = match self.class.pool.text(index) {
                    Some(text) if !text.is_empty() => self.text(at, 0, text),
                    _ => NOTHING,
                };
                slots.push(node);
            }
            op::ALOAD | op::ALOAD_0..=op::ALOAD_3 => {
                let index = match opcode {
                    op::ALOAD => usize::from(code[at + 1]),
                    _ => usize::from(opcode - op::ALOAD_0),
                };
                let node = local(slots, index)?;
                slots.push(node);
            }
            op::ISTORE..=op::ASTORE | op::ISTORE_0..=op::ASTORE_3 => {
                let (kind, index) = match opcode {
                    op::ISTORE..=op::ASTORE => (opcode - op::ISTORE, usize::from(code[at + 1])),
                    _ => (
                        (opcode - op::ISTORE_0) / 4,
                        usize::from((opcode - op::ISTORE_0) % 4),
                    ),
                };
                return self.store(slots, locals, kind, index);
            }
            op::WIDE => {
                let index = u16_at(code, at + 2)?;
                match code[at + 1] {
                    op::ALOAD => {
                        let node = local(slots, index)?;
                        slots.push(node);
                    }
                    op::LLOAD | op::DLOAD => slots.extend([NOTHING; 2]),
                    op::ILOAD..=op::DLOAD => slots.push(NOTHING),
                    kind @ op::ISTORE..=op::ASTORE => {
                        return self.store(slots, locals, kind - op::ISTORE, index);
                    }
                    _ => {}
                }
            }
            op::AALOAD => {
                pop(slots)?;
            }
            op::AASTORE => {
                let value = pop(slots)?;
                pop(slots)?;
                let array = pop(slots)?;
                self.put(value, array);
                if let Some(lines) = self.arrays.get_mut(&(array, self.block))
                    && !lines.iter().any(|&(place, _)| place == at)
                {
                    lines.push((at, value));
                }
            }
            op::ANEWARRAY => {
                pop(slots)?;
                let node = self.holder(at);
                if self.class.pool.class(u16_at(code, at + 1)? as u16) == "java/lang/String" {
                    self.arrays.entry((node, self.block)).or_default();
                }
                slots.push(node);
            }
            op::MULTIANEWARRAY => {
                for _ in 0..code[at + 3] {
                    pop(slots)?;
                }
                let node = self.holder(at);
                slots.push(node);
            }
            op::DUP..=op::SWAP => shuffle(slots, locals, opcode)?,
            op::ARETURN => {
                let value = pop(slots)?;
                self.flow(value, method.gives);
            }
            op::GETSTATIC..=op::PUTFIELD => {
                let field = self.class.pool.member(u16_at(code, at + 1)? as u16)?;
                let node = match self.program.field(field) {
                    _ if is_color(field.desc) => COLOR,
                    Some(node) if is_reference(field.desc) => node,
                    Some(_) => NOTHING,
                    None => match uses::field(field.owner, field.name) {
                        Some(uses) => {
                            let node = self.made(at, 0);
                            self.meets(node, uses);
                            self.meets(node + 1, uses);
                            node
                        }
                        None => NOTHING,
                    },
                };
                if matches!(opcode, op::PUTSTATIC | op::PUTFIELD) {
                    let value = (0..places(field.desc)).try_fold(NOTHING, |_, _| pop(slots))?;
                    if node != NOTHING {
                        self.flow(value, node);
                    }
                }
                if matches!(opcode, op::GETFIELD | op::PUTFIELD) {
                    pop(slots)?;
                }
                if matches!(opcode, op::GETSTATIC | op::GETFIELD) {
                    slots.push(node);
                    slots.extend((1..places(field.desc)).map(|_| NOTHING));
                }
            }
            op::NEW => {
                let class = self.class.pool.class(u16_at(code, at + 1)? as u16);
                let is_component =
                    matches!(uses::rule(class, "<init>", ""), Some(Rule::Component(_)));
                let node = if uses::holds(class) || is_component {
                    self.holder(at)
                } else {
                    NOTHING
                };
                slots.push(node);
            }
            op::INVOKEVIRTUAL..=op::INVOKEINTERFACE => {
                let call = self.call(u16_at(code, at + 1)? as u16)?;
                let mut values = Vec::with_capacity(call.arguments.len());
                for argument in call.arguments.iter().rev() {
                    let value = (0..places(argument.desc)).try_fold(NOTHING, |_, _| pop(slots))?;
                    values.push(if is_reference(argument.desc) {
                        value
                    } else {
                        NOTHING
                    });
                }
                values.reverse();
                let of = match opcode {
                    op::INVOKESTATIC => None,
                    _ => Some(pop(slots)?),
                };
                let given = self.calls(at, &call, of, &values);
                give(slots, call.gives, given);
            }
            op::INVOKEDYNAMIC => {
                let (link, name, desc) = self.class.pool.dynamic(u16_at(code, at + 1)? as u16)?;
                let mut values = Vec::new();
                let types: Vec<&str> = arguments(desc).collect();
                for argument in types.iter().rev() {
                    let value = (0..places(argument)).try_fold(NOTHING, |_, _| pop(slots))?;
                    values.push(if is_reference(argument) {
                        value
                    } else {
                        NOTHING
                    });
                }
                values.reverse();
                let given = self.linked(at, link, name, desc, &values);
                give(slots, gives(desc), given);
            }
            _ => {
                let (takes, leaves) = op::effect(opcode);
                for _ in 0..takes {
                    pop(slots)?;
                }
                slots.extend(std::iter::repeat_n(NOTHING, leaves));
            }
        }
        Some(false)
    }

    /// Stores what is on the stack in a local variable. `kind` is the type:
    /// int, long, float, double, reference.
    fn store(
        &mut self,
        slots: &mut Vec<Node>,
        locals: usize,
        kind: u8,
        index: usize,
    ) -> Option<bool> {
        let takes = if matches!(kind, 1 | 3) { 2 } else { 1 };
        if slots.len() < locals + takes || index + takes > locals {
            return None;
        }
        let value = slots[slots.len() - takes];
        slots.truncate(slots.len() - takes);
        slots[index] = value;
        slots[index + takes - 1] = value;
        Some(value != NOTHING)
    }

    fn call(&mut self, index: u16) -> Option<Rc<Call<'a>>> {
        if let Some(call) = self.calls.get(&index) {
            return Some(Rc::clone(call));
        }
        let member = self.class.pool.member(index)?;
        let call = Rc::new(self.describe(member));
        self.calls.insert(index, Rc::clone(&call));
        Some(call)
    }

    fn describe(&self, member: Member<'a>) -> Call<'a> {
        let Member { owner, name, desc } = member;
        // The array has all methods of Object, and gives itself when copied.
        let owner = if owner.starts_with('[') {
            "java/lang/Object"
        } else {
            owner
        };
        let does = if self.is_debug && owner.ends_with("/CallbackInfoReturnable") {
            // What a mixin adds to the lines of F3.
            Does::Known(match name {
                "getReturnValue" => Rule::Lines(uses::DEBUG),
                _ => Rule::Uses(&[uses::DEBUG]),
            })
        } else if let Some(rule) = uses::rule(owner, name, desc) {
            Does::Known(rule)
        } else if let Some(at) = self.program.method(member) {
            Does::Own(at)
        } else {
            let mut outside = Vec::new();
            if self.program.by_name.contains_key(owner) {
                self.program.ancestors(owner, |name| outside.push(name));
            }
            let mut rules = outside
                .iter()
                .filter_map(|owner| uses::rule(owner, name, desc));
            let rule = rules.next().or_else(|| uses::guess(name));
            rule.map_or(Does::Unknown, Does::Known)
        };
        Call {
            member,
            arguments: arguments(desc)
                .map(|desc| Argument {
                    desc,
                    is_text: is_text(desc),
                })
                .collect(),
            gives: gives(desc),
            does,
        }
    }

    /// What `call` does with `values` and what it is called `of`; what comes
    /// back.
    fn calls(&mut self, at: usize, call: &Call<'a>, of: Option<Node>, values: &[Node]) -> Node {
        let rule = match call.does {
            Does::Own(method) => {
                for (index, &value) in values.iter().enumerate() {
                    self.flow(value, method.parameter(index));
                }
                return method.gives;
            }
            Does::Unknown => {
                if values.iter().any(|&value| value != NOTHING) {
                    let node = self.made(at, 0);
                    self.found.outside.push((call.member, node));
                    for &value in values {
                        self.flow(value, node);
                    }
                }
                return NOTHING;
            }
            Does::Known(rule) => rule,
        };
        let is_new = call.member.name == "<init>";
        // What a static method is called on is what it gets first.
        let (this, rest, types) = match of {
            Some(this) => (this, values, &call.arguments[..]),
            None if values.is_empty() => (NOTHING, values, &call.arguments[..]),
            None => (values[0], &values[1..], &call.arguments[1..]),
        };
        match rule {
            Rule::Uses(uses) => {
                self.used(&call.arguments, values, uses);
                NOTHING
            }
            Rule::Component(uses) => {
                self.used(&call.arguments, values, uses);
                let node = if is_new { this } else { self.made(at, 0) };
                let said = call
                    .arguments
                    .iter()
                    .zip(values)
                    .filter(|(argument, _)| argument.is_text);
                // The text comes after the key it is there for.
                let text = said
                    .map(|(_, &value)| value)
                    .nth(usize::from(uses.first() == Some(&uses::READ)));
                self.part(node, at, text.unwrap_or(NOTHING));
                node
            }
            Rule::Append => {
                for (argument, &value) in types.iter().zip(rest) {
                    if argument.is_text {
                        self.meets(value, uses::SHOWN);
                    }
                    self.part(this, at, value);
                }
                this
            }
            Rule::Itself => this,
            Rule::Into => {
                if call.member.name.starts_with("add") {
                    self.lists.insert(this);
                }
                for (&value, argument) in rest.iter().zip(types) {
                    self.put(value, this);
                    self.part(
                        this,
                        at,
                        if is_reference(argument.desc) {
                            value
                        } else {
                            NOTHING
                        },
                    );
                }
                this
            }
            Rule::Put => {
                if let [keys @ .., value] = rest {
                    for &key in keys {
                        self.meets(key, uses::READ);
                        self.put(key, this);
                    }
                    self.put(*value, this);
                }
                this
            }
            Rule::Through => self.through(at, call, this, rest, types),
            Rule::Format => {
                let frame = match of {
                    Some(this) => this,
                    None => {
                        let mut texts = call
                            .arguments
                            .iter()
                            .zip(values)
                            .filter(|(argument, _)| argument.is_text);
                        texts.next().map_or(NOTHING, |(_, &value)| value)
                    }
                };
                self.meets(frame, uses::FORMAT);
                let node = self.made(at, 0);
                for &value in values.iter().chain(&of) {
                    self.flow(value, node);
                }
                node
            }
            Rule::Replace => {
                if let [sought, by @ ..] = rest {
                    self.meets(*sought, uses::COMPARED);
                    return self.join(at, 0, by.iter().copied().chain([this]));
                }
                this
            }
            Rule::Asks => {
                for &value in rest {
                    self.meets(value, uses::COMPARED);
                }
                NOTHING
            }
            Rule::Equals => {
                for &value in values.iter().chain(&of) {
                    self.meets(value, uses::COMPARED);
                }
                NOTHING
            }
            Rule::Runs => {
                for &value in rest {
                    self.put(value, this);
                }
                this
            }
            Rule::Lines(uses) => {
                let node = self.made(at, 0);
                self.meets(node + 1, uses);
                node
            }
            Rule::Cut(uses) => {
                let mut texts = 0;
                for (argument, &value) in call.arguments.iter().zip(values) {
                    if argument.desc == "[Ljava/lang/String;" {
                        self.lines(at, value);
                    } else if argument.is_text {
                        self.meets(value, *uses.get(texts).unwrap_or(&uses[uses.len() - 1]));
                        texts += 1;
                    }
                }
                NOTHING
            }
        }
    }

    /// An array is shown as one text in lines. Those that are written one
    /// behind the other are one row; a line that is made while the mod runs is
    /// one by itself.
    fn lines(&mut self, at: usize, array: Node) {
        let Some(lines) = self.arrays.get(&(array, self.block)).cloned() else {
            // Made elsewhere, where nobody knows how it is shown.
            self.meets(array, uses::SHOWN);
            return;
        };
        let written: Vec<Option<usize>> = lines
            .iter()
            .map(|&(_, line)| self.found.texts.iter().rposition(|&(node, _)| node == line))
            .collect();
        let said: Vec<Cow<'a, str>> = written
            .iter()
            .map(|text| text.map_or("\u{1}".into(), |text| self.found.texts[text].1.text.clone()))
            .collect();
        let whole = (lines.len() > 1).then(|| said.join("\n"));
        let mut from = 0;
        while from < lines.len() {
            let behind = said[from..].iter();
            let written_so = behind.take_while(|line| !line.contains('\u{1}')).count();
            let text = if written_so > 1 {
                let row = said[from..from + written_so].join("\n");
                let node = self.text(at, (from as u8).wrapping_add(1), row.into());
                self.meets(node, uses::SHOWN);
                self.found
                    .texts
                    .iter()
                    .rposition(|&(known, _)| known == node)
            } else {
                self.meets(lines[from].1, uses::SHOWN);
                written[from]
            };
            if let Some(text) = text {
                let text = &mut self.found.texts[text].1;
                if text.whole.is_none() && whole.as_deref() != Some(&*text.text) {
                    text.whole.clone_from(&whole);
                }
            }
            from += written_so.max(1);
        }
    }

    fn used(&mut self, arguments: &[Argument], values: &[Node], uses: &[Uses]) {
        let mut texts = 0;
        for (argument, &value) in arguments.iter().zip(values) {
            if !argument.is_text {
                continue;
            }
            if let Some(&uses) = uses.get(texts).or(uses.last()) {
                self.meets(value, uses);
            }
            texts += 1;
        }
    }

    /// Everything comes out again; a function gets the rest and what it makes
    /// of that comes out too.
    fn through(
        &mut self,
        at: usize,
        call: &Call<'a>,
        this: Node,
        rest: &[Node],
        types: &[Argument],
    ) -> Node {
        let mut out = Vec::with_capacity(rest.len() + 1);
        let mut functions = Vec::new();
        for (&value, argument) in rest.iter().zip(types) {
            if is_function(argument.desc) {
                functions.push(value);
            } else {
                out.push(value);
            }
        }
        out.push(this);
        for &function in &functions {
            for &value in &out {
                self.put(value, function);
            }
        }
        let is_mapped = [
            "map",
            "flatMap",
            "transform",
            "thenApply",
            "let",
            "also",
            "run",
        ]
        .iter()
        .any(|start| call.member.name.starts_with(start));
        if is_mapped && !functions.is_empty() {
            out.clear();
        }
        out.extend(functions);
        self.join(at, 0, out)
    }

    /// A call that is linked at run time: a joined text or a function.
    fn linked(
        &mut self,
        at: usize,
        link: u16,
        name: &'a str,
        desc: &'a str,
        values: &[Node],
    ) -> Node {
        let class = self.class;
        let Some(link) = class.links.get(usize::from(link)) else {
            return NOTHING;
        };
        let Some((by, _)) = class.pool.handle(link.method) else {
            return NOTHING;
        };
        match (by.owner, by.name) {
            ("java/lang/invoke/StringConcatFactory", "makeConcatWithConstants") => {
                let recipe = link.arg(0).and_then(|recipe| class.pool.text(recipe));
                let Some(recipe) = recipe else {
                    return NOTHING;
                };
                // `\2` stands for a constant given beside the recipe, which
                // only a text with one of these two characters in it needs.
                let node = if recipe.contains('\u{2}') || recipe.chars().all(|c| c == '\u{1}') {
                    self.made(at, 0)
                } else {
                    self.text(at, 0, recipe.clone())
                };
                for &value in values {
                    self.flow(value, node);
                }
                self.sentences(at, node, &recipe, desc, values);
                for (which, value) in (1..).zip(uses::values(class.name, &recipe)) {
                    let text = self.text(at, which, recipe.replace('\u{1}', value).into());
                    self.flow(text, node);
                }
                node
            }
            ("java/lang/invoke/StringConcatFactory", _) => self.join(at, 0, values.iter().copied()),
            ("java/lang/invoke/LambdaMetafactory", _) => {
                let Some((does, of_object)) =
                    link.arg(1).and_then(|handle| class.pool.handle(handle))
                else {
                    return NOTHING;
                };
                self.function(at, name, desc, does, of_object, values, link.arg(0))
            }
            _ => NOTHING,
        }
    }

    /// A lambda or a method somebody is given to call. What it has with it
    /// goes in first, then what it is called with.
    #[allow(clippy::too_many_arguments)]
    fn function(
        &mut self,
        at: usize,
        name: &'a str,
        desc: &'a str,
        does: Member<'a>,
        of_object: bool,
        with: &[Node],
        called: Option<u16>,
    ) -> Node {
        let node = self.made(at, 0);
        let call = self.describe(does);
        let parameters = call.arguments.len();
        let Does::Own(method) = call.does else {
            // Somebody else's: with it goes what is given to it later.
            let arguments = vec![node + 1; parameters];
            let given = match call.does {
                Does::Known(_) => self.calls(at, &call, of_object.then_some(node + 1), &arguments),
                _ => NOTHING,
            };
            self.flow(given, node);
            return node;
        };
        // An object it is called on is not a parameter.
        let with = if of_object && !with.is_empty() {
            &with[1..]
        } else {
            with
        };
        for (index, &value) in with.iter().enumerate().take(parameters) {
            self.flow(value, method.parameter(index));
        }
        for index in with.len()..parameters {
            self.found.edges.push((node + 1, method.parameter(index)));
        }
        self.flow(method.gives, node);
        // Called through an interface of the jar, which has nodes of its own.
        let interface = Member {
            owner: class_of(gives(desc)),
            name,
            desc: called.map_or("", |at| self.class.pool.method_type(at)),
        };
        if let Some(declared) = self.program.methods.get(&interface).copied() {
            for index in with.len()..parameters {
                self.flow(
                    declared.parameter(index - with.len()),
                    method.parameter(index),
                );
            }
            self.flow(method.gives, declared.gives);
        }
        node
    }

    /// The sentences in a joined text without a word of its own, for which the
    /// code chooses one: `(open ? "Greater than " : "From ") + least`. Where the
    /// value goes in another language only the whole says. The game mod looks
    /// for it when the mod joins the text, and takes the pieces if it isn't
    /// there.
    fn sentences(&mut self, at: usize, node: Node, recipe: &str, desc: &str, values: &[Node]) {
        if shape::has_word(recipe) || is_name(recipe) || recipe.contains('\u{2}') {
            return;
        }
        let mut sentences = vec![String::new()];
        let mut chosen = Vec::new();
        let mut parts = 0;
        let mut values = values.iter().zip(arguments(desc));
        for c in recipe.chars() {
            let mut texts = Vec::new();
            if c == '\u{1}' {
                let Some((&value, desc)) = values.next() else {
                    return;
                };
                texts = self.choices(value);
                let is_color = value == COLOR || is_color(desc);
                parts += usize::from(!texts.is_empty() || !is_color);
            }
            if texts.is_empty() {
                sentences.iter_mut().for_each(|sentence| sentence.push(c));
                continue;
            }
            if sentences.len() * texts.len() > MAX_SENTENCES {
                return;
            }
            sentences = sentences
                .iter()
                .flat_map(|sentence| texts.iter().map(move |text| (sentence, text)))
                .map(|(sentence, &text)| format!("{sentence}{}", self.found.texts[text].1.text))
                .collect();
            chosen.extend(texts);
        }
        // Alone behind a colour it is all there is to say.
        if chosen.is_empty() || parts < 2 {
            return;
        }
        for piece in chosen {
            let piece = &mut self.found.texts[piece].1;
            if piece.whole.is_none() {
                piece.whole = sentences
                    .iter()
                    .find(|sentence| sentence.contains(&*piece.text))
                    .cloned();
            }
        }
        for (which, sentence) in (1..).zip(sentences) {
            let text = self.text(at, which, sentence.into());
            self.flow(text, node);
        }
    }

    /// The texts of which the code chooses this one, by their places in
    /// `found`; none when it can be something else too.
    fn choices(&self, value: Node) -> Vec<usize> {
        let mut texts = Vec::new();
        let mut nodes = vec![value];
        let mut next = 0;
        while let Some(&node) = nodes.get(next) {
            next += 1;
            if let Some(chosen) = self.chosen.get(&node) {
                for node in chosen {
                    if !nodes.contains(node) {
                        nodes.push(*node);
                    }
                }
                continue;
            }
            let text = self
                .found
                .texts
                .iter()
                .rposition(|&(known, _)| known == node);
            match text {
                Some(text) if !self.found.texts[text].1.text.contains('\u{1}') => texts.push(text),
                _ => return Vec::new(),
            }
        }
        texts
    }

    /// `node` can be `value`.
    fn choose(&mut self, node: Node, value: Node) {
        let chosen = self.chosen.entry(node).or_default();
        if !chosen.contains(&value) {
            chosen.push(value);
        }
    }

    /// Remembers what was added to a builder or a component, for the whole it
    /// makes.
    fn part(&mut self, whole: Node, at: usize, value: Node) {
        if whole != NOTHING {
            let parts = self.parts.entry((whole, self.block)).or_default();
            if !parts.iter().any(|&(place, _)| place == at) {
                parts.push((at, value));
            }
        }
    }

    /// Tells the texts from `first` on what they are a part of.
    fn wholes(&mut self, first: usize) {
        for (&at, lines) in &self.arrays {
            self.lists.insert(at.0);
            self.parts.insert(at, lines.clone());
        }
        let index: HashMap<Node, usize> = (first..self.found.texts.len())
            .map(|at| (self.found.texts[at].0, at))
            .collect();
        let mut nested = HashSet::new();
        for (&(whole, block), parts) in &self.parts {
            nested.extend(
                parts
                    .iter()
                    .filter(|(_, part)| *part != whole && self.parts.contains_key(&(*part, block)))
                    .map(|(_, part)| (*part, block)),
            );
        }
        for &(whole, block) in self.parts.keys() {
            if nested.contains(&(whole, block)) {
                continue;
            }
            let mut text = String::new();
            let mut texts = Vec::new();
            self.say(whole, block, &index, &mut text, &mut texts, 8);
            // Words below each other are choices, and no sentence.
            let is_choice =
                self.lists.contains(&whole) && text.lines().all(|line| !line.trim().contains(' '));
            if !is_choice && texts.len() + text.matches('\u{1}').count() > 1 {
                for at in texts {
                    let known = &mut self.found.texts[at].1;
                    if known.text != text && known.whole.is_none() {
                        known.whole = Some(text.clone());
                    }
                }
            }
        }
    }

    fn say(
        &self,
        whole: Node,
        block: usize,
        index: &HashMap<Node, usize>,
        text: &mut String,
        texts: &mut Vec<usize>,
        deeper: usize,
    ) {
        const LONGEST: usize = 600;
        let Some(parts) = self.parts.get(&(whole, block)) else {
            return;
        };
        let is_list = self.lists.contains(&whole);
        for (_, part) in parts {
            let before = text.len();
            if before > LONGEST {
                return;
            }
            if is_list && before > 0 {
                text.push('\n');
            }
            if let Some(&at) = index.get(part) {
                text.push_str(&self.found.texts[at].1.text);
                texts.push(at);
            } else if deeper > 0 && *part != whole && self.parts.contains_key(&(*part, block)) {
                self.say(*part, block, index, text, texts, deeper - 1);
            } else if is_list || text.ends_with('\u{1}') {
                // A line that is made elsewhere tells nobody anything.
                text.truncate(before);
            } else {
                text.push('\u{1}');
            }
        }
    }
}

impl Blocks<'_> {
    /// The code goes on at `place` with `slots`.
    fn enter(&mut self, walk: &mut Walk, place: usize, slots: &[Node]) -> Option<()> {
        let block = *self.at.get(place)?;
        if block == NO_BLOCK {
            return None;
        }
        let block = block as usize;
        let Some(entry) = &mut self.entries[block] else {
            self.entries[block] = Some(Entry {
                slots: slots.to_vec(),
                joined: vec![false; slots.len()],
            });
            self.next.insert(block);
            return Some(());
        };
        if entry.slots.len() != slots.len() {
            return None;
        }
        let mut changed = false;
        for ((known, joined), &value) in entry.slots.iter_mut().zip(&mut entry.joined).zip(slots) {
            if value == *known || value == NOTHING {
                continue;
            }
            if *joined {
                walk.flow(value, *known);
                walk.choose(*known, value);
            } else if *known == NOTHING {
                *known = value;
                changed = true;
            } else {
                let node = walk.node();
                for value in [*known, value] {
                    walk.flow(value, node);
                    walk.choose(node, value);
                }
                *known = node;
                *joined = true;
                changed = true;
            }
        }
        if changed {
            self.next.insert(block);
        }
        Some(())
    }

    /// Something fails, and the code goes on at `place` with the local
    /// variables and what was thrown.
    fn fail(&mut self, walk: &mut Walk, place: usize, slots: &[Node]) {
        let mut thrown = slots[..self.locals].to_vec();
        thrown.push(NOTHING);
        let _ = self.enter(walk, place, &thrown);
    }
}

/// Whether a joined text looks like the name of something, `textures/\1.png`:
/// only small letters, digits and what is between them. The game mod has the
/// same rule and does not follow such a one.
fn is_name(recipe: &str) -> bool {
    recipe.chars().any(|c| c != '\u{1}')
        && recipe.chars().all(
            |c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/' | ':' | '#' | '\u{1}'),
        )
}

fn is_color(desc: &str) -> bool {
    matches!(
        desc.rsplit('/').next(),
        Some("ChatFormatting;" | "TextFormatting;" | "EnumChatFormatting;" | "class_124;")
    )
}

/// `dup` and its like, and `swap`.
fn shuffle(slots: &mut Vec<Node>, locals: usize, opcode: u8) -> Option<()> {
    // How many are copied, and how far below them the copies go.
    let (copied, under) = match opcode {
        op::DUP => (1, 0),
        op::DUP_X1 => (1, 1),
        op::DUP_X2 => (1, 2),
        op::DUP2 => (2, 0),
        op::DUP2_X1 => (2, 1),
        op::DUP2_X2 => (2, 2),
        _ => {
            let top = slots.len();
            if top < locals + 2 {
                return None;
            }
            slots.swap(top - 1, top - 2);
            return Some(());
        }
    };
    let top = slots.len();
    if top < locals + copied + under {
        return None;
    }
    slots.extend_from_within(top - copied..);
    slots[top - copied - under..].rotate_right(copied);
    Some(())
}

fn give(slots: &mut Vec<Node>, desc: &str, value: Node) {
    match places(desc) {
        0 => {}
        1 if is_reference(desc) => slots.push(value),
        places => slots.extend(std::iter::repeat_n(NOTHING, places)),
    }
}

/// The descriptor of what a method gives.
fn gives(desc: &str) -> &str {
    desc.rsplit(')').next().unwrap_or_default()
}

/// Whether a value of this type is a text or has some in it.
fn is_text(desc: &str) -> bool {
    match class_of(desc.trim_start_matches('[')) {
        "java/lang/String"
        | "java/lang/CharSequence"
        | "java/lang/Object"
        | "java/lang/Iterable" => true,
        class => {
            class.starts_with("java/util/")
                && !matches!(class, "java/util/Locale" | "java/util/UUID")
        }
    }
}

fn is_function(desc: &str) -> bool {
    let class = class_of(desc);
    class.starts_with("java/util/function/")
        || class.starts_with("kotlin/jvm/functions/")
        || class.starts_with("scala/Function")
        || matches!(
            class,
            "java/lang/Runnable"
                | "java/util/Comparator"
                | "java/util/concurrent/Callable"
                | "java/util/stream/Collector"
                | "com/google/common/base/Function"
                | "com/google/common/base/Supplier"
        )
}
