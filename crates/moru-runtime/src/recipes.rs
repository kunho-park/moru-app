//! `moru.pictures.json`: how to draw a translation's pictures over the ones a
//! player has. What moru.gg takes stands in `contracts/web-api.yaml`.

use std::collections::BTreeMap;

use moru_core::scanner::overrides;
use moru_recipe::{Recipe, Step};
use serde::Serialize;

pub const FILE_NAME: &str = "moru.pictures.json";

const MAX_RECIPES: usize = 2000;
const MAX_BYTES: usize = 8_000_000;
const MAX_LETTERS: usize = 4000;
const MAX_NAME: usize = 204;

#[derive(Debug, Serialize)]
pub struct Recipes {
    version: u8,
    /// By namespace, and there by the path below its assets.
    pictures: BTreeMap<String, BTreeMap<String, Recipe>>,
    /// By the path in the game's folder in small letters: pictures that belong
    /// to no namespace, as those of a menu.
    files: BTreeMap<String, Recipe>,
    #[serde(skip)]
    count: usize,
    #[serde(skip)]
    bytes: usize,
}

impl Default for Recipes {
    fn default() -> Self {
        Recipes {
            version: 1,
            pictures: BTreeMap::new(),
            files: BTreeMap::new(),
            count: 0,
            bytes: 0,
        }
    }
}

impl Recipes {
    /// How many pictures have one, each counted where it lies.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The file.
    pub fn json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a recipe is plain data")
    }

    /// As what a resource pack has at its top; nothing when there is none.
    pub(crate) fn at_top(&self) -> Vec<(&'static str, Vec<u8>)> {
        let file = (!self.is_empty()).then(|| (FILE_NAME, self.json()));
        file.into_iter().collect()
    }

    /// Put in the recipe of the picture that lies at each of `paths`, as a scan
    /// names them. One the site would refuse the upload for, or the game can't
    /// open, is left out. Says whether it is in at least once.
    pub(crate) fn add(
        &mut self,
        paths: impl IntoIterator<Item: AsRef<str>>,
        recipe: &Recipe,
    ) -> bool {
        let is_short = |text: &str| text.chars().count() <= MAX_LETTERS;
        let is_short = |Step { was, new }: &Step| is_short(was) && is_short(&new.text);
        if !recipe.pieces.iter().all(is_short) {
            return false;
        }
        let before = self.count;
        let size = serde_json::to_vec(recipe)
            .expect("a recipe is plain data")
            .len();
        for path in paths {
            let path = path.as_ref();
            let bytes = self.bytes + size + path.len();
            if self.count == MAX_RECIPES || bytes > MAX_BYTES {
                break;
            }
            let (pictures, name) = match overrides::asset(path) {
                Some(asset) => match asset.split_once('/') {
                    Some((of, name)) if can_open(of) && can_open(name) => (
                        self.pictures.entry(of.to_owned()).or_default(),
                        name.to_owned(),
                    ),
                    _ => continue,
                },
                None if path.len() <= MAX_NAME => (&mut self.files, path.to_lowercase()),
                None => continue,
            };
            pictures.insert(name, recipe.clone());
            (self.count, self.bytes) = (self.count + 1, bytes);
        }
        self.count > before
    }
}

/// Whether the game takes this as a part of an asset's name.
fn can_open(name: &str) -> bool {
    let is_plain = |c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'/' | b'-');
    let is_step = |step: &str| !matches!(step, "" | "." | "..");
    name.len() <= MAX_NAME && name.bytes().all(is_plain) && name.split('/').all(is_step)
}

#[cfg(test)]
mod tests {
    use moru_picture::{Colour, Piece, Reading};
    use serde_json::{Value, json};

    use super::*;

