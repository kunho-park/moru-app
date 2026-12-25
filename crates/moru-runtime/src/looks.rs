//! How the rows of a job's map look in the game, with what its review has now
//! and what a person is typing.

use std::collections::HashMap;
use std::path::Path;

use moru_core::world::look::{Looks, RowLook};
use moru_translate::JobDir;
use moru_translate::review::{Review, ReviewFilter};
use serde::Deserialize;

/// A row's text that its review doesn't have yet.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub file: String,
    pub key: String,
    pub text: String,
}

/// A job's map, open for as long as someone goes through its rows.
pub struct MapLooks {
    looks: Looks,
    /// By list and key, as the review had them at `stamp`.
    texts: HashMap<String, HashMap<String, String>>,
    stamp: Option<String>,
}

impl MapLooks {
    pub fn open(job: &JobDir) -> Result<Self, String> {
        let record = &job.record;
        Ok(MapLooks {
            looks: Looks::open(Path::new(&record.modpack), &record.source, &record.target)?,
            texts: HashMap::new(),
            stamp: None,
        })
    }

    /// The row `key` of `file` in its first places: as the map has it, and
    /// with the job's translations and `drafts` instead of them.
    pub fn of(
        &mut self,
        job: &JobDir,
        file: &str,
        key: &str,
        drafts: &[Draft],
    ) -> Result<RowLook, String> {
        self.read(job)?;
        let texts = &self.texts;
        let translated = |file: &str, key: &str| {
            let mut drafts = drafts.iter();
            let draft = drafts.find(|draft| draft.file == file && draft.key == key);
            match draft {
                Some(draft) => Some(draft.text.as_str()),
                None => texts.get(file)?.get(key).map(String::as_str),
            }
        };
        let look = self.looks.of(file, key, &translated)?;
        look.ok_or_else(|| "look-gone: The map has no such row any more.".to_owned())
    }

    /// Take the review's texts, unless they are the same as last time.
    fn read(&mut self, job: &JobDir) -> Result<(), String> {
        let review = Review::new(job);
        let stamp = review.stamp().map_err(|error| error.to_string())?;
        if stamp.is_some() && stamp == self.stamp {
            return Ok(());
        }
        let rows = review.list(ReviewFilter::default());
        self.texts.clear();
        for row in rows.map_err(|error| error.to_string())? {
            // A text that failed a check is one to look at.
            if let Some(text) = row.translated_text {
                let texts = self.texts.entry(row.id.file).or_default();
                texts.insert(row.id.key, text);
            }
        }
        self.stamp = stamp;
        Ok(())
    }
}
