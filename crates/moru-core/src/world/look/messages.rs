//! What commands show players: chat, titles, boss bars, a line of the
//! scoreboard.

use regex::bytes::Regex;

use super::draw::{Drawing, GRAY, Scene, WHITE};
use super::layout::{Letters, Paint};
use super::runs::{Value, ValueKind};
use super::sketch::{Frame, Words};
use super::{Look, board};
use crate::world::place::option;

const CHAT: (u32, u32) = (320, 9);
/// A line of chat that goes on begins with a space.
const INDENT: f32 = 4.0;
const RED: u32 = 0xff_5555;

impl Drawing<'_> {
    pub(super) fn message(
        &mut self,
        scene: Scene<'_>,
        (words, own): (&Words, &Words),
        bytes: &[u8],
    ) -> Look {
        let Frame::Message {
            key, runner, bar, ..
        } = &scene.sketch().frame
        else {
            unreachable!("asked for one");
        };
        let answers = scene.answers;
        let origins = self.origins(words, own, answers);
        let mut letters = Letters::new(self.fonts);
        let paint = self.speaks(&mut letters, key, runner.as_deref());
        if matches!(key.as_str(), "suffix" | "old_suffix") {
            letters.piece("Player", &paint, None, Some(board::anyone()));
        }
        self.write(&mut letters, &words.runs.shown, &paint, &origins, answers);
        match key.as_str() {
            "tellraw" | "say" | "me" | "tell" | "teammsg" | "tm" => {
                let (width, line_height) = CHAT;
                let start = |_, goes_on| Some(if goes_on { INDENT } else { 0.0 });
                Look::Chat {
                    width,
                    line_height,
                    lines: self.lines_from(&letters, width as f32, start),
                }
            }
            "title" | "subtitle" => {
                let own = self.line(&letters);
                let other = self.partner(key).and_then(|place| {
                    let (words, own) = scene.at(place).texts().next()?;
                    let letters = self.letters(words, own, &Paint::plain(WHITE), answers);
                    Some(self.line(&letters))
                });
                let (title, subtitle) = match key.as_str() {
                    "title" => (Some(own), other),
                    _ => (other, Some(own)),
                };
                Look::Title { title, subtitle }
            }
            "actionbar" => Look::ActionBar {
                line: self.line(&letters),
            },
            "bossbar" => {
                let set = |what| bar_is_set(bytes, bar.as_deref()?, what);
                let (color, overlay) = (set("color"), set("style"));
                self.boss_bar(&letters, color, overlay)
            }
            "objective" | "old_name" => self.listed((letters, true), Vec::new()),
            "score" => {
                let none = (Letters::new(self.fonts), false);
                let around = scene.around().map(|around| &around.frame);
                if matches!(around, Some(Frame::Number)) {
                    let mut name = Letters::new(self.fonts);
                    name.piece("Player", &paint, None, Some(board::anyone()));
                    return self.listed(none, vec![(name, Some(letters))]);
                }
                let mut score = Letters::new(self.fonts);
                let site = self.number.and_then(|number| self.document.site(number));
                let of = site.and_then(|site| site.score.as_ref());
                let value = Value {
                    kind: ValueKind::Score,
                    name: of.map_or(String::new(), |score| score.objective.clone()),
                };
                score.piece("0", &Paint::plain(RED), None, Some(value));
                self.listed(none, vec![(letters, Some(score))])
            }
            "prefix" | "old_prefix" => {
                letters.piece("Player", &paint, None, Some(board::anyone()));
                self.of_player(&letters)
            }
            "suffix" | "old_suffix" => self.of_player(&letters),
            _ => self.text(&letters),
        }
    }

    pub(super) fn boss_bar(
        &mut self,
        letters: &Letters<'_>,
        color: Option<String>,
        overlay: Option<String>,
    ) -> Look {
        Look::BossBar {
            line: self.line(letters),
            color: color.unwrap_or_else(|| "white".to_owned()),
            overlay: overlay.unwrap_or_else(|| "progress".to_owned()),
        }
    }

    /// The subtitle the same people get with a title, or the title they get
    /// with a subtitle. A title shows with what was said last as its subtitle,
    /// and one that is said while it shows comes below it too.
    fn partner(&self, key: &str) -> Option<usize> {
        let all = &self.document.sketches().all;
        let place = self.asked.place;
        let asked = &all[place];
        let Frame::Message { to, when, .. } = &asked.frame else {
            return None;
        };
        // `true` for the other one, `false` for another of the same.
        let is_other = |at: usize| match &all[at].frame {
            Frame::Message {
                key: own,
                to: whom,
                when: then,
                ..
            } if matches!(own.as_str(), "title" | "subtitle") && whom == to => {
                // Each of several subtitles may have a condition of its own
                // before the one title that shows them.
                let within = |a: &[String], b: &[String]| a.iter().all(|one| b.contains(one));
                let together = self.region || within(then, when) || within(when, then);
                together.then_some(own != key)
            }
            _ => None,
        };
        if self.region {
            // Command blocks that touch run one after the other.
            let touches = |at: usize| {
                all[at].at.zip(asked.at).is_some_and(|(a, b)| {
                    let far = (0..3).map(|axis| a[axis].abs_diff(b[axis]));
                    far.sum::<u32>() == 1
                })
            };
            let blocks = 0..all.len();
            let mut others = blocks.filter(|at| is_other(*at) == Some(true) && touches(*at));
            let other = others.next();
            return other.filter(|_| others.next().is_none());
        }
        let nearest = |before: bool| {
            let count = if before { place } else { all.len() - place - 1 };
            let mut places = (1..=count).map(|far| match before {
                true => place - far,
                false => place + far,
            });
            let (at, other) = places.find_map(|at| Some((at, is_other(at)?)))?;
            other.then_some(at)
        };
        let before = key == "title";
        nearest(before).or_else(|| nearest(!before))
    }

    /// Who chat says a line is from, which goes in front of it, and how the
    /// line looks.
    fn speaks(&self, letters: &mut Letters<'_>, key: &str, runner: Option<&str>) -> Paint {
        let paint = match key {
            "tell" => Paint::italic(GRAY),
            _ => Paint::plain(WHITE),
        };
        let name = match runner {
            Some(runner) => option(runner, "name").unwrap_or(runner),
            None if self.region => "@",
            None => "Server",
        };
        let value = |name: &str| {
            Some(Value {
                kind: ValueKind::Selector,
                name: name.to_owned(),
            })
        };
        let who = runner.unwrap_or("@s");
        let (before, after) = match key {
            "say" => ("[", "] "),
            "me" => ("* ", " "),
            "tell" => ("", " whispers to you: "),
            "teammsg" | "tm" => ("<", "> "),
            _ => return paint,
        };
        letters.piece(before, &paint, None, None);
        letters.piece(name, &paint, None, value(who));
        letters.piece(after, &paint, None, None);
        paint
    }
}

/// What the commands of a document make of the boss bar `id`: its `color` or
/// its `style`.
fn bar_is_set(bytes: &[u8], id: &str, what: &str) -> Option<String> {
    let id = regex::escape(id.strip_prefix("minecraft:").unwrap_or(id));
    let set = format!(r"bossbar set (?:minecraft:)?{id} {what} ([a-z_0-9]+)");
    let found = Regex::new(&set).ok()?.captures(bytes)?;
    Some(String::from_utf8_lossy(&found[1]).into_owned())
}
