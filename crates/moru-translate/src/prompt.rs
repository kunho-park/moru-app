//! What a model reads: one set of instructions for every pair of languages,
//! then the rows of a call under the headings of their scenes.
//!
//! The instructions, the notes on the target language, what the person asked
//! for and what the pack is about stay the same for a whole job and come
//! first, so a provider's prompt cache serves them. Names and rows follow.
//! Rows go by short numbers: a key costs more to repeat than the text it is
//! for, and what of it helps is in the row's note.

mod answers;
mod languages;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fmt::Write as _;

use indexmap::IndexMap;
use moru_core::glossary::miner::{clean_text, is_interface_key};
use moru_core::glossary::{TermOrigin, TermRule, vanilla};
use moru_core::jar::code_text;
use moru_core::quality::{Mention, mention};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use answers::{
    ParseError, Rendering, parse_changes, parse_decisions, parse_object, parse_translations,
};
pub use languages::language;

/// Which instructions a model gets. Local models are small: they follow a
/// few short rules better than all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Default,
    Local,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Default => "default",
            Tier::Local => "local",
        }
    }

    /// `provider/model` → tier. LiteLLM's prefixes (`ollama_chat/`,
    /// `hosted_vllm/`) are accepted too.
    pub fn of_model(model: &str) -> Tier {
        let provider = model.split('/').next().unwrap_or_default();
        match provider {
            "ollama" | "ollama_chat" | "hosted_vllm" | "lm-studio" | "vllm" | "llama.cpp" => {
                Tier::Local
            }
            _ => Tier::Default,
        }
    }
}

/// A system and a user message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Messages {
    pub system: String,
    pub user: String,
}

/// Instructions with `{source}` and `{target}` for the names of the two
/// languages.
const TRANSLATE: &str = include_str!("../prompts/translate.md");
const TRANSLATE_LOCAL: &str = include_str!("../prompts/translate_local.md");
const TERMS: &str = include_str!("../prompts/terms.md");
const NAMES: &str = include_str!("../prompts/names.md");
const QUESTIONS: &str = include_str!("../prompts/questions.md");
const BRIEF: &str = include_str!("../prompts/brief.md");
const REVIEW: &str = include_str!("../prompts/review.md");
const PICTURES: &str = include_str!("../prompts/pictures.md");
const PICKING: &str = include_str!("../prompts/picking.md");
const CUTOUTS: &str = include_str!("../prompts/cutouts.md");

fn filled(template: &str, source: &str, target: &str) -> String {
    template
        .trim_end()
        .replace("{source}", &language(source))
        .replace("{target}", &language(target))
}

/// The instructions a job's translation calls share, or its review's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompts {
    system: String,
    /// The target language, as a call names it: `Korean (ko_kr)`.
    target: String,
}

impl Prompts {
    pub fn new(tier: Tier, source: &str, target: &str) -> Prompts {
        let task = match tier {
            Tier::Default => TRANSLATE,
            Tier::Local => TRANSLATE_LOCAL,
        };
        Self::of(task, tier, source, target)
    }

    /// For the calls that read a finished translation over ([`Prompts::review`]).
    pub fn reviewing(tier: Tier, source: &str, target: &str) -> Prompts {
        Self::of(REVIEW, tier, source, target)
    }

    fn of(task: &str, tier: Tier, source: &str, target: &str) -> Prompts {
        let mut system = filled(task, source, target);
        section(
            &mut system,
            &language(target),
            languages::notes(target, tier),
        );
        Prompts {
            system,
            target: format!("{} ({target})", language(target)),
        }
    }

    /// Adds what the person asked for ([`style_directives`]).
    pub fn with_style(mut self, style: &str) -> Self {
        section(&mut self.system, "What the person asked for", style);
        self
    }

    /// Adds what the pack is about, and who speaks how in it.
    pub fn with_brief(mut self, brief: &str) -> Self {
        section(&mut self.system, "This pack", brief);
        self
    }

