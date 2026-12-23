//! The chat model's tools. The window runs each one with the calls its
//! buttons and slash commands make; this side names and describes them and
//! checks the arguments before anything runs. No tool takes a path.

use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use moru_agent::tool::parameters_schema;
use moru_agent::{
    AgentTool, CancellationToken, Concurrency, ToolError, ToolOutput, TypedTool, UpdateSink, typed,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::calls;
use crate::{Workbench, detail};

/// Reading app state or a list.
const QUICK: Duration = Duration::from_secs(60);
/// Reading a whole pack.
const SCAN: Duration = Duration::from_secs(5 * 60);
/// A folder picker or the person may answer first.
const PERSON: Duration = Duration::from_secs(30 * 60);

const CLOSED: &str = "The app window closed this tool call.";
const LATE: &str = "The app did not finish this tool in time.";
const STOPPED: &str = "The chat stopped before this tool finished.";
const ONE_RUN: &str = "One message starts one run, and this one did. The person asks for the next.";

/// One tool: how it runs and how it is described.
struct Entry {
    make: fn(&Workbench, &Arc<AtomicBool>) -> Arc<dyn AgentTool>,
    define: fn() -> moru_llm::Tool,
}

const fn entry<P: Forwarded>() -> Entry {
    fn make<P: Forwarded>(wb: &Workbench, ran: &Arc<AtomicBool>) -> Arc<dyn AgentTool> {
        typed(Forward::<P> {
            wb: wb.clone(),
            ran: ran.clone(),
            params: PhantomData,
        })
    }
    fn define<P: Forwarded>() -> moru_llm::Tool {
        moru_llm::Tool {
            name: P::NAME.into(),
            description: P::DESCRIPTION.into(),
            parameters: parameters_schema::<P>(),
            strict: None,
        }
    }
    Entry {
        make: make::<P>,
        define: define::<P>,
    }
}

/// Every tool, in the order the model reads them.
const TOOLS: [Entry; 23] = [
    entry::<FindPacks>(),
    entry::<AttachPack>(),
    entry::<CheckPack>(),
    entry::<FindExisting>(),
    entry::<Estimate>(),
    entry::<StartTranslation>(),
    entry::<ControlTranslation>(),
    entry::<TranslationStatus>(),
    entry::<ListRows>(),
    entry::<ProposeEdits>(),
    entry::<ProposeReplace>(),
    entry::<RetranslateRows>(),
    entry::<AiReview>(),
    entry::<GlossaryTerms>(),
    entry::<AddTerm>(),
    entry::<OpenWindow>(),
    entry::<Export>(),
    entry::<Publish>(),
    entry::<ApplyToInstance>(),
    entry::<UndoApply>(),
    entry::<AskPerson>(),
    entry::<PackContents>(),
    entry::<LeaveOut>(),
];

/// The tools for one message of the person.
pub(super) fn catalog(wb: &Workbench) -> Vec<Arc<dyn AgentTool>> {
    let ran = Arc::default();
    TOOLS.iter().map(|tool| (tool.make)(wb, &ran)).collect()
}

/// What the model is told about each tool, for a route that sends only
/// definitions from this build.
pub(crate) fn definitions() -> Vec<moru_llm::Tool> {
    TOOLS.iter().map(|tool| (tool.define)()).collect()
}

/// A tool the window runs.
pub(super) trait Forwarded:
    JsonSchema + DeserializeOwned + Serialize + Send + Sync + 'static
{
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    /// How long the window may take.
    const WAIT: Duration = QUICK;

    /// Limits serde cannot say.
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    /// Whether it has a model translate or review.
    fn runs(&self) -> bool {
        false
    }
}

struct Forward<P> {
    wb: Workbench,
    /// This message had a model run already.
    ran: Arc<AtomicBool>,
    params: PhantomData<fn() -> P>,
}

impl<P: Forwarded> TypedTool for Forward<P> {
    type Params = P;

    fn name(&self) -> &str {
        P::NAME
    }

    fn description(&self) -> &str {
        P::DESCRIPTION
    }

    /// Each call sees what the one before it did, in order.
    fn concurrency(&self, _: &P) -> Concurrency {
        Concurrency::Exclusive
    }

    async fn execute(
        &self,
        _id: String,
        params: P,
        cancel: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolOutput, ToolError> {
        params.check()?;
        if params.runs() && self.ran.load(Ordering::Relaxed) {
            return Err(ToolError(ONE_RUN.into()));
        }
        let args = serde_json::to_value(&params).map_err(|error| ToolError(detail(error)))?;
        let mut waiting = self.wb.0.chats.wait();
        // The window learns of the call in order with the reply's text.
        on_update(calls::request(waiting.id(), args));
        let reply = tokio::select! {
            reply = waiting.answer() => reply.ok_or(CLOSED),
            () = tokio::time::sleep(P::WAIT) => Err(LATE),
            () = cancel.cancelled() => Err(STOPPED),
        };
        if params.runs() && reply.as_ref().is_ok_and(calls::ToolReply::is_done) {
            self.ran.store(true, Ordering::Relaxed);
        }
        Ok(calls::output(reply))
    }
}

fn text(name: &str, value: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("`{name}` must not be empty."));
    }
    if value.chars().count() > max {
        return Err(format!("`{name}` must be at most {max} characters."));
    }
    Ok(())
}

