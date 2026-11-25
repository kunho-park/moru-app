//! FancyMenu uses flat, line-oriented PropertyContainer sections. Track
//! physical spans, not braces in values; component JSON and executable
//! action parameters are properties, not additional layout elements.

use std::fmt::Write;

use super::{Slot, Style, component};

// v2: https://github.com/Keksuccino/FancyMenu/blob/a23f40f86e9e15ccd4d20dd13bf03d39af351cc0/src/main/java/de/keksuccino/fancymenu/menu/fancy/helper/layoutcreator/PreloadedLayoutEditorScreen.java
// v3: https://github.com/Keksuccino/FancyMenu/blob/c1fd4e188cffa726642a6d4efe3377426b88ecff/common/src/main/java/de/keksuccino/fancymenu/customization/layout/Layout.java
const LEGACY_TEXT: &str = "fancymenu_customization_item_text";

#[derive(PartialEq, Eq)]
enum Layout {
    V2,
    V3,
}

pub(super) fn visit<'a>(
    source: &'a str,
    visit: &mut impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    let mut lines = source.split_inclusive(['\r', '\n']).map(without_eol);
    let Some(("type", kind)) = lines.find(|line| !ignored(line)).and_then(property) else {
        return Ok(());
    };
    let layout = if kind.trim().eq_ignore_ascii_case("menu") {
        Layout::V2
    } else if kind.trim().eq_ignore_ascii_case("fancymenu_layout") {
        Layout::V3
    } else {
        return Ok(());
    };
    if layout == Layout::V2 {
        // v2 requires one of these sections to decide which screen owns a layout.
        let mut probe = lines.clone();
        if !std::iter::from_fn(|| next_record(&mut probe)).any(|record| {
            matches!(record.name, "customization-meta" | "type-meta")
                && record.identifier.is_some_and(|id| !id.trim().is_empty())
        }) {
            return Ok(());
        }
    }
    let mut counts = [0; 4];
    let mut key = String::new();
    while let Some(record) = next_record(&mut lines) {
        let group = match record.name {
            "layout-meta" if layout == Layout::V3 => 0,
            "customization-meta" | "type-meta" if layout == Layout::V2 => 0,
            "customization" => 1,
            "element" if layout == Layout::V3 => 2,
            "vanilla_button" if layout == Layout::V3 => 3,
            _ => continue,
        };
        let ordinal = counts[group];
        counts[group] += 1;
        key.clear();
        write!(&mut key, "{}[{ordinal}].", record.name).expect("writing to a String");
        let base = key.len();
        let mut field = |name: &str, value: Option<&'a str>, style, label_component| {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                key.push_str(name);
                if label_component {
                    component::label(value, &mut key, visit)?;
                } else {
                    visit(&key, Slot::plain(value, style))?;
                }
                key.truncate(base);
            }
            Ok::<(), String>(())
        };
        let direct = record.mode.is_none_or(|mode| mode.trim() == "direct");
        let style = if record.markdown.is_some_and(|mode| mode.trim() == "false") {
            Style::Fancy
        } else {
            Style::Markdown
        };
        match group {
            0 => field("custom_menu_title", record.title, Style::Fancy, false)?,
            1 if layout == Layout::V2 => {
                let action = record.action.unwrap_or_default();
                if action.eq_ignore_ascii_case("addbutton") {
                    button(&record, false, &mut field)?;
                } else if action.eq_ignore_ascii_case("renamebutton")
                    || action.eq_ignore_ascii_case("setbuttonlabel")
                    || action.eq_ignore_ascii_case("addtext")
                {
                    field("value", record.value, Style::Fancy, false)?;
                } else if action.eq_ignore_ascii_case("sethoverlabel") {
                    field("label", record.label, Style::Fancy, false)?;
                } else if action.eq_ignore_ascii_case("setbuttondescription") {
                    field("description", record.description, Style::Fancy, false)?;
                } else if action.strip_prefix("custom_layout_element:") == Some(LEGACY_TEXT)
                    && direct
                {
                    field("source", record.source, style, false)?;
                } else if action.eq_ignore_ascii_case("addsplash")
                    && record.splash_file.is_none()
                    && record.vanilla_like != Some("true")
                {
                    field("text", record.text, Style::Fancy, false)?;
                }
            }
            1 | 2 => {
                // v3 reads both native elements and registered legacy elements
                // in `customization` records.
                let element = record
                    .element
                    .or(record.action)
                    .map(str::trim)
                    .map(|kind| kind.strip_prefix("custom_layout_element:").unwrap_or(kind));
                match element {
                    Some("custom_button") => button(&record, true, &mut field)?,
                    Some("text_v2" | "tooltip" | LEGACY_TEXT) if direct => {
                        field("source", record.source, style, false)?;
                    }
                    Some("splash_text") if direct => {
                        field("source", record.source, Style::Fancy, true)?
                    }
                    _ => {}
                }
            }
            3 => button(&record, true, &mut field)?,
            _ => unreachable!("unknown FancyMenu section group"),
        }
    }
    Ok(())
}

