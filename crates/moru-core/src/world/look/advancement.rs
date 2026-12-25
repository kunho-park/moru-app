//! An advancement: the note at the top right when someone makes it, and what
//! its box in the list of advancements says.
//! https://minecraft.wiki/w/Advancement

use std::ops::Range;

use super::draw::{Drawing, Scene, WHITE};
use super::layout::{Letters, Paint};
use super::sketch::item_id;
use super::{Line, Look};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::Parse;
use crate::world::visit::id_of;

/// What a line of the note has room for.
const NOTE: u32 = 125;
/// The same for the title in the box, which is at least so wide.
const TITLE: f32 = 163.0;
const LEAST: f32 = 80.0;
/// The box has this beside the title: its icon, and some room.
const ICON: f32 = 29.0;
/// How much more or less than that much room the game tries for lines that
/// fill it.
const TRIES: [f32; 5] = [0.0, 10.0, -10.0, 25.0, -25.0];
const GREEN: u32 = 0x55_ff55;
const DARK_PURPLE: u32 = 0xaa_00aa;

/// What an advancement shows, with where its texts start in the file.
#[derive(Clone, Debug)]
pub(in crate::world) struct Shown {
    frame: String,
    icon: Option<String>,
    title: Option<usize>,
    description: Option<usize>,
    /// How many things it takes.
    steps: usize,
}

impl Shown {
    pub fn of<N: Node>(advancement: N) -> Parse<Self> {
        let [display, criteria, requirements] =
            advancement.fields(["display", "criteria", "requirements"])?;
        let [frame, icon, title, description] = match display {
            Some(display) => display.fields(["frame", "icon", "title", "description"])?,
            None => [None; 4],
        };
        let mut steps = 0;
        match (requirements, criteria) {
            (Some(all), _) => all.items(&mut |_| {
                steps += 1;
                Ok(())
            })?,
            (None, Some(all)) => all.members(&mut |_, _| {
                steps += 1;
                Ok(())
            })?,
            (None, None) => {}
        }
        Ok(Shown {
            frame: id_of(&frame)?.unwrap_or_else(|| "task".to_owned()),
            icon: icon.map(item_id).transpose()?.flatten(),
            title: title.map(N::start),
            description: description.map(N::start),
            steps,
        })
    }
}

impl Drawing<'_> {
    pub(super) fn advancement(&mut self, scene: Scene<'_>, shown: &Shown) -> Look {
        let mut title = Letters::new(self.fonts);
        self.put(&mut title, scene, shown.title, &Paint::plain(WHITE));
        let mut description = Letters::new(self.fonts);
        let color = match shown.frame.as_str() {
            "challenge" => DARK_PURPLE,
            _ => GREEN,
        };
        let paint = Paint::plain(color);
        self.put(&mut description, scene, shown.description, &paint);
        let (lines, width) = self.in_box(&title, &description, shown.steps);
        let icon = shown.icon.as_deref();
        Look::Advancement {
            frame: shown.frame.clone(),
            icon: icon.map(|id| id.trim_start_matches("minecraft:").to_owned()),
            title: self.lines(&title, NOTE as f32),
            width: NOTE,
            description: lines,
            description_width: width,
        }
    }

    /// The lines of the description in the box, and how wide that is.
    fn in_box(
        &mut self,
        title: &Letters<'_>,
        description: &Letters<'_>,
        steps: usize,
    ) -> (Vec<Line>, u32) {
        let widest = |letters: &Letters<'_>, room: f32| {
            let lines = letters.split(room).into_iter();
            let widths = lines.map(|(line, _): (Range<usize>, _)| letters.width(line));
            widths.fold(0.0, f32::max)
        };
        let mut room = ICON + widest(title, TITLE).ceil().max(LEAST);
        if steps > 1 {
            let mut count = Letters::new(self.fonts);
            count.piece(
                &format!("{steps}/{steps}"),
                &Paint::plain(WHITE),
                None,
                None,
            );
            room += count.width(0..count.len()).ceil() + 8.0;
        }
        let mut best = (f32::INFINITY, room);
        for less in TRIES {
            let off = (widest(description, room - less) - room).abs();
            if off < best.0 {
                best = (off, room - less);
            }
            if off <= 10.0 {
                break;
            }
        }
        let width = room.max(widest(description, best.1).ceil());
        (self.lines(description, best.1), width as u32)
    }
}
