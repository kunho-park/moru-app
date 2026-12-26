//! Resolve only documented KubeJS receiver types. A matching method or local
//! name (e.g. `event`, `player`, `text`) alone is never evidence.

use std::collections::HashMap;
use tree_sitter::{Node, Tree, TreeCursor};

use super::MAX_SCRIPT_DEPTH;

pub(super) fn walk<'tree>(
    tree: &'tree Tree,
    see_template_code: bool,
    mut visit: impl FnMut(Node<'tree>),
) -> Result<(), String> {
    let mut cursor = tree.walk();
    loop {
        if cursor.depth() > MAX_SCRIPT_DEPTH {
            return Err("KubeJS syntax nesting exceeds 512 levels".into());
        }
        let node = cursor.node();
        if node.is_named() {
            visit(node);
        }
        // Only the binding pass looks inside templates, to account for writes
        // to bindings. The candidate pass never exports text inside them.
        if node.kind() != "string"
            && (see_template_code || node.kind() != "template_string")
            && cursor.goto_first_child()
        {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(());
            }
        }
    }
}

pub(super) fn named<'tree>(
    node: Node<'tree>,
    cursor: &mut TreeCursor<'tree>,
) -> impl Iterator<Item = Node<'tree>> {
    cursor.reset(node);
    let mut available = cursor.goto_first_child();
    std::iter::from_fn(move || {
        if !available {
            return None;
        }
        let child = cursor.node();
        available = cursor.goto_next_sibling();
        Some(child)
    })
    .filter(|child| child.is_named() && child.kind() != "comment")
}

pub(super) fn unwrap(mut node: Node<'_>) -> Node<'_> {
    while matches!(
        node.kind(),
        "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression"
    ) {
        let mut cursor = node.walk();
        let Some(child) = named(node, &mut cursor).next() else {
            break;
        };
        node = child;
    }
    node
}

pub(super) fn string_key<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    let body = &source[super::body_range(node)];
    (!body.contains('\\')).then_some(body)
}

pub(super) fn property_key<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    if node.kind() == "property_identifier" {
        let key = &source[node.byte_range()];
        (!key.contains('\\')).then_some(key)
    } else {
        string_key(node, source)
    }
}

pub(super) fn member<'tree, 'a>(
    node: Node<'tree>,
    source: &'a str,
) -> Option<(Node<'tree>, &'a str)> {
    if node.kind() != "member_expression" {
        return None;
    }
    let key = node.child_by_field_name("property")?;
    (key.kind() == "property_identifier").then_some((
        node.child_by_field_name("object")?,
        &source[key.byte_range()],
    ))
}

#[derive(Clone, Copy)]
pub(super) struct Call<'tree> {
    pub function: Node<'tree>,
    pub arguments: Node<'tree>,
}

impl<'tree> Call<'tree> {
    pub(super) fn new(node: Node<'tree>) -> Option<Self> {
        if node.kind() != "call_expression" {
            return None;
        }
        let arguments = node.child_by_field_name("arguments")?;
        (arguments.kind() == "arguments").then_some(Self {
            function: node.child_by_field_name("function")?,
            arguments,
        })
    }

