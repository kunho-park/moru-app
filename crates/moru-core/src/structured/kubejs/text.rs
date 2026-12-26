use tree_sitter::{Node, Tree};

use super::body_range;
use super::context::{
    Call, Context, ItemRegistry, Value, member, named, property_key, string_key, unwrap, walk,
};

#[derive(Clone, Copy)]
pub(super) enum Field {
    DisplayName,
    DisplayNameComponent,
    ItemName,
    Tooltip,
    ViewerInfo,
    Chat,
    Status,
    Notification,
    MenuLabel,
    MenuTitle,
    HudText,
}

impl Field {
    pub(super) const COUNT: usize = Self::HudText as usize + 1;

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::DisplayName => "display_name",
            Self::DisplayNameComponent => "display_name_component",
            Self::ItemName => "item_name",
            Self::Tooltip => "tooltip",
            Self::ViewerInfo => "viewer_info",
            Self::Chat => "chat",
            Self::Status => "status",
            Self::Notification => "notification",
            Self::MenuLabel => "menu_label",
            Self::MenuTitle => "menu_title",
            Self::HudText => "hud_text",
        }
    }

    pub(super) fn review_name(self) -> &'static str {
        match self {
            Self::DisplayNameComponent => Self::DisplayName.key(),
            _ => self.key(),
        }
    }
}

pub(super) struct Candidate<'tree> {
    pub node: Node<'tree>,
    pub field: Field,
    pub review: Option<&'static str>,
}

impl Candidate<'_> {
    pub(super) fn has_slot(&self) -> bool {
        // Legacy direct .displayName(`...`) calls count toward the stable
        // ordinal even when interpolation makes the text manual-only.
        self.review.is_none() || matches!(self.field, Field::DisplayName)
    }
}

pub(super) fn candidates<'tree>(
    tree: &'tree Tree,
    source: &str,
) -> Result<Vec<Candidate<'tree>>, String> {
    let mut collector = Collector {
        ctx: Context::new(tree, source)?,
        found: Vec::new(),
    };
    walk(tree, false, |node| {
        if let Some(call) = Call::new(node) {
            collector.call(call);
        } else if node.kind() == "assignment_expression" {
            collector.assignment(node);
        }
    })?;
    // For example, a call in a compound argument can have a later text slot
    // than a literal in the first argument of the outer call.
    collector.found.sort_unstable_by_key(|site| {
        (
            site.node.start_byte(),
            std::cmp::Reverse(site.node.end_byte()),
            site.field as usize,
        )
    });
    let mut opaque_until = 0;
    collector.found.retain(|site| {
        if site.node.start_byte() < opaque_until {
            return false;
        }
        if site.review.is_some() {
            opaque_until = site.node.end_byte();
        }
        true
    });
    Ok(collector.found)
}

struct Collector<'tree, 'a> {
    ctx: Context<'tree, 'a>,
    found: Vec<Candidate<'tree>>,
}

