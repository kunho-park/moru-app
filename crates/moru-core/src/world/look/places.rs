//! What stands in the world or lies in someone's hand: signs, books, items
//! and text in the air.

use std::ops::Range;

use super::draw::{BLACK, Drawing, GRAY, Scene, TOOLTIP_LINE, WHITE, index, some};
use super::layout::{Letters, Paint};
use super::runs::{Run, Said, Style};
use super::sketch::{Dye, Frame, Panel, Stands};
use super::{Line, Look};
use crate::world::blocks;
use crate::world::nbt::Tag;

/// Java 1.14, the first with signs of other wood than oak.
const WOODS: i32 = 1952;
const SIGN: (u32, u32) = (90, 10);
const HANGING_SIGN: (u32, u32) = (60, 9);
const SIGN_LINES: usize = 4;
/// A page, and how many lines of it there is room for.
const PAGE: (u32, u32) = (114, 9);
const PAGE_LINES: usize = 128 / 9;
const DISPLAY_LINE: u32 = 10;

const LORE: u32 = 0xaa_00aa;
/// Around black letters that glow.
const PALE: u32 = 0xf0_ebcc;

/// What each dye makes of a sign's text.
const DYES: [(&str, u32); 16] = [
    ("white", 0xff_ffff),
    ("orange", 0xff_681f),
    ("magenta", 0xff_00ff),
    ("light_blue", 0x9a_c0cd),
    ("yellow", 0xff_ff00),
    ("lime", 0xbf_ff00),
    ("pink", 0xff_69b4),
    ("gray", 0x80_8080),
    ("light_gray", 0xd3_d3d3),
    ("cyan", 0x00_ffff),
    ("purple", 0xa0_20f0),
    ("blue", 0x00_00ff),
    ("brown", 0x8b_4513),
    ("green", 0x00_ff00),
    ("red", 0xff_0000),
    ("black", BLACK),
];

impl<'d> Drawing<'d> {
    /// What block the thing around a sign's text is, when the document says
    /// so beside it.
    pub(super) fn block(&self, scene: Scene<'_>, bytes: &[u8]) -> Option<String> {
        let thing = scene.around()?;
        let Frame::Thing { block, .. } = &thing.frame else {
            return None;
        };
        if block.is_some() || !self.region || thing.inside.is_some() {
            return block.clone();
        }
        blocks::name_at(Tag::root(bytes).ok()?, scene.sketch().at?)
    }

    pub(super) fn sign(&mut self, scene: Scene<'_>, block: &str, back: bool, dye: &Dye) -> Look {
        let block = block.strip_prefix("minecraft:").unwrap_or(block);
        let hanging = block.contains("hanging_sign");
        let name = dye.color.as_deref().unwrap_or("black");
        let known = DYES.iter().find(|(own, _)| *own == name);
        let color = known.map_or(BLACK, |(_, color)| *color);
        let dark = [16, 8, 0].map(|shift| ((color >> shift & 0xff) * 2 / 5) << shift);
        let dark = dark.iter().sum();
        let (color, outline) = match (dye.glowing, color) {
            (false, _) => (dark, None),
            (true, BLACK) => (BLACK, Some(PALE)),
            (true, color) => (color, Some(dark)),
        };
        let (width, line_height) = if hanging { HANGING_SIGN } else { SIGN };
        let mut lines = Vec::with_capacity(SIGN_LINES);
        for line in 0..SIGN_LINES {
            lines.push(match scene.words(Stands::Line(line)) {
                Some((words, own)) => {
                    let paint = Paint::plain(color);
                    let letters = self.letters(words, own, &paint, scene.answers);
                    self.first_line(&letters, width)
                }
                None => Line {
                    width: Some(0.0),
                    ..Line::default()
                },
            });
        }
        Look::Sign {
            wood: wood(block, self.version),
            hanging,
            wall: block.contains("wall_"),
            back,
            dye: name.to_owned(),
            glowing: dye.glowing,
            outline: outline.map(|color| format!("#{color:06x}")),
            width,
            line_height,
            lines,
        }
    }

    /// What a sign shows of a line: as much as goes on the first one the game
    /// breaks it into, in the middle.
    fn first_line(&mut self, letters: &Letters<'_>, room: u32) -> Line {
        let shown = letters.split(room as f32).into_iter().next();
        let shown = shown.map_or(0..0, |(range, _): (Range<usize>, _)| range);
        let width = letters.width(shown.clone()).ceil() as u32;
        let x = f32::from(room as u16 / 2) - f32::from(width as u16 / 2);
        let x = letters.is_known(shown.clone()).then_some(x);
        let rows = &mut self.rows;
        let mut row_of = |row| index(rows, row);
        let line = letters.line(shown.clone(), x, &mut row_of);
        let end = x.zip(line.width).map(|(x, width)| x + width);
        let cut = shown.end..letters.len();
        Line {
            cut: letters.spans(cut, end, &mut row_of),
            ..line
        }
    }

