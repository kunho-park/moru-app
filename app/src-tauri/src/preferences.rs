//! `workbench.json`: the person's settings and this installation's id.
//!
//! moru 2.0 refuses a file whose `settings` hold a name it does not know, and
//! then opens nothing at all. What came after it is kept beside them, under
//! `later`, by the path it has in [`Settings`].

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{Settings, detail, read_json, write_json};

/// Every setting 2.0 does not know.
const LATER: [&str; 12] = [
    "theme",
    "target",
    "notify",
    "ai",
    "claude_path",
    "pictures_model",
    "preset",
    "review",
    "auto_apply",
    "translation.skip_mods",
    "translation.auto_resume",
    "seen",
];

const PRIVATE_BEFORE: &str = "private_before_ms";
const TOLD_BACKGROUND: &str = "told_background";

/// What the first window speaks: the system's language.
pub(crate) fn first_language() -> &'static str {
    #[cfg(feature = "native")]
    return sys_locale::get_locale().map_or("en", |locale| spoken(&locale));
    #[cfg(not(feature = "native"))]
    "ko"
}

/// The language of the app's own for a system in `locale`: `ko-KR`,
/// `zh_Hans_CN.UTF-8`.
#[cfg(any(feature = "native", test))]
fn spoken(locale: &str) -> &'static str {
    let language = locale.split(['-', '_', '.']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "ko" => "ko",
        "ja" => "ja",
        "zh" => "zh-CN",
        _ => "en",
    }
}

impl Settings {
    /// These settings with `patch` over them. `translation` is a group: a
    /// patch of it holds what changed in it alone, too.
    pub(crate) fn patched(&self, patch: &Map<String, Value>) -> Result<Settings, String> {
        let mut all = serde_json::to_value(self).map_err(detail)?;
        for (name, value) in patch {
            match (&mut all[name.as_str()], value) {
                (Value::Object(group), Value::Object(changed)) if name == "translation" => {
                    group.extend(changed.clone());
                }
                (setting, value) => *setting = value.clone(),
            }
        }
        serde_json::from_value(all).map_err(detail)
    }
}

#[derive(Default)]
pub(crate) struct Preferences {
    pub(crate) settings: Settings,
    pub(crate) installation_id: Uuid,
    /// When the person turned sharing off: nothing they approved before goes
    /// to moru.gg by itself.
    pub(crate) private_before_ms: u64,
    /// The person was told once that a closed window leaves its jobs going.
    pub(crate) told_background: bool,
}

#[derive(Deserialize, Serialize)]
struct Stored {
    settings: Value,
    #[serde(default)]
    later: Map<String, Value>,
    installation_id: Uuid,
}

impl Preferences {
    pub(crate) fn read(path: &Path) -> Result<Option<Self>, String> {
        let Some(Stored {
            mut settings,
            mut later,
            installation_id,
        }) = read_json(path)?
        else {
            return Ok(None);
        };
        let private_before_ms = later.remove(PRIVATE_BEFORE).and_then(|ms| ms.as_u64());
        let told_background = later.remove(TOLD_BACKGROUND).is_some();
        for (path, value) in later {
            // One a still newer version wrote means nothing here.
            if LATER.contains(&path.as_str())
                && let Some((group, name)) = place(&mut settings, &path)
            {
                group.insert(name, value);
            }
        }
        Ok(Some(Self {
            settings: serde_json::from_value(settings).map_err(detail)?,
            installation_id,
            private_before_ms: private_before_ms.unwrap_or(0),
            told_background,
        }))
    }

    pub(crate) fn write(&self, path: &Path) -> Result<(), String> {
        let mut settings = serde_json::to_value(&self.settings).map_err(detail)?;
        let mut later = Map::new();
        for path in LATER {
            if let Some((group, name)) = place(&mut settings, path)
                && let Some(value) = group.remove(&name)
            {
                later.insert(path.to_owned(), value);
            }
        }
        if self.private_before_ms > 0 {
            later.insert(PRIVATE_BEFORE.to_owned(), self.private_before_ms.into());
        }
        if self.told_background {
            later.insert(TOLD_BACKGROUND.to_owned(), true.into());
        }
        write_json(
            path,
            &Stored {
                settings,
                later,
                installation_id: self.installation_id,
            },
        )
    }
}