fn optional(name: &str, value: Option<&str>, max: usize) -> Result<(), String> {
    value.map_or(Ok(()), |value| text(name, value, max))
}

fn locale(name: &str, value: Option<&str>) -> Result<(), String> {
    match value {
        Some(code)
            if !(2..=16).contains(&code.len())
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
        {
            Err(format!(
                "`{name}` must be a Minecraft locale code such as en_us."
            ))
        }
        _ => Ok(()),
    }
}

fn rows(rows: Option<&[RowRef]>, max: usize) -> Result<(), String> {
    let Some(rows) = rows else { return Ok(()) };
    if rows.is_empty() || rows.len() > max {
        return Err(format!("Give 1 to {max} rows."));
    }
    for row in rows {
        text("file", &row.file, 512)?;
        text("key", &row.key, 512)?;
    }
    Ok(())
}

/// A row of the job, as list_rows shows it.
#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RowRef {
    /// The row's file, from list_rows.
    file: String,
    /// The row's key, from list_rows.
    key: String,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FindPacks {
    /// Part of the pack name. Leave out to list every pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
}

impl Forwarded for FindPacks {
    const NAME: &'static str = "find_packs";
    const DESCRIPTION: &'static str = "List the modpacks installed in the person's launchers (CurseForge, Modrinth, Prism, MultiMC) with ids for attach_pack.";

