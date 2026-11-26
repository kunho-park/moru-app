//! Loot tables and item modifiers: the item functions that name an item, give
//! it lore or fill a book. IDs, conditions, counts and book authors stay.
//! Keys follow the JSON path of each slot (`pools.0.entries.1.functions.0.name`).
//! https://minecraft.wiki/w/Loot_table
//! https://minecraft.wiki/w/Item_modifier

use std::fmt::Write as _;

use super::{
    Rule, TITLE, WRITABLE_PAGE, Walk,
    command::SourceMap,
    value::{self, Kind, Parse, Value},
};

/// Values in the JSON file itself, outside any string token.
const FILE: SourceMap<'static> = SourceMap::Direct(0);

pub(super) fn visit<E>(root: Value<'_>, modifier: bool, walk: &mut Walk<E>) -> Parse<()>
where
    E: FnMut(&str, &str, Value<'_>, SourceMap<'_>, Rule),
{
    let mut loot = Loot {
        walk,
        path: String::new(),
    };
    if modifier {
        loot.field("modifier", |loot| loot.modifiers(root))
    } else {
        loot.table(root)
    }
}

struct Loot<'w, E> {
    walk: &'w mut Walk<E>,
    path: String,
}

impl<E> Loot<'_, E>
where
    E: FnMut(&str, &str, Value<'_>, SourceMap<'_>, Rule),
{
    fn table(&mut self, table: Value<'_>) -> Parse<()> {
        table.members(|key, value| match key.as_ref() {
            "pools" => self.field("pools", |loot| loot.list(value, Self::pool)),
            "functions" => self.field("functions", |loot| loot.list(value, Self::function)),
            _ => Ok(()),
        })
    }

    fn pool(&mut self, pool: Value<'_>) -> Parse<()> {
        pool.members(|key, value| match key.as_ref() {
            "entries" => self.field("entries", |loot| loot.list(value, Self::entry)),
            "functions" => self.field("functions", |loot| loot.list(value, Self::function)),
            _ => Ok(()),
        })
    }

    fn entry(&mut self, entry: Value<'_>) -> Parse<()> {
        entry.members(|key, value| match key.as_ref() {
            "children" => self.field("children", |loot| loot.list(value, Self::entry)),
            "functions" => self.field("functions", |loot| loot.list(value, Self::function)),
            // Since Java 1.20.5 a loot_table entry can inline its table.
            "value" if value.kind == Kind::Object => self.field("value", |loot| loot.table(value)),
            _ => Ok(()),
        })
    }

    /// One function, or a list of them.
    fn modifiers(&mut self, value: Value<'_>) -> Parse<()> {
        if value.kind == Kind::List {
            self.list(value, Self::function)
        } else {
            self.function(value)
        }
    }

    fn function(&mut self, function: Value<'_>) -> Parse<()> {
        let [name] = function.fields(["function"])?;
        let Some(name) = name.map(Value::text).transpose()?.flatten() else {
            return Ok(());
        };
        let name = name.strip_prefix("minecraft:").unwrap_or(&name);
        function.members(|key, value| {
            let key = key.as_ref();
            match (name, key) {
                ("set_name", "name") => self.field(key, |loot| loot.component(value, FILE)),
                ("set_lore", "lore") => self.field(key, |loot| {
                    loot.list(value, |loot, line| loot.component(line, FILE))
                }),
                ("set_written_book_pages", "pages") => self.field(key, |loot| {
                    loot.list(value, |loot, page| {
                        loot.filterable(page, |loot, page| loot.component(page, FILE))
                    })
                }),
                ("set_writable_book_pages", "pages") => self.field(key, |loot| {
                    loot.list(value, |loot, page| {
                        loot.filterable(page, |loot, page| loot.text(page, FILE, WRITABLE_PAGE))
                    })
                }),
                // The author is a name and stays.
                ("set_book_cover", "title") => self.field(key, |loot| {
                    loot.filterable(value, |loot, title| loot.text(title, FILE, TITLE))
                }),
                ("set_components", "components") => self.field(key, |loot| loot.components(value)),
                ("set_nbt", "tag") => self.field(key, |loot| loot.snbt(value)),
                ("sequence", "functions") => {
                    self.field(key, |loot| loot.list(value, Self::function))
                }
                ("filtered", "modifier" | "on_pass" | "on_fail") => {
                    self.field(key, |loot| loot.modifiers(value))
                }
                _ => Ok(()),
            }
        })
    }

    /// Item components since Java 1.20.5. A `!` key removes a component.
    fn components(&mut self, components: Value<'_>) -> Parse<()> {
        components.members(|key, value| {
            let name = key.strip_prefix("minecraft:").unwrap_or(&key);
            match name {
                "custom_name" | "item_name" => self.field(name, |loot| loot.component(value, FILE)),
                "lore" => self.field(name, |loot| {
                    loot.list(value, |loot, line| loot.component(line, FILE))
                }),
                "written_book_content" => self.field(name, |loot| loot.book(value, true)),
                "writable_book_content" => self.field(name, |loot| loot.book(value, false)),
                _ => Ok(()),
            }
        })
    }

    fn book(&mut self, content: Value<'_>, written: bool) -> Parse<()> {
        content.members(|key, value| match key.as_ref() {
            "pages" => self.field("pages", |loot| {
                loot.list(value, |loot, page| {
                    loot.filterable(page, |loot, page| {
                        if written {
                            loot.component(page, FILE)
                        } else {
                            loot.text(page, FILE, WRITABLE_PAGE)
                        }
                    })
                })
            }),
            "title" if written => self.field("title", |loot| {
                loot.filterable(value, |loot, title| loot.text(title, FILE, TITLE))
            }),
            _ => Ok(()),
        })
    }

    /// `set_nbt` before Java 1.20.5: the item's SNBT in a JSON string.
    fn snbt(&mut self, tag: Value<'_>) -> Parse<()> {
        let Some(layer) = tag.layer(FILE) else {
            return Ok(());
        };
        // Leave SNBT this reader can't follow exactly as it is.
        let Ok(root) = value::parse_command(&layer.text, 0) else {
            return Ok(());
        };
        let map = SourceMap::Nested(&layer);
        root.members(|key, value| match key.as_ref() {
            "display" => self.field("display", |loot| {
                value.members(|key, value| match key.as_ref() {
                    "Name" => loot.field("Name", |loot| loot.legacy(value, map)),
                    "Lore" => loot.field("Lore", |loot| {
                        loot.list(value, |loot, line| loot.legacy(line, map))
                    }),
                    _ => Ok(()),
                })
            }),
            "pages" => self.field("pages", |loot| {
                loot.list(value, |loot, page| loot.legacy(page, map))
            }),
            "title" => self.field("title", |loot| loot.text(value, map, TITLE)),
            _ => Ok(()),
        })
    }

    /// A Filterable value: the value, or `{raw, filtered}` where the filtered
    /// variant is a moderator's and stays.
    fn filterable(
        &mut self,
        value: Value<'_>,
        visit: impl FnOnce(&mut Self, Value<'_>) -> Parse<()>,
    ) -> Parse<()> {
        if value.kind == Kind::Object {
            let [raw, filtered] = value.fields(["raw", "filtered"])?;
            if let Some(raw) = raw {
                return visit(self, raw);
            }
            if filtered.is_some() {
                return Ok(());
            }
        }
        visit(self, value)
    }

    /// A text component. As a string it may be flattened JSON (1.20.5 to
    /// 1.21.4 components) or plain text.
    fn component(&mut self, value: Value<'_>, map: SourceMap<'_>) -> Parse<()> {
        if value.kind == Kind::String {
            self.legacy(value, map)
        } else {
            self.emit(value, map, Rule::Text)
        }
    }

    /// A string holding a component: JSON when it parses, plain text when it
    /// doesn't start like JSON, and otherwise left alone.
    fn legacy(&mut self, value: Value<'_>, map: SourceMap<'_>) -> Parse<()> {
        if value.kind != Kind::String {
            return Ok(());
        }
        if let Some(layer) = value.layer(map) {
            let text = layer.text.trim_start();
            if text.starts_with(['"', '{', '[']) {
                if let Ok(json) = value::parse_json(&layer.text, 0) {
                    return self.emit(json, SourceMap::Nested(&layer), Rule::Text);
                }
                if text.starts_with('{') {
                    return Ok(());
                }
            }
        }
        self.emit(value, map, Rule::Plain)
    }

    /// A string that is never a component.
    fn text(&mut self, value: Value<'_>, map: SourceMap<'_>, rule: Rule) -> Parse<()> {
        if value.kind == Kind::String {
            self.emit(value, map, rule)
        } else {
            Ok(())
        }
    }

    fn emit(&mut self, value: Value<'_>, map: SourceMap<'_>, rule: Rule) -> Parse<()> {
        self.walk
            .component(format_args!("{}", self.path), value, map, rule)
    }

    fn field(&mut self, name: &str, visit: impl FnOnce(&mut Self) -> Parse<()>) -> Parse<()> {
        let len = self.path.len();
        if len > 0 {
            self.path.push('.');
        }
        self.path.push_str(name);
        let result = visit(self);
        self.path.truncate(len);
        result
    }

    fn list(
        &mut self,
        list: Value<'_>,
        mut visit: impl FnMut(&mut Self, Value<'_>) -> Parse<()>,
    ) -> Parse<()> {
        let len = self.path.len();
        let mut index = 0usize;
        let result = list.items(|item| {
            self.path.truncate(len);
            write!(self.path, ".{index}").expect("writing to a String");
            index += 1;
            visit(self, item)
        });
        self.path.truncate(len);
        result
    }
}