impl<'tree> Collector<'tree, '_> {
    fn call(&mut self, call: Call<'tree>) {
        let Some((object, method)) = member(call.function, self.ctx.source) else {
            return;
        };
        if !matches!(
            method,
            "create"
                | "displayName"
                | "formattedDisplayName"
                | "tooltip"
                | "withName"
                | "setHoverName"
                | "withCustomName"
                | "setCustomName"
                | "setItemName"
                | "withLore"
                | "setLore"
                | "add"
                | "addToAll"
                | "insert"
                | "set"
                | "addAll"
                | "addItem"
                | "addFluid"
                | "addForType"
                | "tell"
                | "sendSystemMessage"
                | "setMessage"
                | "setStatusMessage"
                | "setTitle"
                | "setSubtitle"
                | "displayClientMessage"
                | "setOverlayMessage"
                | "notify"
                | "button"
                | "paint"
        ) {
            return;
        }
        if method == "create"
            && self.ctx.global(object) == Some("MenuScreens")
            && let Some([_, minecraft, _, title]) = call.args::<4>()
            && self.ctx.receiver(minecraft) == Value::Minecraft
        {
            // https://kubejs.com/wiki/addons/screenjs#custom-key-binds
            self.text(Field::MenuTitle, title);
            return;
        }
        let receiver = self.ctx.receiver(object);
        match (receiver, method) {
            (
                Value::Builder(ItemRegistry::Item | ItemRegistry::Block | ItemRegistry::Fluid),
                "displayName" | "formattedDisplayName",
            ) => {
                if let Some([arg]) = call.args::<1>() {
                    let field = if method == "displayName"
                        && legacy_display_name_arg(call, arg, self.ctx.source)
                    {
                        Field::DisplayName
                    } else {
                        Field::DisplayNameComponent
                    };
                    self.text(field, arg);
                }
            }
            // Not among the numbers of the plain names, which finished
            // translations know their lines by.
            (Value::BuilderOn(_), "displayName" | "formattedDisplayName") => {
                self.single(Field::DisplayNameComponent, call);
            }
            (
                Value::Builder(ItemRegistry::Item) | Value::BuilderOn(ItemRegistry::Item),
                "tooltip",
            ) => self.single(Field::Tooltip, call),
            // KubeJS 2001 ItemStackKJS; KubeJS 7.2+ /concepts/item-stack.
            (
                Value::Stack,
                "withName" | "setHoverName" | "withCustomName" | "setCustomName" | "setItemName",
            ) => self.single(Field::ItemName, call),
            (Value::Stack, "withLore" | "setLore") => {
                if let Some([arg]) = call.args::<1>() {
                    self.lines(Field::Tooltip, arg);
                } else if let Some([lines, styled_lines]) = call.args::<2>() {
                    self.lines(Field::Tooltip, lines);
                    self.lines(Field::Tooltip, styled_lines);
                }
            }
            (Value::Stack, "set") => {
                // 1.21+ DataComponentAccessor.set(DataComponentType, Object)
                // accepts a literal registry ID. Other component IDs are data.
                if let Some([kind, text]) = call.args::<2>() {
                    match string_key(unwrap(kind), self.ctx.source) {
                        Some(
                            "custom_name"
                            | "minecraft:custom_name"
                            | "item_name"
                            | "minecraft:item_name",
                        ) => self.text(Field::ItemName, text),
                        Some("lore" | "minecraft:lore") => self.lines(Field::Tooltip, text),
                        _ => {}
                    }
                }
            }
            // https://kubejs.com/wiki/tutorials/tooltips, /events/ItemEvents/modifyTooltips and /addons/jei
            (Value::Tooltip, "add") => {
                if let Some([_, arg]) = call.args::<2>() {
                    self.lines(Field::Tooltip, arg);
                }
            }
            (Value::Tooltip, "addToAll")
            | (Value::DynamicTooltips | Value::TooltipActions, "add") => {
                if let Some([arg]) = call.args::<1>() {
                    self.lines(Field::Tooltip, arg);
                }
            }
            (Value::ModifyTooltips, "add") => {
                let arg = call
                    .args::<2>()
                    .map(|[_, arg]| arg)
                    .or_else(|| call.args::<3>().map(|[_, _, arg]| arg));
                if let Some(arg) = arg {
                    self.lines(Field::Tooltip, arg);
                }
            }
            (Value::TooltipActions, "insert") => {
                if let Some([_, arg]) = call.args::<2>() {
                    self.lines(Field::Tooltip, arg);
                }
            }
            (Value::TooltipList, "add" | "set") => {
                // In an addAdvanced callback this is a Java List<Object>;
                // the index (if any) is never visible text.
                let arg = call.args::<2>().map(|[_, arg]| arg).or_else(|| {
                    if method == "add" {
                        call.args::<1>().map(|[arg]| arg)
                    } else {
                        None
                    }
                });
                if let Some(arg) = arg {
                    self.text(Field::Tooltip, arg);
                }
            }
            (Value::TooltipList, "addAll") => {
                let arg = call
                    .args::<1>()
                    .map(|[arg]| arg)
                    .or_else(|| call.args::<2>().map(|[_, arg]| arg));
                if let Some(arg) = arg {
                    self.lines(Field::Tooltip, arg);
                }
            }
            (Value::Jei, "addItem" | "addFluid")
            | (Value::LegacyJei | Value::RecipeViewer, "add") => {
                if let Some([_, arg]) = call.args::<2>() {
                    self.lines(Field::ViewerInfo, arg);
                }
            }
            (Value::Jei, "addForType") => {
                if let Some([_, _, arg]) = call.args::<3>() {
                    self.lines(Field::ViewerInfo, arg);
                }
            }
            // https://kubejs.com/wiki/tutorials/chat and KubeJS 2001 PlayerKJS.java
            (Value::Player | Value::Server, "tell")
            | (Value::Player, "sendSystemMessage")
            | (Value::DecorateChat, "setMessage") => self.single(Field::Chat, call),
            (Value::Player, "setStatusMessage") | (Value::Gui, "setTitle" | "setSubtitle") => {
                self.single(Field::Status, call)
            }
            (Value::Player, "displayClientMessage") | (Value::Gui, "setOverlayMessage") => {
                if let Some([arg, _]) = call.args::<2>() {
                    self.text(Field::Status, arg);
                }
            }
            (Value::Player, "notify") => {
                if let Some([title, body]) = call.args::<2>() {
                    self.text(Field::Notification, title);
                    self.text(Field::Notification, body);
                } else if let Some([arg]) = call.args::<1>()
                    && !matches!(
                        unwrap(arg).kind(),
                        "arrow_function" | "function_expression" | "object"
                    )
                {
                    self.text(Field::Notification, arg);
                }
            }
            (Value::Builder(ItemRegistry::Menu), "button") => {
                if let Some([_, label, _]) = call.args::<3>() {
                    self.text(Field::MenuLabel, label);
                }
            }
            (Value::Player, "paint") => {
                if let Some([arg]) = call.args::<1>() {
                    self.paint(arg);
                }
            }
            _ => {}
        }
    }

    fn assignment(&mut self, node: Node<'tree>) {
        let Some((object, name)) = node
            .child_by_field_name("left")
            .and_then(|left| member(unwrap(left), self.ctx.source))
        else {
            return;
        };
        if !matches!(
            name,
            "name" | "statusMessage" | "message" | "hoverName" | "customName" | "itemName" | "text"
        ) {
            return;
        }
        let field = match (self.ctx.receiver(object), name) {
            // https://kubejs.com/wiki/addons/kubejs-ui
            (Value::MenuWidget, "name") => Field::MenuLabel,
            (Value::Player, "statusMessage") => Field::Status,
            (Value::DecorateChat, "message") => Field::Chat,
            (Value::Stack, "hoverName" | "customName" | "itemName") => Field::ItemName,
            (Value::Notification, "text") => Field::Notification,
            _ => return,
        };
        if let Some(right) = node.child_by_field_name("right") {
            self.text(field, right);
        }
    }

    fn single(&mut self, field: Field, call: Call<'tree>) {
        if let Some([arg]) = call.args::<1>() {
            self.text(field, arg);
        }
    }

    fn lines(&mut self, field: Field, expr: Node<'tree>) {
        let expr = unwrap(expr);
        if expr.kind() == "array" {
            let mut cursor = expr.walk();
            for part in named(expr, &mut cursor) {
                self.text(field, part);
            }
        } else {
            self.text(field, expr);
        }
    }

    fn paint(&mut self, expr: Node<'tree>) {
        // https://kubejs.com/wiki/tutorials/painter-api: only text properties,
        // never painter IDs, selectors, textures, Unit formulas or commands.
        let Some(objects) = Object::new(expr, self.ctx.source) else {
            return;
        };
        let mut cursor = objects.node.walk();
        for pair in named(objects.node, &mut cursor) {
            let Some(object) = pair
                .child_by_field_name("value")
                .and_then(|node| Object::new(node, self.ctx.source))
            else {
                continue;
            };
            match object.field("type") {
                // A missing type is a documented update of an existing object;
                // these particular fields can only supply Painter's drawn text.
                Ok(None) => self.paint_text(object),
                Ok(Some(kind)) => match string_key(kind, self.ctx.source) {
                    Some("text") => self.paint_text(object),
                    Some("item") => {
                        if let Ok(Some(value)) = object.field("customText") {
                            self.text(Field::HudText, value);
                        }
                    }
                    _ => {}
                },
                Err(()) => {}
            }
        }
    }

    fn paint_text(&mut self, object: Object<'tree, '_>) {
        if let Ok(Some(value)) = object.field("text") {
            self.text(Field::HudText, value);
        }
        if let Ok(Some(value)) = object.field("textLines") {
            self.lines(Field::HudText, value);
        }
    }

    fn text(&mut self, field: Field, expr: Node<'tree>) {
        let checkpoint = self.found.len();
        let node = unwrap(expr);
        if let Err(reason) = self.component(field, node, false) {
            // No partial rewrite of one dynamic composition, e.g. a literal
            // prefix followed by a runtime price or an interpolated argument.
            self.found.truncate(checkpoint);
            self.found.push(Candidate {
                node,
                field,
                review: Some(reason),
            });
        }
    }

    fn component(
        &mut self,
        field: Field,
        node: Node<'tree>,
        fluent: bool,
    ) -> Result<(), &'static str> {
        let node = unwrap(node);
        match node.kind() {
            "string" | "template_string" if !fluent => {
                if node.kind() == "template_string" {
                    let mut cursor = node.walk();
                    if named(node, &mut cursor).any(|child| child.kind() == "template_substitution")
                    {
                        return Err("interpolated template");
                    }
                }
                self.found.push(Candidate {
                    node,
                    field,
                    review: None,
                });
                Ok(())
            }
            "null" | "number" | "true" | "false" if !fluent => Ok(()),
            "array" if !fluent => {
                let mut cursor = node.walk();
                for child in named(node, &mut cursor) {
                    self.component(field, child, false)?;
                }
                Ok(())
            }
            "object" if !fluent => self.component_object(field, node),
            "call_expression" => self.component_call(field, node),
            "identifier" | "member_expression" | "subscript_expression" => Err("runtime value"),
            "spread_element" => Err("spread expression"),
            _ => Err("computed expression"),
        }
    }

    fn component_call(&mut self, field: Field, node: Node<'tree>) -> Result<(), &'static str> {
        let unknown = "unrecognized text function";
        let call = Call::new(node).ok_or(unknown)?;
        let (object, method) = member(call.function, self.ctx.source).ok_or(unknown)?;
        // KubeJS's Component and Text are aliases for the same wrapper:
        // https://wiki.latvian.dev/books/kubejs-legacy/page/components-kubejs-and-you
        if matches!(self.ctx.global(object), Some("Text" | "Component")) {
            if matches!(method, "translate" | "translatable" | "keybind") {
                return Ok(()); // Keys and their runtime arguments are not editable text.
            }
            if method == "empty" && call.args::<0>().is_some() {
                return Ok(());
            }
            if method == "of" || method == "literal" || method == "string" || color_factory(method)
            {
                let [arg] = call.args::<1>().ok_or(unknown)?;
                return self.component(field, arg, false);
            }
            return Err(unknown);
        }
        if matches!(method, "append" | "hover") {
            let [arg] = call.args::<1>().ok_or(unknown)?;
            self.component(field, object, true)?;
            return self.component(field, arg, false);
        }
        if color_factory(method)
            || matches!(
                method,
                "color"
                    | "noColor"
                    | "bold"
                    | "italic"
                    | "underlined"
                    | "strikethrough"
                    | "obfuscated"
                    | "insertion"
                    | "font"
                    | "click"
                    | "clickRunCommand"
                    | "clickSuggestCommand"
                    | "clickCopy"
                    | "clickChangePage"
                    | "clickOpenUrl"
                    | "clickOpenFile"
                    | "copy"
            )
        {
            // Styling and click data affect a known component but are not text.
            return self.component(field, object, true);
        }
        Err(unknown)
    }

    fn component_object(&mut self, field: Field, node: Node<'tree>) -> Result<(), &'static str> {
        // Matches the literal map accepted by TextWrapper.of in KubeJS 2001.
        let unknown = "unrecognized component object";
        let object = Object::new(node, self.ctx.source).ok_or(unknown)?;
        if object.field("translate").map_err(|()| unknown)?.is_some() {
            return Ok(());
        }
        let text = object.field("text").map_err(|()| unknown)?.ok_or(unknown)?;
        self.component(field, text, false)?;
        for name in ["extra", "hover"] {
            if let Some(arg) = object.field(name).map_err(|()| unknown)? {
                self.component(field, arg, false)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Object<'tree, 'a> {
    node: Node<'tree>,
    source: &'a str,
}

impl<'tree, 'a> Object<'tree, 'a> {
    fn new(node: Node<'tree>, source: &'a str) -> Option<Self> {
        let node = unwrap(node);
        if node.kind() != "object" {
            return None;
        }
        let mut cursor = node.walk();
        named(node, &mut cursor)
            .all(|pair| {
                pair.kind() == "pair"
                    && pair
                        .child_by_field_name("key")
                        .and_then(|key| property_key(key, source))
                        .is_some()
            })
            .then_some(Self { node, source })
    }

    fn field(self, name: &str) -> Result<Option<Node<'tree>>, ()> {
        let mut cursor = self.node.walk();
        let mut fields = named(self.node, &mut cursor).filter_map(|pair| {
            let key = pair
                .child_by_field_name("key")
                .and_then(|key| property_key(key, self.source))?;
            (key == name)
                .then(|| pair.child_by_field_name("value"))
                .flatten()
        });
        let value = fields.next();
        if fields.next().is_none() {
            Ok(value)
        } else {
            Err(())
        }
    }
}

fn color_factory(method: &str) -> bool {
    matches!(
        method,
        "black"
            | "darkBlue"
            | "darkGreen"
            | "darkAqua"
            | "darkRed"
            | "darkPurple"
            | "gold"
            | "gray"
            | "darkGray"
            | "blue"
            | "green"
            | "aqua"
            | "red"
            | "lightPurple"
            | "yellow"
            | "white"
    )
}

fn legacy_display_name_arg(call: Call<'_>, node: Node<'_>, source: &str) -> bool {
    let args = call.arguments;
    let Some(property) = call.function.child_by_field_name("property") else {
        return false;
    };
    matches!(node.kind(), "string" | "template_string")
        && source
            .as_bytes()
            .get(property.start_byte().saturating_sub(1))
            == Some(&b'.')
        && source[property.end_byte()..args.start_byte()]
            .chars()
            .all(char::is_whitespace)
        && source[args.start_byte() + 1..node.start_byte()]
            .chars()
            .all(char::is_whitespace)
        && source[node.end_byte()..args.end_byte() - 1]
            .chars()
            .all(char::is_whitespace)
}

fn localizable(body: &str) -> bool {
    let body = body.trim();
    // Raw technical strings in otherwise-visible slots (for example append()
    // of a resource ID) must not be given to the translator. Do not split a
    // mixed literal into editable fragments: its formatting is not an AST.
    if body.starts_with(['/', '@'])
        || body.starts_with("{\"")
        || body.starts_with("[{\"")
        || !body.chars().any(char::is_alphabetic)
    {
        return false;
    }
    !body.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.' | ':' | '/')
        });
        if word.starts_with('/') && word.len() > 1
            || word.contains("://")
            || word.starts_with("www.")
        {
            return true;
        }
        if let Some((namespace, path)) = word.split_once(':') {
            let ns_char = |c: u8| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-' | b'.')
            };
            if !namespace.is_empty()
                && !path.is_empty()
                && word.bytes().any(|c| c.is_ascii_lowercase())
                && namespace.bytes().all(ns_char)
                && path.bytes().all(|c| ns_char(c) || c == b'/')
            {
                return true;
            }
        }
        let key = word.split('/').next().unwrap_or(word).trim_matches('.');
        key.contains('.')
            && key.bytes().any(|c| c.is_ascii_lowercase())
            && key.split('.').all(|part| {
                !part.is_empty()
                    && part.bytes().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')
                    })
            })
    })
}

pub(super) fn raw_text<'a>(source: &'a str, node: Node<'_>) -> Option<&'a str> {
    let text = &source[body_range(node)];
    localizable(text).then_some(text)
}