fn button<'a>(
    record: &Record<'a>,
    component: bool,
    field: &mut impl FnMut(&str, Option<&'a str>, Style, bool) -> Result<(), String>,
) -> Result<(), String> {
    field("label", record.label, Style::Fancy, component)?;
    field("hoverlabel", record.hover, Style::Fancy, component)?;
    field("description", record.description, Style::Fancy, false)
}

#[derive(Default)]
struct Record<'a> {
    name: &'a str,
    identifier: Option<&'a str>,
    action: Option<&'a str>,
    element: Option<&'a str>,
    mode: Option<&'a str>,
    markdown: Option<&'a str>,
    label: Option<&'a str>,
    hover: Option<&'a str>,
    description: Option<&'a str>,
    title: Option<&'a str>,
    source: Option<&'a str>,
    value: Option<&'a str>,
    text: Option<&'a str>,
    splash_file: Option<&'a str>,
    vanilla_like: Option<&'a str>,
}

impl<'a> Record<'a> {
    fn property(&mut self, key: &str, value: &'a str) {
        *match key {
            "identifier" => &mut self.identifier,
            "action" => &mut self.action,
            "element_type" => &mut self.element,
            "source_mode" => &mut self.mode,
            "parse_markdown" => &mut self.markdown,
            "label" => &mut self.label,
            "hoverlabel" => &mut self.hover,
            "description" => &mut self.description,
            "custom_menu_title" => &mut self.title,
            "source" => &mut self.source,
            "value" => &mut self.value,
            "text" => &mut self.text,
            "splashfilepath" => &mut self.splash_file,
            "vanilla-like" => &mut self.vanilla_like,
            _ => return,
        } = Some(value);
    }
}

fn without_eol(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn ignored(line: &str) -> bool {
    let text = line.trim_start();
    text.is_empty() || text.starts_with('#') || text.starts_with("//")
}

fn section(line: &str) -> Option<&str> {
    let name = line.trim().strip_suffix('{')?.trim_end();
    (!name.is_empty() && !name.contains('=')).then_some(name)
}

fn property(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.strip_prefix(' ').unwrap_or(value)))
}

fn next_record<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<Record<'a>> {
    let name = lines.find_map(|line| if ignored(line) { None } else { section(line) })?;
    let mut record = Record {
        name,
        ..Record::default()
    };
    let mut depth = 1;
    for line in lines {
        if ignored(line) {
            continue;
        }
        if line.trim_start().starts_with('}') {
            depth -= 1;
            if depth == 0 {
                return Some(record);
            }
        } else if section(line).is_some() {
            depth += 1;
        } else if depth == 1
            && let Some((key, value)) = property(line)
        {
            record.property(key, value);
        }
    }
    None
}
