//! The scoreboard: the list at the right of the screen, and what players of a
//! team have around their names.
//! https://minecraft.wiki/w/Scoreboard

use std::cmp::Reverse;
use std::collections::HashMap;

use super::draw::{Drawing, Scene, WHITE};
use super::layout::{Letters, Origin, Paint};
use super::runs::{Style, Value, ValueKind, color_of};
use super::{Entry, Look, Named};
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::Parse;
use crate::world::nbt::Tag;
use crate::world::visit::{below_names, on_the_sidebar};

/// So many names have room on the sidebar.
const LINES: usize = 15;
const LINE_HEIGHT: u32 = 9;
/// The `: ` that has room between a name and its score.
const GAP: f32 = 6.0;
/// Scores end this much to the right of the names' room.
const EDGE: f32 = 2.0;
const RED: u32 = 0xff_5555;

/// What the file of the scoreboard says, with where its texts start.
#[derive(Clone, Debug, Default)]
pub(in crate::world) struct Scoreboard {
    objectives: Vec<Objective>,
    teams: Vec<Team>,
    scores: Vec<Score>,
    /// The objectives on the sidebar, and those below the names of players.
    sidebar: Vec<String>,
    below: Vec<String>,
}

#[derive(Clone, Debug)]
struct Objective {
    id: String,
    title: Option<usize>,
    number: Option<Number>,
}

/// What stands for a score.
#[derive(Clone, Debug)]
enum Number {
    Blank,
    Styled(Style),
    /// A text of its own, which starts there.
    Fixed(usize),
}

#[derive(Clone, Debug)]
struct Team {
    color: Option<u32>,
    prefix: Option<usize>,
    suffix: Option<usize>,
    /// Who is in it, and where that says so.
    members: Vec<(String, usize)>,
}

#[derive(Clone, Debug)]
struct Score {
    objective: String,
    holder: String,
    at: usize,
    value: i64,
    /// What stands for the name.
    display: Option<usize>,
    number: Option<Number>,
}

impl Scoreboard {
    pub fn of(data: Tag<'_>) -> Parse<Self> {
        let text = |tag: Option<Tag<'_>>| {
            let text = tag.and_then(Tag::string).unwrap_or_default();
            text.into_owned()
        };
        let [objectives, teams, scores, slots] =
            data.fields(["Objectives", "Teams", "PlayerScores", "DisplaySlots"])?;
        let mut board = Scoreboard::default();
        for (slot, objective) in slots.into_iter().flat_map(Tag::compound) {
            let shown = match slot {
                slot if on_the_sidebar(slot) => &mut board.sidebar,
                slot if below_names(slot) => &mut board.below,
                _ => continue,
            };
            shown.push(text(Some(objective)));
        }
        for objective in objectives.into_iter().flat_map(Tag::list) {
            let [id, title, format] = objective.fields(["Name", "DisplayName", "format"])?;
            board.objectives.push(Objective {
                id: text(id),
                title: title.map(Tag::start),
                number: Number::of(format)?,
            });
        }
        for team in teams.into_iter().flat_map(Tag::list) {
            let [color, prefix, suffix, members] = team.fields([
                "TeamColor",
                "MemberNamePrefix",
                "MemberNameSuffix",
                "Players",
            ])?;
            let members = members.into_iter().flat_map(Tag::list);
            board.teams.push(Team {
                color: color_of(&text(color)),
                prefix: prefix.map(Tag::start),
                suffix: suffix.map(Tag::start),
                members: members.map(|who| (text(Some(who)), who.start())).collect(),
            });
        }
        for score in scores.into_iter().flat_map(Tag::list) {
            let [holder, objective, value, display, format] =
                score.fields(["Name", "Objective", "Score", "display", "format"])?;
            board.scores.push(Score {
                objective: text(objective),
                holder: text(holder),
                at: holder.map_or(0, Tag::start),
                value: value.and_then(Tag::number).unwrap_or(0),
                display: display.map(Tag::start),
                number: Number::of(format)?,
            });
        }
        Ok(board)
    }
}

