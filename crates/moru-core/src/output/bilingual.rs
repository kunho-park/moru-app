//! Bilingual packs append the original only to short display names, never to prose or formatted strings.

use crate::glossary::miner::{clean_text, is_name_value};
use crate::placeholder;

fn prose(word: &str) -> bool {
    matches!(
        word,
        "body"
            | "chapter_subtitle"
            | "comment"
            | "desc"
            | "descr"
            | "description"
            | "descriptions"
            | "detail"
            | "details"
            | "flavor"
            | "flavour"
            | "help"
            | "hint"
            | "info"
            | "line"
            | "lore"
            | "message"
            | "msg"
            | "note"
            | "para"
            | "paragraph"
            | "quest_desc"
            | "quest_subtitle"
            | "subtitle"
            | "subtitles"
            | "summary"
            | "text"
            | "tooltip"
            | "tooltips"
            | "warning"
    )
}
fn document(word: &str) -> bool {
    matches!(
        word,
        "book"
            | "books"
            | "chapter"
            | "chapters"
            | "entries"
            | "entry"
            | "guide"
            | "guides"
            | "journal"
            | "lexicon"
            | "manual"
            | "manuals"
            | "page"
            | "pages"
            | "patchouli"
            | "tome"
            | "tomes"
    )
}
fn display_name(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let key = key
        .rsplit_once("::jsonseg[")
        .filter(|(_, n)| {
            n.strip_suffix(']')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
        .map_or(key.as_str(), |(base, _)| base);
    let mut parts = key
        .split(['.', '/', ':'])
        .filter(|part| !part.is_empty())
        .peekable();
    let Some(head) = parts.next() else {
        return false;
    };
    if !matches!(
        head,
        "attribute"
            | "banner_pattern"
            | "biome"
            | "block"
            | "creative_tab"
            | "creativetab"
            | "dimension"
            | "effect"
            | "enchantment"
            | "entity"
            | "fluid"
            | "instrument"
            | "item"
            | "item_group"
            | "itemgroup"
            | "jukebox_song"
            | "material"
            | "mob_effect"
            | "painting"
            | "potion"
            | "spell"
            | "structure"
            | "tile"
            | "trim_material"
            | "trim_pattern"
            | "villager"
    ) {
        return false;
    }
    while let Some(mut part) = parts.next() {
        while let Some((stem, n)) = part.rsplit_once('[')
            && n.strip_suffix(']')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        {
            part = stem;
        }
        let no_number = part.trim_end_matches(|c: char| c.is_ascii_digit());
        if no_number.len() != part.len() {
            part = no_number.trim_end_matches([' ', '_', '-']);
        }
        let tail = part
            .rsplit(|c: char| c == '_' || c == '-' || c.is_whitespace())
            .next()
            .unwrap_or(part);
        if prose(part)
            || prose(tail)
            || (parts.peek().is_some() && (document(part) || document(tail)))
        {
            return false;
        }
    }
    true
}

/// `None` means keep the original translation byte-for-byte. The returned text is never put in the TM or the canonical lock.
pub fn annotated(key: &str, source: &str, translated: &str) -> Option<String> {
    let target = translated.trim_end();
    if source.is_empty() || target.trim_start().is_empty() || !display_name(key) {
        return None;
    }
    const BRACKETS: [char; 8] = ['(', ')', '[', ']', '（', '）', '【', '】'];
    if source.contains(BRACKETS)
        || target.contains(BRACKETS)
        || placeholder::has_placeholder(source)
        || placeholder::has_placeholder(target)
    {
        return None;
    }
    let source = clean_text(source);
    let len = source.chars().count();
    if !(3..=32).contains(&len)
        || len + 3 + target.chars().count() > 64
        || !is_name_value(&source)
        || clean_text(target).to_lowercase() == source.to_lowercase()
    {
        return None;
    }
    Some(format!("{target} ({source})"))
}

#[cfg(test)]
mod tests {
    use super::annotated;
    #[test]
    fn searchable_names_only() {
        assert_eq!(
            annotated(
                "item.minecraft.knowledge_book",
                "Wissensbuch",
                "Knowledge Book"
            )
            .as_deref(),
            Some("Knowledge Book (Wissensbuch)")
        );
        for key in [
            "item.x.slot_description",
            "item.x.guide.page2",
            "item.x.lore[1]",
            "subtitles.entity.cow.milk",
            "item.x.tooltip_3",
        ] {
            assert_eq!(annotated(key, "Magic Wand", "지팡이"), None, "{key}");
        }
        for (src, dst) in [
            ("§aOrb", "구슬"),
            ("Glas %s", "Glass %s"),
            ("Stone", "Stone"),
            ("Stone", "돌 (Stone)"),
        ] {
            assert_eq!(annotated("item.x.orb", src, dst), None);
        }
    }
}