    /// Bytes every call of the job begins with.
    pub fn stable(&self) -> usize {
        self.system.len()
    }

    /// Translate the rows of `ask`.
    pub fn translate(&self, ask: &Ask) -> Messages {
        let mut user = ask.names.clone();
        ask.render(&mut user, |_| None);
        let rows = ask.rows().count();
        let _ = write!(
            user,
            "\nTranslate {} into {}.",
            if rows == 1 {
                "the row".to_owned()
            } else {
                format!("all {rows} rows")
            },
            self.target
        );
        self.messages(user)
    }

    /// Put right what is `wrong` with the answers `now` has for the rows of
    /// `ask`, both by row number. A row without an answer is just asked for.
    pub fn repair(
        &self,
        ask: &Ask,
        now: &IndexMap<String, String>,
        wrong: &IndexMap<String, Vec<String>>,
    ) -> Messages {
        let mut user = ask.as_it_stands(now, wrong);
        let _ = write!(
            user,
            "\nThese rows are translated, but something is wrong with each. Write the whole row again in {}, right this time. Where a remark is mistaken, answer with what stands now.",
            self.target
        );
        self.messages(user)
    }

    /// Read the rows of `ask` over, with the translation `now` has of each
    /// and what checks say is `wrong` with it.
    pub fn review(
        &self,
        ask: &Ask,
        now: &IndexMap<String, String>,
        wrong: &IndexMap<String, Vec<String>>,
    ) -> Messages {
        let mut user = ask.as_it_stands(now, wrong);
        let _ = write!(
            user,
            "\nCorrect what has to be corrected in {}, and nothing else.",
            self.target
        );
        self.messages(user)
    }

    fn messages(&self, user: String) -> Messages {
        Messages {
            system: self.system.clone(),
            user,
        }
    }
}

fn section(text: &mut String, title: &str, body: &str) {
    let body = body.trim();
    if !body.is_empty() {
        let _ = write!(text, "\n\n## {title}\n{body}");
    }
}

// --- a call's rows ------------------------------------------------------------

/// A row to translate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    /// Its key, for whoever watches the calls.
    pub key: String,
    /// What it is, for the model: `title`, `said by Guide`.
    pub note: String,
    /// With `{{KIND}}` tokens for its codes.
    pub text: String,
}

/// A line of a scene in a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Row(Row),
    /// A row of the scene that is translated already.
    Settled {
        source: String,
        translated: String,
    },
    /// One that another call translates.
    Elsewhere {
        source: String,
    },
}

/// Rows of one scene in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub heading: String,
    pub lines: Vec<Line>,
}

/// What one call asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    /// The names its rows mention ([`names`]).
    pub names: String,
    pub passages: Vec<Passage>,
}