impl Number {
    fn of(format: Option<Tag<'_>>) -> Parse<Option<Self>> {
        let Some(format) = format else {
            return Ok(None);
        };
        let [kind, value] = format.fields(["type", "value"])?;
        let kind = kind.and_then(Tag::string).unwrap_or_default();
        Ok(match (kind.trim_start_matches("minecraft:"), value) {
            ("blank", _) => Some(Number::Blank),
            ("fixed", Some(value)) => Some(Number::Fixed(value.start())),
            ("styled", _) => Some(Number::Styled(Style::of(format)?)),
            _ => None,
        })
    }

    fn is_at(number: &Option<Self>, at: usize) -> bool {
        matches!(number, Some(Number::Fixed(start)) if *start == at)
    }
}

impl<'d> Drawing<'d> {
    /// Where the text that starts at `at` is read: on the sidebar, below a
    /// player's name, or beside it. `own` is the board without translations.
    pub(super) fn board(
        &mut self,
        scene: Scene<'_>,
        (board, own): (&Scoreboard, &Scoreboard),
        at: usize,
    ) -> Look {
        let teams: HashMap<&str, usize> = board
            .teams
            .iter()
            .enumerate()
            .flat_map(|(team, of)| of.members.iter().map(move |(who, _)| (who.as_str(), team)))
            .collect();
        let team_of = |score: &Score| teams.get(score.holder.as_str()).copied();
        let is_shown = |score: &Score| board.sidebar.contains(&score.objective);

        let titled = board
            .objectives
            .iter()
            .find(|objective| objective.title == Some(at) || Number::is_at(&objective.number, at));
        if let Some(objective) = titled {
            if board.below.contains(&objective.id) && !board.sidebar.contains(&objective.id) {
                return self.below_a_name(scene, objective);
            }
            return self.sidebar(scene, (board, own), &objective.id, None, &teams);
        }
        let scored = board.scores.iter().position(|score| {
            score.at == at || score.display == Some(at) || Number::is_at(&score.number, at)
        });
        let whose = board.teams.iter().enumerate().find_map(|(team, of)| {
            let member = of.members.iter().find(|(_, start)| *start == at);
            let around = of.prefix == Some(at) || of.suffix == Some(at);
            (around || member.is_some()).then_some((team, member.map(|(who, _)| who.as_str())))
        });
        let line = scored.or_else(|| {
            let (team, member) = whose?;
            board.scores.iter().position(|score| {
                is_shown(score)
                    && team_of(score) == Some(team)
                    && member.is_none_or(|member| score.holder == member)
            })
        });
        if let Some(line) = line {
            let objective = &board.scores[line].objective;
            return self.sidebar(scene, (board, own), objective, Some(line), &teams);
        }
        let mut letters = Letters::new(self.fonts);
        if let Some((team, member)) = whose {
            let team = &board.teams[team];
            let paint = Paint::plain(team.color.unwrap_or(WHITE));
            self.put(&mut letters, scene, team.prefix, &paint);
            match member.or(team.members.first().map(|(who, _)| who.as_str())) {
                Some(who) => letters.words(who, &paint, self.whose(who), false),
                None => letters.piece("Player", &paint, None, Some(anyone())),
            }
            self.put(&mut letters, scene, team.suffix, &paint);
        }
        self.of_player(&letters)
    }

    /// The first names of `objective` with their scores, the highest at the
    /// top, and number `asked` whether it is among them or not.
    fn sidebar(
        &mut self,
        scene: Scene<'_>,
        (board, own): (&Scoreboard, &Scoreboard),
        objective: &str,
        asked: Option<usize>,
        teams: &HashMap<&str, usize>,
    ) -> Look {
        let of = board.objectives.iter().find(|of| of.id == objective);
        let scores = board.scores.iter().enumerate();
        let mut lines: Vec<(usize, &Score)> = scores
            .filter(|(_, score)| score.objective == objective && !score.holder.starts_with('#'))
            .collect();
        lines.sort_by_cached_key(|(_, score)| (Reverse(score.value), score.holder.to_lowercase()));
        if let Some(place) = lines.iter().position(|(line, _)| Some(*line) == asked)
            && place >= LINES
        {
            lines.swap(LINES - 1, place);
        }
        lines.truncate(LINES);

        let mut title = Letters::new(self.fonts);
        let start = of.and_then(|of| of.title);
        self.put(&mut title, scene, start, &Paint::plain(WHITE));
        let mut entries = Vec::with_capacity(lines.len());
        for (line, score) in lines {
            let team = teams.get(score.holder.as_str()).map(|at| &board.teams[*at]);
            let paint = Paint::plain(team.and_then(|team| team.color).unwrap_or(WHITE));
            let mut name = Letters::new(self.fonts);
            self.put(&mut name, scene, team.and_then(|team| team.prefix), &paint);
            match score.display {
                Some(at) => self.put(&mut name, scene, Some(at), &paint),
                None => {
                    let row = self.whose(&own.scores[line].holder);
                    name.words(&score.holder, &paint, row, false);
                }
            }
            self.put(&mut name, scene, team.and_then(|team| team.suffix), &paint);
            let number = score.number.as_ref();
            let number = number.or(of.and_then(|of| of.number.as_ref()));
            entries.push((name, self.score(scene, number, score.value)));
        }
        self.listed((title, start.is_some()), entries)
    }