    pub(super) fn args<const N: usize>(self) -> Option<[Node<'tree>; N]> {
        let mut cursor = self.arguments.walk();
        let mut args = named(self.arguments, &mut cursor);
        let mut result = [self.arguments; N];
        for arg in &mut result {
            *arg = args.next()?;
        }
        args.next().is_none().then_some(result)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Value {
    Unknown,
    Registry(ItemRegistry),
    Builder(ItemRegistry),
    /// A builder behind a method that isn't in [`builder_method`].
    BuilderOn(ItemRegistry),
    Tooltip,
    ModifyTooltips,
    DynamicTooltips,
    TooltipList,
    TooltipActions,
    Jei,
    LegacyJei,
    RecipeViewer,
    PlayerEvent,
    Interaction,
    DecorateChat,
    ServerEvent,
    ScheduledServer,
    MainMenuEvent,
    MainMenu,
    MenuWidget,
    Player,
    Server,
    Stack,
    Notification,
    Minecraft,
    Gui,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemRegistry {
    Item,
    Block,
    Fluid,
    Menu,
}

#[derive(Clone, Copy)]
enum Origin<'tree> {
    Unknown,
    Const(Node<'tree>),
    Parameter(Node<'tree>, usize),
}

#[derive(Clone, Copy)]
struct Binding<'tree, 'a> {
    origin: Origin<'tree>,
    property: Option<&'a str>,
}

impl<'tree> Binding<'tree, '_> {
    const UNKNOWN: Self = Self {
        origin: Origin::Unknown,
        property: None,
    };

    fn from(origin: Origin<'tree>) -> Self {
        Self {
            origin,
            property: None,
        }
    }
}

type BindingKey<'a> = (usize, &'a str);

pub(super) struct Context<'tree, 'a> {
    pub source: &'a str,
    bindings: HashMap<BindingKey<'a>, Binding<'tree, 'a>>,
}

impl<'tree, 'a> Context<'tree, 'a> {
    pub(super) fn new(tree: &'tree Tree, source: &'a str) -> Result<Self, String> {
        let mut this = Self {
            source,
            bindings: HashMap::new(),
        };
        let mut writes = Vec::new();
        walk(tree, true, |node| match node.kind() {
            "variable_declarator" => {
                let Some(decl) = node.parent() else {
                    return;
                };
                let Some(pattern) = node.child_by_field_name("name") else {
                    return;
                };
                let scope = decl.ancestors().find(|scope| {
                    if decl.kind() == "variable_declaration" {
                        is_function_scope(*scope)
                    } else {
                        is_scope(*scope)
                    }
                });
                let origin = if decl
                    .child_by_field_name("kind")
                    .is_some_and(|kind| kind.kind() == "const")
                {
                    node.child_by_field_name("value")
                        .map_or(Origin::Unknown, Origin::Const)
                } else {
                    Origin::Unknown
                };
                if let Some(scope) = scope {
                    this.bind(scope, pattern, Binding::from(origin));
                }
            }
            "catch_clause" => {
                if let Some(pattern) = node.child_by_field_name("parameter") {
                    this.bind(node, pattern, Binding::UNKNOWN);
                }
            }
            "for_in_statement" => {
                if let Some(kind) = node.child_by_field_name("kind") {
                    let scope = if kind.kind() == "var" {
                        node.ancestors().find(|scope| is_function_scope(*scope))
                    } else {
                        Some(node)
                    };
                    if let (Some(scope), Some(pattern)) = (scope, node.child_by_field_name("left"))
                    {
                        this.bind(scope, pattern, Binding::UNKNOWN);
                    }
                } else if let Some(target) = node.child_by_field_name("left") {
                    writes.push(target);
                }
            }
            "assignment_expression" | "augmented_assignment_expression" => {
                if let Some(target) = node.child_by_field_name("left").map(unwrap)
                    && matches!(
                        target.kind(),
                        "identifier" | "object_pattern" | "array_pattern"
                    )
                {
                    writes.push(target);
                }
            }
            "update_expression" => {
                if let Some(target) = node.child_by_field_name("argument").map(unwrap)
                    && target.kind() == "identifier"
                {
                    writes.push(target);
                }
            }
            "class" | "class_declaration" | "enum_declaration" => {
                if let Some(name) = node.child_by_field_name("name") {
                    let scope = if node.kind() == "class" {
                        Some(node)
                    } else {
                        node.ancestors().find(|scope| is_scope(*scope))
                    };
                    if let Some(scope) = scope {
                        this.bind(scope, name, Binding::UNKNOWN);
                    }
                }
            }
            "import_specifier" | "namespace_import" | "import_clause" => {
                let local = if node.kind() == "import_specifier" {
                    node.child_by_field_name("alias")
                        .or_else(|| node.child_by_field_name("name"))
                } else {
                    node.named_child(0)
                        .filter(|name| name.kind() == "identifier")
                };
                if let (Some(local), Some(scope)) =
                    (local, node.ancestors().find(|scope| is_scope(*scope)))
                {
                    this.bind(scope, local, Binding::UNKNOWN);
                }
            }
            kind if is_function(kind) => {
                if let Some(name) = node.child_by_field_name("name") {
                    let scope = if matches!(
                        kind,
                        "function_declaration" | "generator_function_declaration"
                    ) {
                        node.ancestors().find(|scope| is_scope(*scope))
                    } else if kind == "method_definition" {
                        None // A method name does not bind a local variable.
                    } else {
                        Some(node)
                    };
                    if let Some(scope) = scope {
                        this.bind(scope, name, Binding::UNKNOWN);
                    }
                }
                if let Some(param) = node.child_by_field_name("parameter") {
                    this.bind(node, param, Binding::from(Origin::Parameter(node, 0)));
                }
                if let Some(params) = node.child_by_field_name("parameters") {
                    let mut cursor = params.walk();
                    for (index, param) in named(params, &mut cursor).enumerate() {
                        this.bind(node, param, Binding::from(Origin::Parameter(node, index)));
                    }
                }
            }
            _ => {}
        })?;
        // A reassigned parameter cannot prove a receiver. This also prevents
        // an assignment to an otherwise-unbound API name from faking it.
        for target in writes {
            Self::names(
                source,
                target,
                Binding::UNKNOWN,
                MAX_SCRIPT_DEPTH,
                &mut |name, binding| {
                    let key = this
                        .find(name, target)
                        .map_or((tree.root_node().id(), name), |(key, _)| key);
                    this.bindings.insert(key, binding);
                },
            );
        }
        Ok(this)
    }

    fn names(
        source: &'a str,
        pattern: Node<'tree>,
        binding: Binding<'tree, 'a>,
        budget: u32,
        emit: &mut impl FnMut(&'a str, Binding<'tree, 'a>),
    ) {
        // `walk` reports over-deep scripts; this recursion can start at a
        // declaration before the cursor reaches the end of its pattern.
        let Some(next) = budget.checked_sub(1) else {
            return;
        };
        match pattern.kind() {
            "identifier" | "type_identifier" => emit(&source[pattern.byte_range()], binding),
            "required_parameter" | "optional_parameter" => {
                if let Some(name) = pattern
                    .child_by_field_name("pattern")
                    .or_else(|| pattern.child_by_field_name("name"))
                {
                    let binding = if pattern.child_by_field_name("value").is_none() {
                        binding
                    } else {
                        Binding::UNKNOWN
                    };
                    Self::names(source, name, binding, next, emit);
                }
            }
            "object_pattern" => {
                let mut cursor = pattern.walk();
                for part in named(pattern, &mut cursor) {
                    let (name, key) = match part.kind() {
                        "shorthand_property_identifier_pattern" => {
                            (part, Some(&source[part.byte_range()]))
                        }
                        "pair_pattern" => {
                            let Some(value) = part.child_by_field_name("value") else {
                                continue;
                            };
                            (
                                value,
                                part.child_by_field_name("key")
                                    .and_then(|key| property_key(key, source)),
                            )
                        }
                        _ => (part, None),
                    };
                    let binding = if binding.property.is_none() {
                        key.map_or(Binding::UNKNOWN, |property| Binding {
                            property: Some(property),
                            ..binding
                        })
                    } else {
                        Binding::UNKNOWN
                    };
                    if name.kind() == "shorthand_property_identifier_pattern" {
                        emit(&source[name.byte_range()], binding);
                    } else {
                        Self::names(source, name, binding, next, emit);
                    }
                }
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                if let Some(name) = pattern.child_by_field_name("left") {
                    if name.kind() == "shorthand_property_identifier_pattern" {
                        emit(&source[name.byte_range()], Binding::UNKNOWN);
                    } else {
                        Self::names(source, name, Binding::UNKNOWN, next, emit);
                    }
                }
            }
            "array_pattern" | "rest_pattern" => {
                let mut cursor = pattern.walk();
                for part in named(pattern, &mut cursor) {
                    Self::names(source, part, Binding::UNKNOWN, next, emit);
                }
            }
            _ => {}
        }
    }

    fn bind(&mut self, scope: Node<'tree>, pattern: Node<'tree>, binding: Binding<'tree, 'a>) {
        Self::names(
            self.source,
            pattern,
            binding,
            MAX_SCRIPT_DEPTH,
            &mut |name, value| {
                self.bindings
                    .entry((scope.id(), name))
                    .and_modify(|current| *current = Binding::UNKNOWN)
                    .or_insert(value);
            },
        );
    }

    fn find(
        &self,
        name: &'a str,
        node: Node<'tree>,
    ) -> Option<(BindingKey<'a>, Binding<'tree, 'a>)> {
        for scope in node.ancestors() {
            let key = (scope.id(), name);
            if scope.kind() == "with_statement" {
                return Some((key, Binding::UNKNOWN));
            }
            if is_scope(scope)
                && let Some(&binding) = self.bindings.get(&key)
            {
                return Some((key, binding));
            }
        }
        None
    }

    pub(super) fn global(&self, node: Node<'tree>) -> Option<&'a str> {
        let node = unwrap(node);
        if node.kind() != "identifier" {
            return None;
        }
        let name = &self.source[node.byte_range()];
        // Check spelling before looking up an uninteresting identifier's scope.
        if !matches!(
            name,
            "Text"
                | "Component"
                | "Item"
                | "Client"
                | "Minecraft"
                | "MenuScreens"
                | "onEvent"
                | "StartupEvents"
                | "ServerEvents"
                | "ItemEvents"
                | "BlockEvents"
                | "PlayerEvents"
                | "JEIEvents"
                | "RecipeViewerEvents"
        ) || self.find(name, node).is_some()
        {
            return None;
        }
        Some(name)
    }

    pub(super) fn receiver(&self, node: Node<'tree>) -> Value {
        self.value(node, 64)
    }

    fn value(&self, node: Node<'tree>, budget: u8) -> Value {
        let Some(next) = budget.checked_sub(1) else {
            return Value::Unknown;
        };
        let node = unwrap(node);
        match node.kind() {
            "identifier" => {
                let name = &self.source[node.byte_range()];
                let Some((_, binding)) = self.find(name, node) else {
                    return Value::Unknown;
                };
                let value = match binding.origin {
                    Origin::Const(init) if init.end_byte() <= node.start_byte() => {
                        self.value(init, next)
                    }
                    Origin::Parameter(function, index) => self.parameter(function, index, next),
                    _ => Value::Unknown,
                };
                binding.property.map_or(value, |name| property(value, name))
            }
            "member_expression" => {
                let Some((object, name)) = member(node, self.source) else {
                    return Value::Unknown;
                };
                match (self.global(object), name) {
                    (Some("Client"), "player") => Value::Player,
                    (Some("Minecraft"), "instance") => Value::Minecraft,
                    _ => property(self.value(object, next), name),
                }
            }
            "call_expression" => {
                let Some(call) = Call::new(node) else {
                    return Value::Unknown;
                };
                let Some((object, method)) = member(call.function, self.source) else {
                    return Value::Unknown;
                };
                if self.global(object) == Some("Item") && method == "of" {
                    return Value::Stack;
                }
                let receiver = self.value(object, next);
                match (receiver, method) {
                    (Value::Registry(kind), "create")
                        if call.args::<1>().is_some() || call.args::<2>().is_some() =>
                    {
                        Value::Builder(kind)
                    }
                    (Value::Builder(kind), method) if builder_method(kind, method) => receiver,
                    (Value::Builder(kind) | Value::BuilderOn(kind), method)
                        if kind != ItemRegistry::Menu && !ends_builder(method) =>
                    {
                        Value::BuilderOn(kind)
                    }
                    (
                        Value::Stack,
                        "copy" | "withCount" | "withNBT" | "withName" | "withCustomName"
                        | "withLore" | "setHoverName" | "enchant",
                    ) => Value::Stack,
                    (
                        Value::Player,
                        "getMainHandItem" | "getOffhandItem" | "getItemInHand" | "getMouseItem",
                    ) => Value::Stack,
                    (Value::Interaction | Value::DynamicTooltips, "getItem") => Value::Stack,
                    (
                        Value::PlayerEvent | Value::Interaction | Value::DecorateChat,
                        "getPlayer",
                    ) => Value::Player,
                    (
                        Value::PlayerEvent
                        | Value::Interaction
                        | Value::DecorateChat
                        | Value::ServerEvent
                        | Value::Player,
                        "getServer",
                    ) => Value::Server,
                    _ => Value::Unknown,
                }
            }
            _ => Value::Unknown,
        }
    }

    fn parameter(&self, function: Node<'tree>, index: usize, budget: u8) -> Value {
        let mut callback = function;
        while let Some(parent) = callback.parent().filter(|parent| {
            matches!(
                parent.kind(),
                "parenthesized_expression"
                    | "as_expression"
                    | "satisfies_expression"
                    | "non_null_expression"
            )
        }) {
            callback = parent;
        }
        let Some(args) = callback.parent().filter(|node| node.kind() == "arguments") else {
            return Value::Unknown;
        };
        let Some(call) = args.parent().and_then(Call::new) else {
            return Value::Unknown;
        };
        let [one, two, three] = if call.args::<1>() == Some([callback]) {
            [true, false, false]
        } else if call.args::<2>().is_some_and(|[_, last]| last == callback) {
            [false, true, false]
        } else if call
            .args::<3>()
            .is_some_and(|[_, _, last]| last == callback)
        {
            [false, false, true]
        } else {
            return Value::Unknown;
        };
        if self.global(call.function) == Some("onEvent")
            && index == 0
            && let Some([name, _]) = call.args::<2>()
        {
            return match string_key(name, self.source) {
                Some("item.registry") => Value::Registry(ItemRegistry::Item),
                Some("block.registry") => Value::Registry(ItemRegistry::Block),
                Some("fluid.registry") => Value::Registry(ItemRegistry::Fluid),
                Some("item.tooltip") => Value::Tooltip,
                Some("jei.information") => Value::LegacyJei,
                Some("ui.main_menu") => Value::MainMenuEvent,
                Some(
                    "player.chat" | "player.logged_in" | "player.logged_out" | "player.respawned"
                    | "player.tick" | "command.custom",
                ) => Value::PlayerEvent,
                Some(
                    "item.right_click"
                    | "item.entity_interact"
                    | "block.right_click"
                    | "block.left_click",
                ) => Value::Interaction,
                Some("server.load" | "server.tick" | "server.unload") => Value::ServerEvent,
                _ => Value::Unknown,
            };
        }
        let Some((object, method)) = member(call.function, self.source) else {
            return Value::Unknown;
        };
        if index == 0 {
            let event = match (self.global(object), method) {
                // https://kubejs.com/wiki/tutorials/item-registry and /addons/screenjs
                (Some("StartupEvents"), "registry") if two => {
                    return match call
                        .args::<2>()
                        .and_then(|[name, _]| string_key(name, self.source))
                    {
                        Some("item" | "minecraft:item") => Value::Registry(ItemRegistry::Item),
                        Some("block" | "minecraft:block") => Value::Registry(ItemRegistry::Block),
                        Some("fluid" | "minecraft:fluid") => Value::Registry(ItemRegistry::Fluid),
                        Some("menu" | "minecraft:menu") => Value::Registry(ItemRegistry::Menu),
                        _ => Value::Unknown,
                    };
                }
                // https://kubejs.com/wiki/tutorials/tooltips and /events/ItemEvents/modifyTooltips
                (Some("ItemEvents"), "tooltip") if one => Value::Tooltip,
                (Some("ItemEvents"), "modifyTooltips") if one => Value::ModifyTooltips,
                (Some("ItemEvents"), "dynamicTooltips") if two => Value::DynamicTooltips,
                (Some("JEIEvents"), "information") if one => Value::Jei,
                (Some("RecipeViewerEvents"), "addInformation")
                    if two
                        && call.args::<2>().is_some_and(|[kind, _]| {
                            matches!(string_key(kind, self.source), Some("item" | "fluid"))
                        }) =>
                {
                    Value::RecipeViewer
                }
                (Some("PlayerEvents"), "decorateChat") if one => Value::DecorateChat,
                (
                    Some("PlayerEvents"),
                    "loggedIn" | "loggedOut" | "respawned" | "tick" | "chat" | "advancement"
                    | "inventoryChanged" | "inventoryOpened" | "inventoryClosed",
                ) if one || two => Value::PlayerEvent,
                (
                    Some("ItemEvents"),
                    "rightClicked" | "firstRightClicked" | "firstLeftClicked" | "crafted"
                    | "foodEaten" | "entityInteracted" | "canPickUp" | "pickedUp" | "dropped",
                )
                | (Some("BlockEvents"), "rightClicked" | "leftClicked")
                    if one || two =>
                {
                    Value::Interaction
                }
                (Some("ServerEvents"), "basicCommand" | "customCommand") if two => {
                    Value::PlayerEvent
                }
                (Some("ServerEvents"), "loaded" | "unloaded" | "tick") if one => Value::ServerEvent,
                _ => Value::Unknown,
            };
            if event != Value::Unknown {
                return event;
            }
        }
        match (self.value(object, budget), method, index) {
            (Value::Tooltip, "addAdvanced", 0 | 2) if two => {
                if index == 0 {
                    Value::Stack
                } else {
                    Value::TooltipList
                }
            }
            (Value::Tooltip, "addAdvancedToAll", 0 | 2) if one => {
                if index == 0 {
                    Value::Stack
                } else {
                    Value::TooltipList
                }
            }
            (Value::ModifyTooltips, "modify", 0) if two || three => Value::TooltipActions,
            (Value::ModifyTooltips, "modifyAll", 0) if one || two => Value::TooltipActions,
            (Value::MainMenuEvent, "replace", 0) if one => Value::MainMenu,
            (Value::MainMenu, "button" | "label", 0) if one => Value::MenuWidget,
            (Value::Builder(ItemRegistry::Menu), "loop", 0) if one => {
                Value::Builder(ItemRegistry::Menu)
            }
            (Value::Builder(ItemRegistry::Menu), "slotChanged", 2) if one => Value::Player,
            (Value::Builder(ItemRegistry::Menu), "quickMoveFunc" | "validityFunc", 0) if one => {
                Value::Player
            }
            (Value::Builder(ItemRegistry::Item), "use", 1) if one => Value::Player,
            (Value::Player, "notify", 0) if one => Value::Notification,
            // The server is used as callback data in the official chat example.
            (Value::Server, "scheduleInTicks", 0)
                if three
                    && call
                        .args::<3>()
                        .is_some_and(|[_, data, _]| self.value(data, budget) == Value::Server) =>
            {
                Value::ScheduledServer
            }
            _ => Value::Unknown,
        }
    }
}

fn property(receiver: Value, name: &str) -> Value {
    match (receiver, name) {
        (Value::PlayerEvent | Value::Interaction | Value::DecorateChat, "player") => Value::Player,
        (
            Value::PlayerEvent
            | Value::Interaction
            | Value::DecorateChat
            | Value::ServerEvent
            | Value::Player,
            "server",
        )
        | (Value::ScheduledServer, "data") => Value::Server,
        (Value::Interaction | Value::DynamicTooltips, "item")
        | (Value::Player, "mainHandItem" | "offhandItem" | "mouseItem") => Value::Stack,
        (Value::DynamicTooltips, "lines") => Value::TooltipList,
        (Value::Minecraft, "gui") => Value::Gui,
        _ => Value::Unknown,
    }
}

/// What a builder is made into. All its other methods give it back.
fn ends_builder(method: &str) -> bool {
    matches!(method, "build" | "get" | "createObject")
}

fn builder_method(kind: ItemRegistry, method: &str) -> bool {
    // These are fluent setters, not arbitrary calls on the builder. Accessors
    // such as build()/get() do not preserve its type.
    if kind != ItemRegistry::Menu
        && matches!(
            method,
            "displayName" | "formattedDisplayName" | "translationKey" | "tag"
        )
    {
        return true;
    }
    match kind {
        ItemRegistry::Item => matches!(
            method,
            "tooltip"
                | "texture"
                | "textureJson"
                | "modelJson"
                | "parentModel"
                | "color"
                | "maxStackSize"
                | "unstackable"
                | "glow"
                | "maxDamage"
                | "burnTime"
                | "fireResistant"
                | "rarity"
                | "tier"
                | "food"
                | "use"
                | "useAnimation"
                | "useDuration"
                | "group"
                | "containerItem"
        ),
        ItemRegistry::Block => matches!(
            method,
            "texture"
                | "hardness"
                | "resistance"
                | "lightLevel"
                | "soundType"
                | "renderType"
                | "opaque"
                | "noCollision"
                | "requiresTool"
                | "tagBlock"
                | "tagItem"
        ),
        ItemRegistry::Fluid => matches!(method, "type" | "tint"),
        ItemRegistry::Menu => matches!(
            method,
            "button"
                | "addSlot"
                | "addOutputSlot"
                | "addItemHandler"
                | "loop"
                | "inputSlotIndices"
                | "tintColor"
                | "drawable"
                | "progressDrawable"
                | "fluidDrawable"
                | "customDrawable"
                | "backroundTexture"
                | "backgroundTexture"
                | "quickMoveFunc"
                | "slotChanged"
                | "validityFunc"
                | "disablePlayerInventory"
                | "playerInventoryY"
                | "setBlockEntity"
                | "setBlock"
                | "setEntity"
        ),
    }
}

fn is_function(kind: &str) -> bool {
    matches!(
        kind,
        "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

fn is_function_scope(node: Node<'_>) -> bool {
    node.kind() == "program" || is_function(node.kind())
}

fn is_scope(node: Node<'_>) -> bool {
    is_function_scope(node)
        || matches!(
            node.kind(),
            "statement_block"
                | "switch_body"
                | "for_statement"
                | "for_in_statement"
                | "catch_clause"
                | "class"
        )
}

trait Ancestors<'tree> {
    fn ancestors(self) -> impl Iterator<Item = Node<'tree>>;
}

impl<'tree> Ancestors<'tree> for Node<'tree> {
    fn ancestors(self) -> impl Iterator<Item = Node<'tree>> {
        std::iter::successors(self.parent(), Node::parent)
    }
}