impl Ask {
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.passages
            .iter()
            .flat_map(|passage| &passage.lines)
            .filter_map(|line| match line {
                Line::Row(row) => Some(row),
                _ => None,
            })
    }

    /// The same call for only the rows `keep` wants.
    pub fn only(&self, keep: impl Fn(&str) -> bool) -> Ask {
        let wanted = |line: &&Line| matches!(line, Line::Row(row) if keep(&row.id));
        let stays = |line: &&Line| !matches!(line, Line::Row(row) if !keep(&row.id));
        let passages = self.passages.iter();
        let passages = passages.filter(|passage| passage.lines.iter().any(|line| wanted(&line)));
        Ask {
            names: self.names.clone(),
            passages: passages
                .map(|passage| Passage {
                    heading: passage.heading.clone(),
                    lines: passage.lines.iter().filter(stays).cloned().collect(),
                })
                .collect(),
        }
    }

    /// Whether anything stands around the rows.
    pub fn has_context(&self) -> bool {
        self.passages
            .iter()
            .flat_map(|passage| &passage.lines)
            .any(|line| !matches!(line, Line::Row(_)))
    }

    /// The rows `keep` wants with nothing around them.
    pub fn bare(&self, keep: impl Fn(&str) -> bool) -> Ask {
        let row = |line: &&Line| matches!(line, Line::Row(row) if keep(&row.id));
        let passages = self.passages.iter().map(|passage| Passage {
            heading: passage.heading.clone(),
            lines: passage.lines.iter().filter(row).cloned().collect(),
        });
        Ask {
            names: self.names.clone(),
            passages: passages.filter(|part| !part.lines.is_empty()).collect(),
        }
    }

    /// The call's names and rows, each with its translation and what is wrong
    /// with that.
    fn as_it_stands(
        &self,
        now: &IndexMap<String, String>,
        wrong: &IndexMap<String, Vec<String>>,
    ) -> String {
        let mut user = self.names.clone();
        self.render(&mut user, |id| {
            let mut lines = String::new();
            if let Some(now) = now.get(id) {
                let _ = write!(lines, "\n   now: {}", quoted(now));
            }
            for problem in wrong.get(id).into_iter().flatten() {
                let _ = write!(lines, "\n   wrong: {problem}");
            }
            Some(lines)
        });
        user
    }

    fn render(&self, out: &mut String, after: impl Fn(&str) -> Option<String>) {
        let mut said = HashSet::new();
        for passage in &self.passages {
            if !out.is_empty() {
                out.push('\n');
            }
            let _ = write!(out, "## {}", once(&passage.heading, &mut said));
            let mut above = "";
            for line in &passage.lines {
                match line {
                    Line::Row(row) => {
                        let _ = write!(out, "\n{}", row.id);
                        // What a map says of a row is long at times.
                        if row.note.len() > AS_ABOVE.len() * 2 && row.note == above {
                            let _ = write!(out, " [{AS_ABOVE}]");
                        } else if !row.note.is_empty() {
                            let _ = write!(out, " [{}]", row.note);
                        }
                        above = &row.note;
                        let _ = write!(out, " {}", quoted(&row.text));
                        if let Some(more) = after(&row.id) {
                            out.push_str(&more);
                        }
                    }
                    Line::Settled { source, translated } => {
                        let _ = write!(out, "\n= {} → {}", quoted(source), quoted(translated));
                    }
                    Line::Elsewhere { source } => {
                        let _ = write!(out, "\n~ {}", quoted(source));
                    }
                }
            }
            out.push('\n');
        }
    }
}

const AS_ABOVE: &str = "as above";

/// `heading` without what an earlier one said of all texts of a kind already:
/// `A sign has 4 lines of about 15 characters.`
fn once<'t>(heading: &'t str, said: &mut HashSet<&'t str>) -> String {
    let mut sentences = heading.split_inclusive(". ").enumerate();
    let new = sentences.by_ref().filter(|(index, sentence)| {
        let of_all = *index > 0 && sentence.starts_with("A ");
        said.insert(sentence.trim_end()) || !of_all
    });
    let heading: String = new.map(|(_, sentence)| sentence).collect();
    heading.trim_end().to_owned()
}

/// A text on one line, whatever is in it.
pub(crate) fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes")
}

/// A rule as a call's list of names shows it.
#[derive(Debug, Clone, Copy)]
pub struct Name<'a> {
    pub rule: &'a TermRule,
    /// What the game calls that: `mob`, `block`.
    pub kind: Option<&'a str>,
    /// Whether a row of the call surely means the thing.
    pub sure: bool,
}