    /// The row of a name with a score, as the map has it.
    fn whose(&self, name: &str) -> Option<Origin> {
        self.plan.scored(name).map(Origin::Row)
    }

    /// A score as `number` has it.
    fn score(&self, scene: Scene<'_>, number: Option<&Number>, value: i64) -> Option<Letters<'d>> {
        let mut letters = Letters::new(self.fonts);
        let paint = match number {
            None => Paint::plain(RED),
            Some(Number::Blank) => return None,
            Some(Number::Styled(style)) => Paint::plain(WHITE).styled(style),
            Some(Number::Fixed(at)) => {
                self.put(&mut letters, scene, Some(*at), &Paint::plain(WHITE));
                return Some(letters);
            }
        };
        letters.piece(&value.to_string(), &paint, None, None);
        Some(letters)
    }

    /// The sidebar with these letters on it, `title` when there is one.
    pub(super) fn listed(
        &mut self,
        (title, titled): (Letters<'_>, bool),
        entries: Vec<(Letters<'_>, Option<Letters<'_>>)>,
    ) -> Look {
        let wide = |letters: &Letters<'_>| letters.width(0..letters.len()).ceil();
        let known = |letters: &Letters<'_>| letters.is_known(0..letters.len());
        let mut width = wide(&title);
        let mut sure = known(&title);
        for (name, score) in &entries {
            let score = score.as_ref().filter(|score| score.len() > 0);
            width = width.max(wide(name) + score.map_or(0.0, |score| GAP + wide(score)));
            sure &= known(name) && score.is_none_or(known);
        }
        let middle = (width / 2.0).floor() - (wide(&title) / 2.0).floor();
        let title = titled.then(|| self.line_at(&title, sure.then_some(middle)));
        let mut lines = Vec::with_capacity(entries.len());
        for (name, score) in entries {
            lines.push(Entry {
                name: self.line(&name),
                score: score.map(|score| {
                    let start = width + EDGE - wide(&score);
                    self.line_at(&score, sure.then_some(start))
                }),
            });
        }
        Look::Sidebar {
            title,
            entries: lines,
            width: sure.then_some(width),
            line_height: LINE_HEIGHT,
        }
    }

    /// An objective's title beside the score of whoever has it on them.
    fn below_a_name(&mut self, scene: Scene<'_>, objective: &Objective) -> Look {
        let white = Paint::plain(WHITE);
        let mut letters = Letters::new(self.fonts);
        match &objective.number {
            Some(Number::Blank) => {}
            Some(Number::Fixed(at)) => self.put(&mut letters, scene, Some(*at), &white),
            number => {
                let paint = match number {
                    Some(Number::Styled(style)) => white.styled(style),
                    _ => white.clone(),
                };
                let score = Value {
                    kind: ValueKind::Score,
                    name: objective.id.clone(),
                };
                letters.piece("0", &paint, None, Some(score));
            }
        }
        letters.piece(" ", &white, None, None);
        self.put(&mut letters, scene, objective.title, &white);
        self.of_player(&letters)
    }

    /// What is above a player's head.
    pub(super) fn of_player(&mut self, letters: &Letters<'_>) -> Look {
        Look::Name {
            of: Named::Entity,
            id: Some("player".to_owned()),
            line: self.line(letters),
        }
    }
}

/// Whoever is in a team nobody is in yet.
pub(super) fn anyone() -> Value {
    Value {
        kind: ValueKind::Selector,
        name: "@p".to_owned(),
    }
}