    fn recipe() -> Recipe {
        let piece = Piece {
            text: "EXIT 2".into(),
            bounds: [100.0, 200.0, 900.0, 800.0],
            angle: 0.0,
            align: Default::default(),
            role: Default::default(),
            face: Default::default(),
            weight: Default::default(),
            color: Colour([255; 3]),
            outline: None,
            depth: None,
        };
        let reading = Reading {
            about: "a button".into(),
            pieces: vec![piece],
        };
        Recipe::new(b"a file", true, &reading, &[Some("나가기 2")])
    }

    #[test]
    fn a_picture_goes_by_the_name_the_game_has_for_it() {
        let mut recipes = Recipes::default();
        let paths = [
            "mods/ours.jar!/assets/ours/textures/text/notice.png",
            "resourcepacks/On.zip!/assets/theirs/textures/gui/a.png",
            "kubejs/assets/ours/textures/quests/map.png",
            "resources/theirs/textures/gui/b.png",
            "config/openloader/resources/Pack/assets/ours/pages/c.png",
            "config/fancymenu/assets/Exit.png",
            // The game can't open these.
            "mods/ours.jar!/assets/ours/textures/text/two words.png",
            "mods/ours.jar!/assets/ours/textures/Text/notice.png",
        ];
        recipes.add(paths, &recipe());
        assert_eq!(recipes.len(), 6);
        let file: Value = serde_json::from_slice(&recipes.json()).unwrap();
        let names = |value: &Value| -> Vec<String> {
            let names = value.as_object().unwrap().keys();
            names.cloned().collect()
        };
        assert_eq!(names(&file), ["version", "pictures", "files"]);
        assert_eq!(names(&file["pictures"]), ["ours", "theirs"]);
        assert_eq!(
            names(&file["pictures"]["ours"]),
            [
                "pages/c.png",
                "textures/quests/map.png",
                "textures/text/notice.png"
            ]
        );
        assert_eq!(
            names(&file["pictures"]["theirs"]),
            ["textures/gui/a.png", "textures/gui/b.png"]
        );
        assert_eq!(names(&file["files"]), ["config/fancymenu/assets/exit.png"]);
    }

    #[test]
    fn a_recipe_says_what_the_site_takes_and_not_what_was_written() {
        let mut recipes = Recipes::default();
        let path = "kubejs/assets/ours/textures/exit.png".to_owned();
        recipes.add([path], &recipe());
        let file: Value = serde_json::from_slice(&recipes.json()).unwrap();
        assert_eq!(
            file["pictures"]["ours"]["textures/exit.png"],
            json!({
                "of": moru_recipe::hash(b"a file"),
                "coarse": true,
                "pieces": [{
                    "was": "xxxx x", "text": "나가기 2",
                    "box": [100.0, 200.0, 900.0, 800.0], "angle": 0.0, "align": "left",
                    "role": "words", "face": "sans", "weight": "regular",
                    "color": "#ffffff", "outline": null, "depth": null,
                }],
            })
        );
    }

    #[test]
    fn what_the_site_would_refuse_is_left_out() {
        let path = |at: usize| format!("kubejs/assets/ours/textures/{at}.png");
        let mut recipes = Recipes::default();
        let mut long = recipe();
        long.pieces[0].new.text = "가".repeat(MAX_LETTERS + 1);
        assert!(!recipes.add([path(0)], &long));
        assert!(!recipes.add(["kubejs/assets/ours/textures/two words.png"], &recipe()));
        assert!(recipes.is_empty() && recipes.at_top().is_empty());

        let paths: Vec<String> = (0..MAX_RECIPES + 5).map(path).collect();
        recipes.add(&paths, &recipe());
        assert_eq!(recipes.len(), MAX_RECIPES);

        let mut full = recipe();
        full.pieces = vec![full.pieces[0].clone(); 200];
        let mut recipes = Recipes::default();
        recipes.add(&paths, &full);
        assert!((1..MAX_RECIPES).contains(&recipes.len()));
        assert!(recipes.json().len() <= MAX_BYTES + 10_000);
    }
}