/// The names of a call: the decided ones, and those that hold where a row
/// means that thing.
pub fn names(names: &[Name<'_>]) -> String {
    type Listed<'n> = Vec<&'n Name<'n>>;
    let (game, own): (Listed<'_>, Listed<'_>) = names
        .iter()
        .partition(|name| name.rule.origin == TermOrigin::Vanilla);
    let (decided, own): (Listed<'_>, Listed<'_>) = own.into_iter().partition(|name| name.sure);
    let mut out = String::new();
    for (title, names) in [
        ("Decided names", decided),
        ("Names, where a row means that thing", own),
        ("Names in Minecraft, where a row means that thing", game),
    ] {
        if names.is_empty() {
            continue;
        }
        let _ = writeln!(out, "## {title}");
        let mut lines: IndexMap<String, (String, Vec<String>)> = IndexMap::new();
        for name in names {
            let rule = name.rule;
            let of_kind = name.kind.map(str::to_owned);
            let note = rule.note.clone().or(of_kind).or_else(|| scope(rule));
            let reading = match note {
                Some(note) => format!("{} ({note})", rule.target),
                None => rule.target.clone(),
            };
            let mut surfaces = vec![rule.source.as_str()];
            surfaces.extend(rule.aliases.iter().map(String::as_str));
            let (_, readings) = lines
                .entry(rule.source.to_lowercase())
                .or_insert_with(|| (surfaces.join(", "), Vec::new()));
            if !readings.contains(&reading) {
                readings.push(reading);
            }
        }
        for (source, readings) in lines.into_values() {
            let _ = writeln!(out, "{source} → {}", readings.join("; "));
        }
    }
    out
}

/// Names of the game and everyday words one call lists at most; the decided
/// names always are.
const MAX_LOOSE: usize = 60;

/// [`names`] of the `rules` that `texts` (`key, source`) mention.
pub(crate) fn names_in(source: &str, rules: &[TermRule], texts: &[(&str, &str)]) -> String {
    let game = vanilla::game(source);
    let seen: Vec<String> = texts.iter().map(|(_, text)| clean_text(text)).collect();
    let mut listed = Vec::with_capacity(rules.len());
    let mut loose = 0;
    for rule in rules {
        let rows = texts.iter().zip(&seen);
        let rows = rows.filter(|((key, _), text)| !(rule.hint && is_label(key, text, rule)));
        let surest = rows.filter_map(|(_, text)| mention(source, text, rule));
        let surest = match surest.max() {
            None if rule.hint => continue,
            surest => surest.unwrap_or(Mention::Loose),
        };
        let sure = surest == Mention::Firm;
        let vanilla = rule.origin == TermOrigin::Vanilla;
        let game = game.as_ref().filter(|_| vanilla);
        if !sure {
            // `infested` in a sentence is no status effect.
            let everyday = game.is_some_and(|game| game.is_everyday(&rule.source));
            if everyday && surest == Mention::Loose || loose == MAX_LOOSE {
                continue;
            }
            loose += 1;
        }
        listed.push(Name {
            rule,
            kind: game.and_then(|game| game.kind(&rule.source)),
            sure,
        });
    }
    names(&listed)
}

/// Whether the row is a button, an option or a text of a mod's code that says
/// the word `rule` is about and nothing else: `Hide` there hides something.
fn is_label(key: &str, text: &str, rule: &TermRule) -> bool {
    let word = text.trim_matches(|c: char| !c.is_alphanumeric());
    (is_interface_key(key) || code_text::is_key(key)) && word.eq_ignore_ascii_case(&rule.source)
}

/// Where a rule holds, in words: `effect.*` is `effect`.
fn scope(rule: &TermRule) -> Option<String> {
    let kinds: Vec<&str> = rule
        .key_scope
        .iter()
        .map(|scope| scope.trim_end_matches(".*"))
        .collect();
    (!kinds.is_empty()).then(|| kinds.join(", "))
}

// --- what a person can ask for ------------------------------------------------

/// The speech level (말투) a run forces. `Auto` leaves it to the brief and
/// the notes on the language.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechLevel {
    #[default]
    Auto,
    Polite,
    Banmal,
    Hage,
}

/// Preference for terms with no established target-language name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermStyle {
    #[default]
    Auto,
    Translate,
    Transliterate,
}

impl SpeechLevel {
    pub fn parse(value: &str) -> Option<SpeechLevel> {
        serde_json::from_value(Value::String(value.to_owned())).ok()
    }
}

impl TermStyle {
    pub fn parse(value: &str) -> Option<TermStyle> {
        serde_json::from_value(Value::String(value.to_owned())).ok()
    }
}