    fn check(&self) -> Result<(), String> {
        optional("query", self.query.as_deref(), 200)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AttachPack {
    /// An id from find_packs.
    pack_id: String,
}

impl Forwarded for AttachPack {
    const NAME: &'static str = "attach_pack";
    const DESCRIPTION: &'static str = "Attach an installed pack to this new translation and check it: files, lines, lines left to translate. Only ids from find_packs; for any other folder open the packs window so the person picks it.";
    const WAIT: Duration = SCAN;

    fn check(&self) -> Result<(), String> {
        text("pack_id", &self.pack_id, 128)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckPack {
    /// Locale code of the pack's language, such as en_us.
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    /// Locale code to translate into, such as ko_kr, ja_jp or zh_cn.
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
}

impl Forwarded for CheckPack {
    const NAME: &'static str = "check_pack";
    const DESCRIPTION: &'static str = "Check the attached pack again, optionally for another language pair: files, lines and lines left to translate.";
    const WAIT: Duration = SCAN;

    fn check(&self) -> Result<(), String> {
        locale("source", self.source.as_deref())?;
        locale("target", self.target.as_deref())
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FindExisting {}

impl Forwarded for FindExisting {
    const NAME: &'static str = "find_existing";
    const DESCRIPTION: &'static str = "Look on moru.gg for a published translation of the attached pack into the target language: the pack version it was made for, whether that is the installed version, files and downloads.";
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Estimate {}

impl Forwarded for Estimate {
    const NAME: &'static str = "estimate";
    const DESCRIPTION: &'static str = "Estimate what translating the checked pack costs with the translation model: lines sent, and expected and conservative API prices in USD. Local models cost nothing; a plan sign-in uses the plan's quota.";
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StartTranslation {
    /// false keeps this translation private. Leave out to follow the person's setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    publish: Option<bool>,
}

impl Forwarded for StartTranslation {
    const NAME: &'static str = "start_translation";
    const DESCRIPTION: &'static str = "Start translating the pack the person attached or named, with their usual choices: it is translated, reviewed, put into the game and shared without another question. The card shows its progress, its cap and a cancel button. When its price is unknown or above the person's limit, or they did not name the pack, the card shows the price and they start it there. Behind another translation it waits its turn. One run per message.";
    const WAIT: Duration = SCAN;

    fn runs(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Control {
    Pause,
    Resume,
    Stop,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ControlTranslation {
    /// pause: finish the batches in flight and keep everything. resume: go on with a job that stopped. stop: give it up; what was translated stays.
    action: Control,
}

impl Forwarded for ControlTranslation {
    const NAME: &'static str = "control_translation";
    const DESCRIPTION: &'static str = "Pause, resume or stop this conversation's translation. Resuming goes up to the cap the person agreed to; when it needs a new one, the card shows the price and they go on there.";

    fn runs(&self) -> bool {
        matches!(self.action, Control::Resume)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslationStatus {}

impl Forwarded for TranslationStatus {
    const NAME: &'static str = "translation_status";
    const DESCRIPTION: &'static str = "Progress of this conversation's job, or of the attached pack: state, lines done and left, failures, cost so far.";
}

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RowFilter {
    Failed,
    Warning,
    Pending,
    Edited,
    All,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRows {
    filter: RowFilter,
    /// Text to find in keys, files, sources or translations.
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    /// At most 50; 20 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u8>,
}

impl Forwarded for ListRows {
    const NAME: &'static str = "list_rows";
    const DESCRIPTION: &'static str = "List rows of this conversation's job once it is not running: file, key, source, translation, status and problems.";

    fn check(&self) -> Result<(), String> {
        optional("query", self.query.as_deref(), 200)?;
        match self.limit {
            Some(0 | 51..) => Err("`limit` must be 1 to 50.".into()),
            _ => Ok(()),
        }
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RowEdit {
    file: String,
    key: String,
    /// The new translation.
    text: String,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProposeEdits {
    edits: Vec<RowEdit>,
}

impl Forwarded for ProposeEdits {
    const NAME: &'static str = "propose_edits";
    const DESCRIPTION: &'static str = "Propose new translations for rows. They appear before and after in the review panel; the person applies them.";

    fn check(&self) -> Result<(), String> {
        if self.edits.is_empty() || self.edits.len() > 50 {
            return Err("Give 1 to 50 edits.".into());
        }
        for edit in &self.edits {
            text("file", &edit.file, 512)?;
            text("key", &edit.key, 512)?;
            text("text", &edit.text, 4000)?;
        }
        Ok(())
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProposeReplace {
    /// Text to find in translations.
    find: String,
    /// The new text. Leave out when `term` is given.
    #[serde(skip_serializing_if = "Option::is_none")]
    replacement: Option<String>,
    /// A source term of the job's glossary: its rendering replaces `find`.
    #[serde(skip_serializing_if = "Option::is_none")]
    term: Option<String>,
    /// Only these rows; leave out for the whole job.
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Vec<RowRef>>,
}

impl Forwarded for ProposeReplace {
    const NAME: &'static str = "propose_replace";
    const DESCRIPTION: &'static str = "Propose replacing text in this job's translations: find and replace, or with `term` the glossary's rendering of that term. Shows before and after in the review panel; the person applies them.";

    fn check(&self) -> Result<(), String> {
        text("find", &self.find, 500)?;
        match (&self.replacement, &self.term) {
            (Some(replacement), None) => {
                if replacement.chars().count() > 500 {
                    return Err("`replacement` must be at most 500 characters.".into());
                }
            }
            (None, Some(term)) => text("term", term, 200)?,
            _ => return Err("Give either `replacement` or `term`.".into()),
        }
        rows(self.rows.as_deref(), 200)
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Problem {
    Failed,
    Warning,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetranslateRows {
    /// These rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Vec<RowRef>>,
    /// Or every row with this status.
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<Problem>,
}

impl Forwarded for RetranslateRows {
    const NAME: &'static str = "retranslate_rows";
    const DESCRIPTION: &'static str = "Translate rows again with the review model, else the job's model, and show the answers in the review panel for the person to apply. When the price is unknown or above the person's limit, the panel shows it and they start it there. One run per message.";
    const WAIT: Duration = PERSON;

    fn runs(&self) -> bool {
        true
    }

    fn check(&self) -> Result<(), String> {
        if self.rows.is_some() == self.filter.is_some() {
            return Err("Give either `rows` or `filter`.".into());
        }
        rows(self.rows.as_deref(), 200)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AiReview {}

impl Forwarded for AiReview {
    const NAME: &'static str = "ai_review";
    const DESCRIPTION: &'static str = "Have the reviewers read this finished translation again, every line of it, and correct names, meaning, tone and placeholders. The game and moru.gg follow by themselves. The card shows its progress and a cancel button, or its price first when that is unknown or above the person's limit. One run per message.";

    fn runs(&self) -> bool {
        true
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GlossaryTerms {
    /// Text to find in terms. Leave out for every term.
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
}

impl Forwarded for GlossaryTerms {
    const NAME: &'static str = "glossary_terms";
    const DESCRIPTION: &'static str =
        "Read this job's glossary: each source term, its rendering and the keys it is limited to.";

    fn check(&self) -> Result<(), String> {
        optional("query", self.query.as_deref(), 200)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AddTerm {
    source: String,
    target: String,
    /// Lang key globs the rule is limited to, such as item.create.*
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<Vec<String>>,
}

impl Forwarded for AddTerm {
    const NAME: &'static str = "add_term";
    const DESCRIPTION: &'static str = "Add or update a rule in the person's glossary for this conversation's language pair; later translations use it. To change rows already translated, follow with propose_replace.";

    fn check(&self) -> Result<(), String> {
        text("source", &self.source, 200)?;
        text("target", &self.target, 200)?;
        if let Some(scope) = &self.scope {
            if scope.len() > 8 {
                return Err("Give at most 8 scopes.".into());
            }
            for glob in scope {
                text("scope", glob, 128)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Window {
    Review,
    Export,
    Publish,
    Account,
    Models,
    Settings,
    Packs,
    Map,
}

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettingsPage {
    Settings,
    Translation,
    Export,
    Glossary,
    Shortcuts,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OpenWindow {
    window: Window,
    /// review: the rows to show.
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<RowFilter>,
    /// review: text to find. packs: part of a pack name.
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    /// settings: which page.
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<SettingsPage>,
    /// export: also files that show both languages.
    #[serde(skip_serializing_if = "Option::is_none")]
    bilingual: Option<bool>,
    /// export: one resource pack per mod.
    #[serde(skip_serializing_if = "Option::is_none")]
    per_mod: Option<bool>,
}

impl Forwarded for OpenWindow {
    const NAME: &'static str = "open_window";
    const DESCRIPTION: &'static str = "Open a window or panel for the person with values filled: review, export, publish, account (Discord sign-in), models, settings, packs (installed packs and a folder picker), or map (pick a Minecraft map: its world folder or its ZIP).";

    fn check(&self) -> Result<(), String> {
        optional("query", self.query.as_deref(), 200)
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Export {
    /// Also files that show both languages.
    #[serde(skip_serializing_if = "Option::is_none")]
    bilingual: Option<bool>,
    /// One resource pack per mod.
    #[serde(skip_serializing_if = "Option::is_none")]
    per_mod: Option<bool>,
    /// A map's copy as a ZIP to share instead of a world folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    zip: Option<bool>,
}

impl Forwarded for Export {
    const NAME: &'static str = "export";
    const DESCRIPTION: &'static str = "Save this finished job's translation files, or a translated copy of its map; the person picks the folder in the app's dialog.";
    const WAIT: Duration = PERSON;
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Publish {}

impl Forwarded for Publish {
    const NAME: &'static str = "publish";
    const DESCRIPTION: &'static str = "Open the panel that shares this finished job's translation on moru.gg, or the changes made since. The person shares it there; a job started with sharing on is shared by itself.";
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskPerson {
    question: String,
    /// 2 to 6 short answers shown as buttons. The person may also type one.
    choices: Vec<String>,
}

impl Forwarded for AskPerson {
    const NAME: &'static str = "ask_person";
    const DESCRIPTION: &'static str = "Ask the person to choose, with buttons in the chat, and wait for the answer. Use it when several packs match or a choice is theirs.";
    const WAIT: Duration = PERSON;

    fn check(&self) -> Result<(), String> {
        text("question", &self.question, 300)?;
        if !(2..=6).contains(&self.choices.len()) {
            return Err("Give 2 to 6 choices.".into());
        }
        for choice in &self.choices {
            text("choices", choice, 60)?;
        }
        Ok(())
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PackContents {
    /// Part of a mod's name or id. Leave out for the biggest ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
}

impl Forwarded for PackContents {
    const NAME: &'static str = "pack_contents";
    const DESCRIPTION: &'static str = "What the checked pack, or this conversation's job, holds by mod and by kind of text: lines to translate, lines already in the target language, and what is left out. A map has lists such as its signs and books in place of mods.";
    const WAIT: Duration = SCAN;

    fn check(&self) -> Result<(), String> {
        optional("query", self.query.as_deref(), 200)
    }
}

/// `moru_translate::TextKind`, as pack_contents names it.
#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TextPart {
    Language,
    Quests,
    Books,
    Scripts,
    Menus,
    Data,
    World,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LeaveOut {
    /// Mods, or lists of a map, by id or name from pack_contents.
    #[serde(skip_serializing_if = "Option::is_none")]
    mods: Option<Vec<String>>,
    /// Kinds of text in every mod.
    #[serde(skip_serializing_if = "Option::is_none")]
    kinds: Option<Vec<TextPart>>,
    /// true translates these again instead of leaving them out.
    #[serde(skip_serializing_if = "Option::is_none")]
    put_back: Option<bool>,
}

impl Forwarded for LeaveOut {
    const NAME: &'static str = "leave_out";
    const DESCRIPTION: &'static str = "Leave mods or kinds of text out of the translation, keeping what was left out before. Works on the checked pack before it starts, and on this conversation's job while it is not running. A stopped job takes it up when it goes on; a finished one can only leave more out, or take back what is translated already.";
    const WAIT: Duration = SCAN;

    fn check(&self) -> Result<(), String> {
        let mods = self.mods.as_deref().unwrap_or_default();
        let kinds = self.kinds.as_deref().unwrap_or_default();
        if mods.is_empty() && kinds.is_empty() {
            return Err("Give `mods` or `kinds`.".into());
        }
        if mods.len() > 200 {
            return Err("Give at most 200 mods.".into());
        }
        mods.iter().try_for_each(|name| text("mods", name, 200))
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApplyToInstance {
    /// Also switch the game's language to this job's target language.
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<bool>,
}

impl Forwarded for ApplyToInstance {
    const NAME: &'static str = "apply_to_instance";
    const DESCRIPTION: &'static str = "Put this finished job's translation into its game instance, keeping a backup to undo. The game must be closed; when the app cannot tell, it asks the person in the export window.";
    const WAIT: Duration = PERSON;
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UndoApply {}

impl Forwarded for UndoApply {
    const NAME: &'static str = "undo_apply";
    const DESCRIPTION: &'static str = "Take this job's translation back out of its game instance and restore the files the apply replaced. The game must be closed.";
    const WAIT: Duration = PERSON;
}
