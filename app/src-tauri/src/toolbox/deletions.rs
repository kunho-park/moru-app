//! Toolbox procedures that delete saved data for good ask first, with the
//! count. With nothing to delete they do not run at all.

use std::path::Path;

use moru_core::glossary::{GlossaryStore, LangPair};
use serde_json::Value;

use super::{Input, paths, tool};
use crate::prompts::{Lang, count};
use crate::{Workbench, blocking, detail};

enum Deletion {
    /// `tm purge`: memory rows that carry no translation.
    Memory,
    /// `glossary reset`: the person's own terms of a pair.
    Terms(LangPair),
    /// `glossary remove`: one term of a pair, by source and scope.
    Term(LangPair, String, Vec<String>),
}

impl Deletion {
    fn of(id: &str, input: &Input) -> Option<Self> {
        // A field left out of the form means its default, as the CLI reads it.
        let text = |name: &str| {
            input
                .text(name)
                .or_else(|| {
                    let field = tool(id)
                        .ok()?
                        .fields
                        .iter()
                        .find(|field| field.name == name)?;
                    field.default.as_deref()
                })
                .unwrap_or_default()
        };
        let pair = || LangPair::new(text("source"), text("target"));
        Some(match id {
            "tm purge" => Self::Memory,
            "glossary reset" => Self::Terms(pair()),
            "glossary remove" => {
                let scope = input
                    .values
                    .get("scope")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                Self::Term(pair(), text("source_term").to_owned(), scope)
            }
            _ => return None,
        })
    }

    fn count(&self, data: &Path) -> Result<usize, String> {
        let terms = || GlossaryStore::new(data.join("glossaries"));
        Ok(match self {
            // Counting never creates a memory that is not there.
            Self::Memory if !data.join("memory.sqlite3").is_file() => 0,
            Self::Memory => moru_runtime::open_memory(data)?
                .degenerate_count()
                .map_err(detail)?,
            Self::Terms(pair) => terms().reset_count(pair),
            Self::Term(pair, source, scope) => terms().remove_count(pair, source, scope),
        })
    }

    fn question(&self, lang: Lang, rows: usize) -> (&'static str, String) {
        let rows = count(rows);
        let (pair, term) = match self {
            Self::Memory => {
                let title = lang.pick([
                    "번역 메모리 정리",
                    "Clean up translation memory",
                    "翻訳メモリの整理",
                    "清理翻译记忆库",
                ]);
                let question = match lang {
                    Lang::Ko => format!("번역 메모리 {rows}줄을 지울까요?"),
                    Lang::En => format!("Delete {rows} translation memory rows?"),
                    Lang::Ja => format!("翻訳メモリの {rows} 行を削除しますか？"),
                    Lang::Zh => format!("删除翻译记忆库中的 {rows} 行吗？"),
                };
                return (title, question);
            }
            Self::Terms(pair) => (pair, None),
            Self::Term(pair, source, _) => (pair, Some(source)),
        };
        let title = lang.pick(["용어 지우기", "Delete terms", "用語を削除", "删除术语"]);
        let question = match lang {
            Lang::Ko => format!("용어 {rows}개를 지울까요?"),
            Lang::En => format!("Delete {rows} terms?"),
            Lang::Ja => format!("用語 {rows} 件を削除しますか？"),
            Lang::Zh => format!("删除 {rows} 条术语吗？"),
        };
        let pair = format!("{} → {}", pair.source, pair.target);
        let facts = match term {
            Some(term) => format!("‘{term}’ · {pair}"),
            None => pair,
        };
        (title, format!("{question}\n{facts}"))
    }
}

impl Workbench {
    /// Whether a procedure should run. One that deletes saved data runs only
    /// when it has something to delete and the person agreed to the count.
    pub(super) async fn approve_deletion(
        &self,
        id: &str,
        input: &Input,
        data: &Path,
    ) -> Result<bool, String> {
        let Some(deletion) = Deletion::of(id, input) else {
            return Ok(true);
        };
        let data = data.to_owned();
        let (deletion, rows) = blocking(move || {
            paths::validate_data(&data)?;
            let rows = deletion.count(&data)?;
            Ok((deletion, rows))
        })
        .await?;
        if rows == 0 {
            return Ok(false);
        }
        let (title, message) = deletion.question(Lang::of(&self.settings().ui_locale), rows);
        self.approve(title, message).await?;
        Ok(true)
    }
}