const KOREAN_POLITE: &str = "- Speech level: 존댓말 everywhere, for every speaker and kind of text. Statements end in -습니다/-합니다, instructions in -하세요/-세요. Never 반말, not for dialogue or flavour text either.";
const KOREAN_BANMAL: &str = "- Speech level: 반말 (해체) everywhere, for every speaker and kind of text. Statements end in -아/-어/-야/-지/-네, questions in -아?/-어?/-니?, instructions in -아/-어/-라. Never -습니다 or -요, not for the interface either.";
const KOREAN_HAGE: &str = "- Speech level: 하게체 everywhere, the old familiar register of medieval and high-fantasy tales. Statements end in -네/-(으)ㄹ세/-데, questions in -(느)ㄴ가?/-나?, instructions in -게/-시게, suggestions in -세, and the listener is 자네. Never -습니다/-요 or plain 반말.";

const TERM_TRANSLATE: &str = "- Names without a decided or official rendering: where both a translation of the meaning and a transliteration would read well, translate the meaning. Names of people, mods and brands are not translated.";
const TERM_TRANSLITERATE: &str = "- Names without a decided or official rendering: where both a translation of the meaning and a transliteration would read well, transliterate into the letters of the target language. Nothing stays in the letters of the source.";

/// What the person set for the whole job, empty when nothing. The speech
/// levels are Korean ones and hold only for a Korean target. All of it wins
/// over every general rule.
pub fn style_directives(target: &str, speech: SpeechLevel, terms: TermStyle) -> String {
    let speech = match speech {
        _ if !target.starts_with("ko") => None,
        SpeechLevel::Auto => None,
        SpeechLevel::Polite => Some(KOREAN_POLITE),
        SpeechLevel::Banmal => Some(KOREAN_BANMAL),
        SpeechLevel::Hage => Some(KOREAN_HAGE),
    };
    let terms = match terms {
        TermStyle::Auto => None,
        TermStyle::Translate => Some(TERM_TRANSLATE),
        TermStyle::Transliterate => Some(TERM_TRANSLITERATE),
    };
    let blocks: Vec<&str> = speech.into_iter().chain(terms).collect();
    if blocks.is_empty() {
        return String::new();
    }
    format!("This wins over everything above.\n{}", blocks.join("\n"))
}

// --- before the rows ----------------------------------------------------------

/// Settle the names of a job: numbered candidates in, a rendering for each
/// out ([`parse_decisions`]).
pub struct TermsAsk<'a> {
    pub source: &'a str,
    pub target: &'a str,
    pub style: &'a str,
    /// What the pack is about.
    pub brief: &'a str,
    /// Names of the game with the candidates' words in them, and how it
    /// calls them.
    pub official: &'a str,
    /// Names already decided that the candidates share words with
    /// ([`names`]).
    pub decided: &'a str,
    /// One numbered candidate per line, with where it stands.
    pub candidates: &'a str,
}

pub fn terms(ask: &TermsAsk<'_>) -> Messages {
    settling(TERMS, ask, "Candidates")
}

fn settling(template: &str, ask: &TermsAsk<'_>, title: &str) -> Messages {
    let mut system = filled(template, ask.source, ask.target);
    section(
        &mut system,
        &language(ask.target),
        languages::name_notes(ask.target),
    );
    section(&mut system, "What the person asked for", ask.style);
    section(&mut system, "This pack", ask.brief);
    let mut user = String::new();
    if !ask.official.is_empty() {
        let _ = writeln!(user, "## Words in Minecraft's own names\n{}", ask.official);
    }
    if !ask.decided.is_empty() {
        user.push_str(ask.decided);
        user.push('\n');
    }
    let _ = write!(user, "## {title}\n{}", ask.candidates.trim_end());
    Messages { system, user }
}

/// Read the settled names over as one table, which is what `ask` has for
/// candidates: a new name for each row that needs one ([`parse_changes`]).
pub fn names_again(ask: &TermsAsk<'_>) -> Messages {
    settling(NAMES, ask, "Names")
}