/// The object holding `path` in `settings`, and its name there.
fn place<'a>(settings: &'a mut Value, path: &str) -> Option<(&'a mut Map<String, Value>, String)> {
    let (group, name) = match path.split_once('.') {
        Some((group, name)) => (settings.get_mut(group)?, name),
        None => (settings, path),
    };
    Some((group.as_object_mut()?, name.to_owned()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use moru_translate::Preset;

    #[test]
    fn the_first_window_speaks_the_systems_language_or_english() {
        let systems = ["ko-KR", "ja", "zh_Hant_TW.UTF-8", "en-GB", "de_DE", "C", ""];
        let spoken = systems.map(spoken);
        assert_eq!(spoken, ["ko", "ja", "zh-CN", "en", "en", "en", "en"]);
    }

    #[test]
    fn a_patch_changes_what_it_names_and_nothing_else() {
        let mut settings = Settings {
            auto_upload: false,
            ..Settings::default()
        };
        settings.translation.batch_size = 7;
        let patch = |patch: Value| settings.patched(patch.as_object().unwrap());
        let changed = patch(json!({"target": "ja_jp", "translation": {"slow": true}})).unwrap();
        assert_eq!(changed.target, "ja_jp");
        assert!(!changed.auto_upload && changed.translation.slow);
        assert_eq!(changed.translation.batch_size, 7);
        assert!(patch(json!({"autoUpload": true})).is_err());
        assert!(patch(json!({"translation": {"fast": true}})).is_err());
    }

    /// The names 2.0.1 accepts; it refuses the file for any other.
    const V2_0: [&str; 21] = [
        "lead_model",
        "translate_model",
        "review_model",
        "terms_model",
        "summarize_model",
        "review_merge_model",
        "fallbacks",
        "presets",
        "compaction",
        "model_efforts",
        "approved_chat_models",
        "custom_server",
        "compact_short_batches",
        "translation",
        "check_existing",
        "auto_upload",
        "share_mods",
        "report_errors",
        "report_untranslatable",
        "propose_terms",
        "ui_locale",
    ];
    const V2_0_TRANSLATION: [&str; 13] = [
        "max_concurrent",
        "batch_size",
        "max_batch_chars",
        "max_refine",
        "use_graph",
        "no_tm",
        "speech_level",
        "term_style",
        "curate_terms",
        "term_questions",
        "reuse_previous",
        "budget_usd",
        "slow",
    ];

    #[test]
    fn the_older_app_still_opens_what_this_one_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workbench.json");
        let mut saved = Preferences {
            installation_id: Uuid::new_v4(),
            private_before_ms: 7,
            ..Preferences::default()
        };
        saved.settings.ai = "anthropic".into();
        saved.settings.preset = Preset::Best;
        saved.settings.auto_apply = false;
        saved.settings.translation.auto_resume = false;
        saved.settings.translation.skip_mods = vec!["jade".into()];
        saved.write(&path).unwrap();

        let file: Value = read_json(&path).unwrap().unwrap();
        let names =
            |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
        for name in names(&file["settings"]) {
            assert!(V2_0.contains(&name.as_str()), "{name} belongs in LATER");
        }
        for name in names(&file["settings"]["translation"]) {
            assert!(
                V2_0_TRANSLATION.contains(&name.as_str()),
                "{name} belongs in LATER"
            );
        }

        let read = Preferences::read(&path).unwrap().unwrap();
        assert_eq!(read.installation_id, saved.installation_id);
        assert_eq!(read.private_before_ms, 7);
        assert_eq!(
            serde_json::to_value(&read.settings).unwrap(),
            serde_json::to_value(&saved.settings).unwrap()
        );
    }

    #[test]
    fn older_and_newer_files_open_with_the_rest_as_it_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workbench.json");
        let id = Uuid::new_v4();
        // 2.0's file, with choices a person made there.
        write_json(
            &path,
            &json!({
                "settings": {"translate_model": "anthropic/claude-haiku-5-5", "auto_upload": false,
                    "translation": {"budget_usd": 7}},
                "installation_id": id,
            }),
        )
        .unwrap();
        let read = Preferences::read(&path).unwrap().unwrap();
        assert_eq!(read.installation_id, id);
        let settings = read.settings;
        assert_eq!(settings.translate_model, "anthropic/claude-haiku-5-5");
        assert_eq!(settings.translation.budget_usd, Some(7));
        assert!(!settings.auto_upload);
        assert_eq!((settings.preset, settings.review), (Preset::Balanced, None));
        assert!(settings.auto_apply && settings.translation.auto_resume);

        write_json(
            &path,
            &json!({"settings": {}, "later": {"ai": "ollama", "moon_phase": 3}, "installation_id": id}),
        )
        .unwrap();
        assert_eq!(
            Preferences::read(&path).unwrap().unwrap().settings.ai,
            "ollama"
        );
    }
}
