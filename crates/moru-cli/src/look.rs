//! `moru map look`: how a map's texts look in the game, in boxes of plain
//! text. What the game cuts is beside its box.

use std::process::ExitCode;

use moru_core::world::ROWS_ROOT;
use moru_core::world::look::{Align, Button, Entry, Line, Look, Looks, PlaceLook, RowLook, Span};
use serde_json::json;

/// Print the row `key` of `file` with the translation `text`. Without a key
/// every row of the list, and without a list all of the map.
pub fn run(
    looks: &mut Looks,
    (file, key): (Option<&str>, Option<&str>),
    text: Option<&str>,
    as_json: bool,
) -> Result<ExitCode, String> {
    let file = file.map(
        |file| match file.starts_with(ROWS_ROOT) || file.contains("!/") {
            true => file.to_owned(),
            false => format!("{ROWS_ROOT}{file}"),
        },
    );
    let rows = looks.rows().filter(|(path, own, _)| {
        file.as_deref().is_none_or(|file| file == *path) && key.is_none_or(|key| key == *own)
    });
    let rows: Vec<(String, String)> = rows
        .map(|(path, key, _)| (path.to_owned(), key.to_owned()))
        .collect();
    if rows.is_empty() {
        return Err("the map has no such row".to_owned());
    }
    let mut shown = Vec::with_capacity(rows.len());
    for (path, own) in &rows {
        let translated = |file: &str, key: &str| text.filter(|_| file == path && key == own);
        let look = looks.of(path, own, &translated)?.ok_or("the row is gone")?;
        if as_json {
            shown.push(json!({ "file": path, "key": own, "look": look }));
        } else {
            print(path, own, &look);
        }
    }
    if as_json {
        let one = key.is_some().then(|| shown.pop()).flatten();
        crate::print_json(&one.map_or(json!(shown), |one| one["look"].clone()));
    }
    Ok(ExitCode::SUCCESS)
}

fn print(path: &str, key: &str, look: &RowLook) {
    for (index, place) in look.places.iter().enumerate() {
        let PlaceLook {
            dimension,
            at,
            file,
            line,
            before,
            after,
            refused,
            ..
        } = place;
        let mut whereabouts: Vec<String> = dimension.iter().chain(file).cloned().collect();
        whereabouts.extend(at.map(|[x, y, z]| format!("{x} {y} {z}")));
        whereabouts.extend(line.map(|line| format!("line {line}")));
        println!(
            "{path}#{key}  {}  ({} of {})",
            whereabouts.join(" "),
            index + 1,
            look.count
        );
        show(before);
        after.iter().for_each(show);
        for refused in refused {
            println!("left out: {}", refused.why);
        }
        println!();
    }
}

fn show(look: &Look) {
    let one = |line: &Option<Line>| line.iter().cloned().collect::<Vec<_>>();
    match look {
        Look::Sign { lines, wood, .. } => {
            let wood = wood.as_deref().unwrap_or("?");
            boxed(&format!("sign, {wood}"), lines, Align::Center);
        }
        Look::Book {
            title,
            author,
            page,
            pages,
            lines,
            over,
            ..
        } => {
            if let Some(page) = page {
                boxed(&format!("page {page} of {pages}"), lines, Align::Left);
                for line in over {
                    println!("  below the page: {}", text(&line.spans));
                }
            } else {
                boxed("book", &[one(title), one(author)].concat(), Align::Left);
            }
        }
        Look::Item { id, name, lore, .. } => {
            let id = id.as_deref().unwrap_or("item");
            boxed(id, &[&one(name), lore.as_slice()].concat(), Align::Left);
        }
        Look::Display { lines, align, .. } => boxed("display", lines, *align),
        Look::Name { id, line, .. } => {
            let id = id.as_deref().unwrap_or("name");
            boxed(id, std::slice::from_ref(line), Align::Center);
        }
        Look::Chat { lines, .. } => boxed("chat", lines, Align::Left),
        Look::Title { title, subtitle } => {
            boxed(
                "title",
                &[one(title), one(subtitle)].concat(),
                Align::Center,
            );
        }
        Look::ActionBar { line } => boxed("action bar", std::slice::from_ref(line), Align::Center),
        Look::BossBar { line, color, .. } => {
            let what = format!("boss bar, {color}");
            boxed(&what, std::slice::from_ref(line), Align::Center);
        }
        Look::Sidebar { title, entries, .. } => {
            let entry = |Entry { name, score }: &Entry| {
                let mut line = name.clone();
                if let Some(last) = line.spans.last_mut().filter(|_| score.is_some()) {
                    last.text.push_str("  ");
                }
                line.spans
                    .extend(score.iter().flat_map(|score| score.spans.clone()));
                line
            };
            let entries: Vec<Line> = entries.iter().map(entry).collect();
            boxed("sidebar", &[one(title), entries].concat(), Align::Left);
        }
        Look::Dialog {
            title,
            body,
            inputs,
            buttons,
            exit,
            ..
        } => {
            let mut lines = one(title);
            lines.extend(body.iter().flat_map(|body| body.lines.clone()));
            for input in inputs {
                lines.extend(input.label.iter().chain(&input.options).cloned());
            }
            let buttons = buttons.iter().chain(exit);
            lines.extend(buttons.map(|Button { label, .. }| label.clone()));
            boxed("dialog", &lines, Align::Center);
        }
        Look::Advancement {
            title, description, ..
        } => boxed(
            "advancement",
            &[&title[..], description].concat(),
            Align::Left,
        ),
        Look::Tooltip { lines, .. } => boxed("tooltip", lines, Align::Left),
        Look::Text { lines } => boxed("text", lines, Align::Left),
    }
}

fn text(spans: &[Span]) -> String {
    let value = |span: &Span| match &span.value {
        Some(_) => format!("‹{}›", span.text),
        None => span.text.clone(),
    };
    spans.iter().map(value).collect()
}

fn boxed(what: &str, lines: &[Line], align: Align) {
    let texts: Vec<String> = lines.iter().map(|line| text(&line.spans)).collect();
    let width = texts.iter().map(|text| columns(text)).max().unwrap_or(0);
    let width = width.max(columns(what) + 2);
    println!("┌ {what} {}┐", "─".repeat(width - columns(what) - 1 + 1));
    for (line, text) in lines.iter().zip(&texts) {
        let free = width - columns(text);
        let left = match align {
            Align::Left => 0,
            Align::Center => free / 2,
            Align::Right => free,
        };
        let cut = match line.cut.as_slice() {
            [] => String::new(),
            cut => format!("  cut: {}", self::text(cut).replace('\n', "⏎")),
        };
        let (before, after) = (" ".repeat(left), " ".repeat(free - left));
        println!("│ {before}{text}{after} │{cut}");
    }
    println!("└{}┘", "─".repeat(width + 2));
}

/// Columns of a terminal.
fn columns(text: &str) -> usize {
    let wide = |c: char| {
        matches!(c, '\u{1100}'..='\u{115f}' | '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe6f}' | '\u{ff00}'..='\u{ff60}'
            | '\u{1f300}'..='\u{1faff}')
    };
    text.chars().map(|c| 1 + usize::from(wide(c))).sum()
}