    pub(super) fn book(
        &mut self,
        scene: Scene<'_>,
        stands: Stands,
        (signed, generation, pages): (bool, u8, usize),
    ) -> Look {
        let mut cover = |stands, color| {
            let (words, own) = scene.words(stands)?;
            let letters = self.letters(words, own, &Paint::plain(color), scene.answers);
            Some(self.line(&letters))
        };
        let (title, author) = (cover(Stands::Title, WHITE), cover(Stands::Author, GRAY));
        let page = match stands {
            Stands::Page(page) => Some(page),
            _ => None,
        };
        let (width, line_height) = PAGE;
        let mut lines = match page.and_then(|page| scene.words(Stands::Page(page))) {
            Some((words, own)) => {
                let letters = self.letters(words, own, &Paint::plain(BLACK), scene.answers);
                self.lines(&letters, width as f32)
            }
            None => Vec::new(),
        };
        let over = lines.split_off(lines.len().min(PAGE_LINES));
        Look::Book {
            signed,
            title,
            author,
            generation,
            page,
            pages,
            width,
            line_height,
            lines,
            over,
        }
    }

    pub(super) fn display(&mut self, letters: &Letters<'_>, panel: &Panel) -> Look {
        let [alpha, red, green, blue] = panel.background.to_be_bytes();
        Look::Display {
            width: panel.width,
            line_height: DISPLAY_LINE,
            align: panel.align,
            background: (alpha > 0).then(|| format!("#{red:02x}{green:02x}{blue:02x}{alpha:02x}")),
            opacity: panel.opacity,
            shadow: panel.shadow,
            see_through: panel.see_through,
            lines: self.aligned(letters, panel.width, panel.align),
        }
    }

    pub(super) fn item(
        &mut self,
        scene: Scene<'_>,
        id: &str,
        (rarity, enchanted): (Option<&str>, bool),
    ) -> Look {
        let color = Rarity::of(id, rarity).with(enchanted).color();
        // The one someone gave it is in italics.
        let names = [
            (Stands::Name, Paint::italic(color)),
            (Stands::ItemName, Paint::plain(color)),
        ];
        let name = names.into_iter().find_map(|(stands, paint)| {
            let (words, own) = scene.words(stands)?;
            Some(self.letters(words, own, &paint, scene.answers))
        });
        let name = name
            .or_else(|| self.head(scene, color))
            .or_else(|| self.games_name(id, color, scene));
        let name = name.map(|letters| self.line(&letters));
        let mut lore = self.told(scene, Stands::Description, GRAY);
        let above = lore.len();
        while let Some((words, own)) = scene.words(Stands::Line(lore.len() - above)) {
            let letters = self.letters(words, own, &Paint::italic(LORE), scene.answers);
            lore.push(self.line(&letters));
        }
        lore.extend(self.told(scene, Stands::Modifier, WHITE));
        Look::Item {
            id: some(id),
            name,
            lore,
            line_height: TOOLTIP_LINE,
        }
    }

    /// The lines of a tooltip that stand so.
    fn told(&mut self, scene: Scene<'_>, stands: Stands, color: u32) -> Vec<Line> {
        let texts = scene.texts().filter(|(words, _)| words.stands == stands);
        let lines = texts.map(|(words, own)| {
            let letters = self.letters(words, own, &Paint::plain(color), scene.answers);
            self.line(&letters)
        });
        lines.collect()
    }

    /// What a head is called by whose it is.
    fn head(&self, scene: Scene<'_>, color: u32) -> Option<Letters<'d>> {
        let (words, own) = scene.words(Stands::Owner)?;
        let run = Run {
            said: Said::Translation {
                key: "block.minecraft.player_head.named".to_owned(),
                fallback: Some(("%s's Head".to_owned(), usize::MAX)),
                with: vec![words.runs.shown.clone()],
            },
            style: Style::default(),
            at: usize::MAX,
        };
        let origins = self.origins(words, own, scene.answers);
        let mut letters = Letters::new(self.fonts);
        let paint = Paint::plain(color);
        self.write(&mut letters, &[run], &paint, &origins, scene.answers);
        Some(letters)
    }

    /// What the game calls an item nobody named.
    fn games_name(&self, id: &str, color: u32, scene: Scene<'_>) -> Option<Letters<'d>> {
        let is_said = |key: &String| self.said(key, scene.answers.is_some()).is_some();
        let keys = ["item", "block"].map(|kind| format!("{kind}.minecraft.{id}"));
        let key = keys.into_iter().find(is_said)?;
        let mut letters = Letters::new(self.fonts);
        self.translation(&mut letters, &key, &Paint::plain(color), scene.answers);
        Some(letters)
    }
}

/// How rare an item is, which is the colour of its name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rarity {
    Common,
    Uncommon,
    Rare,
    Epic,
}

impl Rarity {
    /// As the item `id` says itself, or as the game has it.
    pub fn of(id: &str, own: Option<&str>) -> Self {
        let own = own.map(|own| own.trim_start_matches("minecraft:"));
        match own {
            Some("common") => return Rarity::Common,
            Some("uncommon") => return Rarity::Uncommon,
            Some("rare") => return Rarity::Rare,
            Some("epic") => return Rarity::Epic,
            _ => {}
        }
        if id.ends_with("_pottery_sherd") {
            return Rarity::Uncommon;
        }
        let kinds = [
            (EPIC.as_slice(), Rarity::Epic),
            (&RARE, Rarity::Rare),
            (&UNCOMMON, Rarity::Uncommon),
        ];
        let known = kinds.into_iter().find(|(ids, _)| ids.contains(&id));
        known.map_or(Rarity::Common, |(_, rarity)| rarity)
    }

