//! How wide letters are: the game's own font.

use crate::font::halves;

#[derive(Debug, Default)]
pub(super) struct Fonts;

impl Fonts {
    /// Pixels a line moves on after `c` in `font`, and whether that is sure.
    pub fn width(&self, font: Option<&str>, c: char, bold: bool) -> (f32, bool) {
        let own = |font: &str| matches!(font, "default" | "minecraft:default");
        (halves(c, bold) as f32 / 2.0, font.is_none_or(own))
    }
}