/// Settle what came out more than one way while the rows were translated.
pub struct QuestionsAsk<'a> {
    pub source: &'a str,
    pub target: &'a str,
    pub decided: &'a str,
    /// One numbered question per line.
    pub questions: &'a str,
}

pub fn questions(ask: &QuestionsAsk<'_>) -> Messages {
    let system = filled(QUESTIONS, ask.source, ask.target);
    let mut user = String::new();
    if !ask.decided.is_empty() {
        user.push_str(ask.decided);
        user.push('\n');
    }
    let _ = write!(user, "## Questions\n{}", ask.questions.trim_end());
    Messages { system, user }
}

/// Read a sample of a job and say what everyone who translates it has to
/// know ([`crate::brief`]).
pub fn brief(source: &str, target: &str, style: &str, sample: &str) -> Messages {
    let mut system = filled(BRIEF, source, target);
    section(
        &mut system,
        &language(target),
        languages::voice_notes(target),
    );
    section(&mut system, "What the person asked for", style);
    Messages {
        system,
        user: sample.to_owned(),
    }
}

/// Read the lettering of a picture that is found at `place`
/// ([`crate::pictures`]).
pub fn pictures(source: &str, target: &str, place: &str) -> Messages {
    Messages {
        system: filled(PICTURES, source, target),
        user: format!("A picture {place}."),
    }
}

/// Tell which of the `count` pictures on a sheet have words.
pub fn picking(count: usize) -> Messages {
    Messages {
        system: PICKING.trim_end().to_owned(),
        user: format!("{count} pictures."),
    }
}

/// Read `count` pieces of lettering, each cut out of its picture.
pub fn cutouts(count: usize) -> Messages {
    Messages {
        system: CUTOUTS.trim_end().to_owned(),
        user: format!("{count} cut-outs."),
    }
}

// --- reading a call back ------------------------------------------------------

/// A row as a rendered call has it, for a scripted model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub note: String,
    pub text: String,
    /// What a repair call says of it.
    pub now: Option<String>,
    pub wrong: Vec<String>,
}

/// The locale a rendered call wants its rows in.
pub fn target_of(messages: &Messages) -> Option<&str> {
    let (_, ask) = messages.user.rsplit_once('\n')?;
    let (_, rest) = ask.split_once(" (")?;
    rest.split_once(')').map(|(locale, _)| locale)
}

/// The rows a rendered call asks for, in order.
pub fn asked(user: &str) -> Vec<Asked> {
    let mut rows: Vec<Asked> = Vec::new();
    for line in user.lines() {
        if let (Some(now), Some(row)) = (line.strip_prefix("   now: "), rows.last_mut()) {
            row.now = serde_json::from_str(now).ok();
        } else if let (Some(wrong), Some(row)) = (line.strip_prefix("   wrong: "), rows.last_mut())
        {
            row.wrong.push(wrong.to_owned());
        } else if let Some((id, rest)) = line.split_once(' ')
            && id.starts_with(|c: char| c.is_ascii_digit())
            && id.chars().all(|c| c.is_ascii_digit() || c == '.')
        {
            let (note, text) = match rest
                .strip_prefix('[')
                .and_then(|rest| rest.split_once("] \""))
            {
                Some((note, _)) => (note, &rest[note.len() + 3..]),
                None => ("", rest),
            };
            if let Ok(text) = serde_json::from_str(text) {
                rows.push(Asked {
                    id: id.to_owned(),
                    note: note.to_owned(),
                    text,
                    now: None,
                    wrong: Vec::new(),
                });
            }
        }
    }
    rows
}

/// The answer to a call, for a scripted model.
pub fn answer<K: Into<String>, V: Into<String>>(rows: impl IntoIterator<Item = (K, V)>) -> String {
    let rows = rows
        .into_iter()
        .map(|(id, text)| (id.into(), Value::String(text.into())));
    Value::Object(rows.collect()).to_string()
}