    /// An enchanted one is rarer.
    fn with(self, enchanted: bool) -> Self {
        match (enchanted, self) {
            (false, own) => own,
            (true, Rarity::Common | Rarity::Uncommon) => Rarity::Rare,
            (true, Rarity::Rare | Rarity::Epic) => Rarity::Epic,
        }
    }

    pub fn color(self) -> u32 {
        match self {
            Rarity::Common => WHITE,
            Rarity::Uncommon => 0xff_ff55,
            Rarity::Rare => 0x55_ffff,
            Rarity::Epic => 0xff_55ff,
        }
    }
}

/// As Java 26.3 has them.
const EPIC: [&str; 19] = [
    "barrier",
    "chain_command_block",
    "command_block",
    "command_block_minecart",
    "debug_stick",
    "dragon_egg",
    "dragon_head",
    "elytra",
    "heavy_core",
    "jigsaw",
    "knowledge_book",
    "light",
    "mace",
    "repeating_command_block",
    "silence_armor_trim_smithing_template",
    "structure_block",
    "structure_void",
    "test_block",
    "test_instance_block",
];

const RARE: [&str; 18] = [
    "beacon",
    "enchanted_book",
    "enchanted_golden_apple",
    "eye_armor_trim_smithing_template",
    "flow_banner_pattern",
    "guster_banner_pattern",
    "mojang_banner_pattern",
    "music_disc_creator",
    "music_disc_lava_chicken",
    "music_disc_otherside",
    "music_disc_pigstep",
    "nether_star",
    "skull_banner_pattern",
    "spire_armor_trim_smithing_template",
    "trident",
    "vex_armor_trim_smithing_template",
    "ward_armor_trim_smithing_template",
    "wither_skeleton_skull",
];

const UNCOMMON: [&str; 55] = [
    "bolt_armor_trim_smithing_template",
    "chainmail_boots",
    "chainmail_chestplate",
    "chainmail_helmet",
    "chainmail_leggings",
    "coast_armor_trim_smithing_template",
    "conduit",
    "creeper_banner_pattern",
    "creeper_head",
    "disc_fragment_5",
    "dragon_breath",
    "dune_armor_trim_smithing_template",
    "echo_shard",
    "experience_bottle",
    "flow_armor_trim_smithing_template",
    "goat_horn",
    "heart_of_the_sea",
    "host_armor_trim_smithing_template",
    "music_disc_11",
    "music_disc_13",
    "music_disc_5",
    "music_disc_blocks",
    "music_disc_bounce",
    "music_disc_cat",
    "music_disc_chirp",
    "music_disc_creator_music_box",
    "music_disc_far",
    "music_disc_mall",
    "music_disc_mellohi",
    "music_disc_precipice",
    "music_disc_relic",
    "music_disc_stal",
    "music_disc_strad",
    "music_disc_tears",
    "music_disc_wait",
    "music_disc_ward",
    "nautilus_shell",
    "netherite_upgrade_smithing_template",
    "ominous_bottle",
    "piglin_banner_pattern",
    "piglin_head",
    "player_head",
    "raiser_armor_trim_smithing_template",
    "recovery_compass",
    "rib_armor_trim_smithing_template",
    "sentry_armor_trim_smithing_template",
    "shaper_armor_trim_smithing_template",
    "skeleton_skull",
    "sniffer_egg",
    "snout_armor_trim_smithing_template",
    "tide_armor_trim_smithing_template",
    "totem_of_undying",
    "wayfinder_armor_trim_smithing_template",
    "wild_armor_trim_smithing_template",
    "zombie_head",
];

/// The wood of a sign by its block. One that is only called a sign is of oak
/// while there is no other.
fn wood(block: &str, version: i32) -> Option<String> {
    let suffixes = ["_wall_hanging_sign", "_hanging_sign", "_wall_sign", "_sign"];
    let mut woods = suffixes
        .iter()
        .filter_map(|suffix| block.strip_suffix(suffix));
    match woods.next() {
        Some("hanging") => None,
        Some("standing" | "wall") => Some("oak".to_owned()),
        Some(wood) => Some(wood.to_owned()),
        None => (version < WOODS).then(|| "oak".to_owned()),
    }
}
