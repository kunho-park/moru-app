use serde_json::Value;

use super::{Handler, Object, Text, Walk, WalkResult};
use crate::parsers::is_metadata_key;

const PATCHOULI_FIELDS: &[&str] = &[
    "name",
    "title",
    "subtitle",
    "description",
    "landing_text",
    "text",
];
const TINKERS_FIELDS: &[&str] = &["text", "title"];
const ORIGINS_FIELDS: &[&str] = &[
    "text",
    "title",
    "subtitle",
    "description",
    "name",
    "choose_origin",
    "view_origin",
    "missing_name",
    "missing_description",
];
const SKILL_FIELDS: &[&str] = &["pages", "text", "title", "subtitle", "description"];
const BQ_FIELDS: &[&str] = &[
    "name:8",
    "desc:8",
    "notification_title:8",
    "notification_subtitle:8",
];

#[derive(Clone, Copy)]
enum Component {
    Literal,
    HeraclesDisplay,
    HeraclesElement,
}

impl Component {
    fn text(self) -> Text {
        match self {
            Self::Literal => Text::Prose,
            Self::HeraclesDisplay | Self::HeraclesElement => Text::Hermes,
        }
    }
}

impl Walk<'_> {
    pub(super) fn visit(&mut self, handler: Handler, path: &str, root: &mut Object) -> WalkResult {
        match handler {
            Handler::Patchouli => self.patchouli(root),
            Handler::TConstruct => self.tinkers(root),
            Handler::BetterQuesting => self.better_questing(root),
            Handler::Heracles => self.heracles(root),
            Handler::Origins => self.origins(root),
            Handler::PuffishSkills => self.puffish(path, root),
            Handler::TheVaultQuest => self.vault(root),
            _ => Err(format!(
                "{} is not a narrative JSON handler",
                handler.name()
            )),
        }
    }

    fn slot(&mut self, key: &str, value: &mut Value, kind: Text) -> WalkResult {
        self.field(key, |walk| walk.text(value, kind))
    }

    fn text_fields(&mut self, value: &mut Value, fields: &[&str], kind: Text) -> WalkResult {
        if let Value::Object(object) = value {
            for (key, value) in object {
                if fields.contains(&key.as_str()) {
                    self.slot(key, value, kind)?;
                }
            }
        }
        Ok(())
    }

    /// String and string-array spellings for known prose slots. No object
    /// fields are implied by the mere presence of a string-valued key.
    fn lines(&mut self, value: &mut Value, kind: Text) -> WalkResult {
        if value.is_array() {
            self.items(value, |walk, item| walk.text(item, kind))
        } else {
            self.text(value, kind)
        }
    }

    fn patchouli(&mut self, root: &mut Object) -> WalkResult {
        for (key, value) in root {
            match key.as_str() {
                // A bare string is also a text page in Patchouli.
                "pages" if value.is_array() => self.field(key, |walk| {
                    walk.items(value, |walk, page| {
                        if page.is_string() {
                            walk.text(page, Text::Prose)
                        } else {
                            walk.text_fields(page, PATCHOULI_FIELDS, Text::Prose)
                        }
                    })
                })?,
                "components" => self.field(key, |walk| {
                    walk.items(value, |walk, component| {
                        let renders_text = matches!(
                            component.get("type").and_then(Value::as_str),
                            Some("text" | "header" | "patchouli:text" | "patchouli:header")
                        );
                        if renders_text {
                            walk.text_fields(component, &["text"], Text::PatchouliTemplate)?;
                        }
                        Ok(())
                    })
                })?,
                "pages" => self.slot(key, value, Text::Prose)?,
                key if PATCHOULI_FIELDS.contains(&key) => {
                    self.field(key, |walk| walk.lines(value, Text::Prose))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn tinkers(&mut self, root: &mut Object) -> WalkResult {
        for (key, value) in root {
            match key.as_str() {
                "text" if value.is_array() => self.field(key, |walk| {
                    walk.items(value, |walk, paragraph| {
                        if paragraph.is_string() {
                            walk.text(paragraph, Text::Prose)
                        } else {
                            walk.text_fields(paragraph, TINKERS_FIELDS, Text::Prose)
                        }
                    })
                })?,
                key if TINKERS_FIELDS.contains(&key) => {
                    self.field(key, |walk| walk.lines(value, Text::Prose))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn better_questing(&mut self, root: &mut Object) -> WalkResult {
        for (key, value) in root {
            match key.as_str() {
                // Split layout: this document is one quest or quest line.
                "properties:10" => self.field(key, |walk| walk.bq_properties(value))?,
                // Monolithic layout: NBT lists are objects with index/tag
                // keys such as "0:10", not JSON arrays.
                "questDatabase:9" | "questLines:9" => {
                    let Value::Object(records) = value else {
                        continue;
                    };
                    self.field(key, |walk| {
                        for (id, record) in records {
                            if !is_metadata_key(id)
                                && !id.contains('.')
                                && let Some(properties) = record.get_mut("properties:10")
                            {
                                walk.field(id, |walk| {
                                    walk.field("properties:10", |walk| {
                                        walk.bq_properties(properties)
                                    })
                                })?;
                            }
                        }
                        Ok(())
                    })?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn bq_properties(&mut self, properties: &mut Value) -> WalkResult {
        if let Some(compound) = properties.get_mut("betterquesting:10") {
            self.field("betterquesting:10", |walk| {
                walk.text_fields(compound, BQ_FIELDS, Text::Prose)
            })?;
        }
        Ok(())
    }

    fn heracles(&mut self, root: &mut Object) -> WalkResult {
        for (key, value) in root {
            match key.as_str() {
                "display" => self.field(key, |walk| walk.heracles_display(value))?,
                "tasks" | "rewards" => self.field(key, |walk| walk.heracles_elements(value))?,
                _ => {}
            }
        }
        Ok(())
    }

    fn heracles_display(&mut self, value: &mut Value) -> WalkResult {
        if let Value::Object(display) = value {
            for (key, value) in display {
                match key.as_str() {
                    "title" | "subtitle" => self.field(key, |walk| {
                        walk.component(value, Component::HeraclesDisplay)
                    })?,
                    "description" => self.field(key, |walk| walk.lines(value, Text::Hermes))?,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn heracles_elements(&mut self, value: &mut Value) -> WalkResult {
        if let Value::Object(elements) = value {
            for (id, element) in elements {
                if is_metadata_key(id) || matches!(id.as_str(), "nbt" | "tag") {
                    continue;
                }
                let Value::Object(fields) = element else {
                    continue;
                };
                self.field(id, |walk| {
                    for (key, value) in fields {
                        match key.as_str() {
                            "title" | "description" => walk.field(key, |walk| {
                                walk.component(value, Component::HeraclesElement)
                            })?,
                            "tasks" | "rewards" => {
                                walk.field(key, |walk| walk.heracles_elements(value))?;
                            }
                            _ => {}
                        }
                    }
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    fn component(&mut self, value: &mut Value, shape: Component) -> WalkResult {
        match value {
            Value::String(_) => self.text(value, shape.text()),
            Value::Array(_) if matches!(shape, Component::Literal) => {
                self.items(value, |walk, item| walk.component(item, shape))
            }
            Value::Object(component) => {
                for (key, value) in component {
                    match key.as_str() {
                        "text" => self.slot(key, value, shape.text())?,
                        // Only the Heracles editor puts author prose in its
                        // component's `translate` slot as a fallback key.
                        "translate" if !matches!(shape, Component::Literal) => {
                            self.slot(key, value, shape.text())?;
                        }
                        "extra" => self.field(key, |walk| {
                            walk.items(value, |walk, item| {
                                // v1's element grammar supports child
                                // components, not bare `extra[]` segments.
                                if matches!(shape, Component::HeraclesElement) && item.is_string() {
                                    Ok(())
                                } else {
                                    walk.component(item, shape)
                                }
                            })
                        })?,
                        _ => {}
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn origins(&mut self, root: &mut Object) -> WalkResult {
        let multiple = matches!(
            root.get("type").and_then(Value::as_str),
            Some("origins:multiple" | "apoli:multiple" | "multiple")
        );
        for (key, value) in root {
            match key.as_str() {
                key if ORIGINS_FIELDS.contains(&key) => {
                    self.field(key, |walk| walk.component(value, Component::Literal))?
                }
                "gui_title" => self.field(key, |walk| {
                    if let Value::Object(titles) = value {
                        for (key, value) in titles {
                            if matches!(key.as_str(), "choose_origin" | "view_origin") {
                                walk.field(key, |walk| walk.component(value, Component::Literal))?;
                            }
                        }
                    }
                    Ok(())
                })?,
                "badges" => self.field(key, |walk| {
                    walk.items(value, |walk, badge| {
                        if let Some(text) = badge.get_mut("text") {
                            walk.field("text", |walk| walk.component(text, Component::Literal))?;
                        }
                        Ok(())
                    })
                })?,
                "type" | "loading_priority" | "hidden" | "condition" | "fabric:load_conditions" => {
                }
                key if multiple && !is_metadata_key(key) => {
                    // Multiple powers embed typed sub-powers under their
                    // ids. Conditions and arbitrary options are not prose.
                    if let Value::Object(power) = value
                        && power.get("type").is_some_and(Value::is_string)
                    {
                        self.field(key, |walk| walk.origins(power))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn puffish(&mut self, path: &str, root: &mut Object) -> WalkResult {
        match path.rsplit(['/', '\\']).next() {
            Some("category.json") => self.skill_fields(root),
            Some("definitions.json") => {
                for (id, value) in root {
                    if !is_metadata_key(id)
                        && let Value::Object(definition) = value
                    {
                        self.field(id, |walk| walk.skill_fields(definition))?;
                    }
                }
                Ok(())
            }
            _ => Err("expected a Puffish category.json or definitions.json".to_owned()),
        }
    }

    fn skill_fields(&mut self, object: &mut Object) -> WalkResult {
        for (key, value) in object {
            if SKILL_FIELDS.contains(&key.as_str()) {
                self.field(key, |walk| walk.component(value, Component::Literal))?;
            }
        }
        Ok(())
    }

    fn vault(&mut self, root: &mut Object) -> WalkResult {
        if let Some(quests) = root.get_mut("quests") {
            self.field("quests", |walk| walk.items(quests, Self::vault_quest))?;
        }
        Ok(())
    }

    fn vault_quest(&mut self, value: &mut Value) -> WalkResult {
        if let Value::Object(quest) = value {
            for (key, value) in quest {
                match key.as_str() {
                    "name" => self.slot(key, value, Text::Prose)?,
                    "descriptionData" => {
                        if let Some(description) = value.get_mut("description") {
                            self.field(key, |walk| {
                                walk.field("description", |walk| {
                                    walk.items(description, |walk, line| {
                                        walk.text_fields(line, &["text"], Text::Prose)
                                    })
                                })
                            })?;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
