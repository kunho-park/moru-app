//! The yellow lines on the title, of which the game shows one by chance. A
//! resource pack that has any replaces all the game has itself.

use super::{Reasons, Slot, Style};
use crate::world;

pub(super) const PATH: &str = "minecraft/texts/splashes.txt";

/// A line goes by what it says: the place it has in the list means nothing, and
/// another version of the pack may have it elsewhere.
pub(super) fn visit<'a>(
    source: &'a str,
    visit: &mut impl FnMut(&str, Slot<'a>) -> Result<(), String>,
) -> Result<(), String> {
    for line in source.lines().map(str::trim) {
        if line.contains(char::is_alphabetic) && !world::is_games(line) {
            let key = format!("splash.{:016x}", crate::lock::hash(line.as_bytes()));
            visit(&key, Slot::plain(line, Style::Whole))?;
        }
    }
    Ok(())
}

pub(super) fn check(target: &str, reasons: &mut Reasons) {
    if target.contains(['\r', '\n']) {
        reasons.line_break();
    }
}
