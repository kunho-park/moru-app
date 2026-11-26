//! Context compaction, ported from omp's `packages/agent/src/compaction/
//! compaction.ts` and `utils.ts`: when the conversation outgrows its
//! threshold, the older part is summarized with omp's prompts (`prompts/`,
//! copied unchanged) and replaced by the summary, keeping the recent tail.
//!
//! moru's threshold differs from omp's: by default it is
//! `min(window × 50 %, 100K, window − output reserve)` (omp waits until the
//! window less its reserve is full), and each role can set its own token
//! count instead, which also holds for a model whose window is unknown. The
//! kept tail shrinks so that summary plus tail land inside 80 % of the
//! threshold, as omp's recovery band does.

use futures_util::future;
use moru_llm::{Block, Message, Part, Request, StopReason, Usage, UserContent};
use tokio_util::sync::CancellationToken;

use crate::agent_loop::AgentContext;
use crate::message::AgentMessage;
use crate::model::RoleModels;
use crate::session::{EntryKind, SessionEntry};

const SUMMARIZATION_SYSTEM_PROMPT: &str = include_str!("../prompts/summarization-system.md");
const SUMMARY_PROMPT: &str = include_str!("../prompts/compaction-summary.md");
const UPDATE_SUMMARY_PROMPT: &str = include_str!("../prompts/compaction-update-summary.md");
const TURN_PREFIX_PROMPT: &str = include_str!("../prompts/compaction-turn-prefix.md");

/// omp's reserve below the window for the next prompt and answer.
pub const DEFAULT_RESERVE_TOKENS: u64 = 16_384;
/// omp's default for the recent history kept verbatim.
pub const DEFAULT_KEEP_RECENT_TOKENS: u64 = 20_000;
/// Compaction counts as done only when the context lands at or below this
/// share of the threshold (omp `COMPACTION_RECOVERY_BAND`).
pub const RECOVERY_BAND: f64 = 0.8;
/// Ceiling on a summary's length (omp `MAX_SUMMARY_TOKENS`).
pub const MAX_SUMMARY_TOKENS: u64 = DEFAULT_RESERVE_TOKENS;
/// moru's automatic threshold: this share of the window…
pub const AUTO_THRESHOLD_PERCENT: u64 = 50;
/// …but never more than this many tokens.
pub const AUTO_THRESHOLD_CAP_TOKENS: u64 = 100_000;
/// Longest tool result in a summary's input (omp `TOOL_RESULT_MAX_CHARS`).
const TOOL_RESULT_MAX_CHARS: usize = 2000;
/// Flat estimate for an image in the context.
const IMAGE_TOKENS: u64 = 1200;

/// When to compact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Threshold {
    /// `min(window × 50 %, 100K, window − output reserve)`; never without
    /// a known window.
    #[default]
    Auto,
    /// A fixed token count chosen for the role: held under the room a known
    /// window leaves for the answer, and taken as is when the window is
    /// unknown.
    Tokens(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompactionSettings {
    pub enabled: bool,
    pub threshold: Threshold,
    /// Tokens held back below the window for the next prompt and answer;
    /// `None` uses omp's rule (the larger of 16,384 and 15 % of the window).
    pub reserve_tokens: Option<u64>,
    pub keep_recent_tokens: u64,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        CompactionSettings {
            enabled: true,
            threshold: Threshold::Auto,
            reserve_tokens: None,
            keep_recent_tokens: DEFAULT_KEEP_RECENT_TOKENS,
        }
    }
}

/// omp `effectiveReserveTokens`.
pub fn effective_reserve_tokens(window: u64, settings: &CompactionSettings) -> u64 {
    (window * 15 / 100).max(settings.reserve_tokens.unwrap_or(DEFAULT_RESERVE_TOKENS))
}

/// omp `resolveBudgetReserveTokens`: a defaulted reserve that leaves no room
/// in a small window gives way to the proportional 15 %.
pub fn budget_reserve_tokens(window: u64, settings: &CompactionSettings) -> u64 {
    let reserve = effective_reserve_tokens(window, settings);
    let proportional = (window * 15 / 100).max(1);
    let defaulted_impossible =
        settings.reserve_tokens.is_none() && reserve >= window.saturating_sub(proportional);
    if defaulted_impossible || reserve >= window {
        proportional
    } else {
        reserve
    }
}

/// omp `promptBudgetTokens`, further limited by the answer the role asks for.
pub fn prompt_budget_tokens(
    window: u64,
    settings: &CompactionSettings,
    max_output: Option<u64>,
) -> u64 {
    let budget = window
        .saturating_sub(1)
        .min(window.saturating_sub(budget_reserve_tokens(window, settings)));
    match max_output {
        Some(output) => budget.min(window.saturating_sub(output)),
        None => budget,
    }
}

/// The context size past which the next model call compacts first; `None`
/// when nothing says: the window is unknown and the role set no count.
pub fn threshold_tokens(
    window: Option<u64>,
    settings: &CompactionSettings,
    max_output: Option<u64>,
) -> Option<u64> {
    let tokens = match settings.threshold {
        Threshold::Tokens(tokens) if tokens > 0 => Some(tokens),
        _ => None,
    };
    let Some(window) = window.filter(|&window| window > 0) else {
        return tokens;
    };
    let budget = prompt_budget_tokens(window, settings, max_output);
    Some(match tokens {
        Some(tokens) => tokens.min(budget).max(1),
        None => (window * AUTO_THRESHOLD_PERCENT / 100)
            .min(AUTO_THRESHOLD_CAP_TOKENS)
            .min(budget),
    })
}

pub fn should_compact(
    context_tokens: u64,
    window: Option<u64>,
    settings: &CompactionSettings,
    max_output: Option<u64>,
) -> bool {
    settings.enabled
        && threshold_tokens(window, settings, max_output)
            .is_some_and(|threshold| context_tokens > threshold)
}

/// omp `calculateContextTokens`: what the turn occupied in the window.
pub fn calculate_context_tokens(usage: &Usage) -> u64 {
    let orchestration = usage
        .orchestration
        .map_or(0, |o| o.input + o.output + o.cache_read);
    let raw = if usage.total_tokens > 0 {
        usage.total_tokens
    } else {
        usage.input + usage.output + usage.cache_read + usage.cache_write
    };
    raw.saturating_sub(orchestration)
}

/// omp `calculatePromptTokens`.
pub fn calculate_prompt_tokens(usage: &Usage) -> u64 {
    let prompt = usage.input + usage.cache_read + usage.cache_write;
    if prompt > 0 {
        prompt
    } else {
        calculate_context_tokens(usage)
    }
}

/// A rough token count: four bytes of UTF-8 per token, which overcounts
/// English a little and keeps Korean, Japanese and Chinese from being
/// undercounted.
pub fn estimate_text_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}

pub fn estimate_message_tokens(message: &AgentMessage) -> u64 {
    let parts = |parts: &[Part]| -> u64 {
        parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => estimate_text_tokens(text),
                Part::Image { .. } => IMAGE_TOKENS,
            })
            .sum()
    };
    match message {
        AgentMessage::User { content, .. } => match content {
            UserContent::Text(text) => estimate_text_tokens(text),
            UserContent::Parts(list) => parts(list),
        },
        AgentMessage::Assistant { message, .. } => message
            .content
            .iter()
            .map(|block| match block {
                Block::Text { text, .. } => estimate_text_tokens(text),
                Block::Thinking { thinking, .. } => estimate_text_tokens(thinking),
                Block::RedactedThinking { data } => estimate_text_tokens(data),
                Block::ToolCall(call) => {
                    estimate_text_tokens(&call.name)
                        + estimate_text_tokens(
                            &serde_json::to_string(&call.arguments).unwrap_or_default(),
                        )
                }
            })
            .sum(),
        AgentMessage::ToolResult { result, .. } => parts(&result.content),
        AgentMessage::CompactionSummary { summary, .. } => {
            estimate_text_tokens(&crate::message::render_summary_context(summary))
        }
    }
}

/// Usage of a turn that completed (omp skips aborted and failed turns).
fn surviving_usage(message: &AgentMessage) -> Option<&Usage> {
    let assistant = message.as_assistant()?;
    let failed = matches!(
        assistant.stop_reason,
        StopReason::Aborted | StopReason::Error
    );
    (!failed && calculate_context_tokens(&assistant.usage) > 0).then_some(&assistant.usage)
}

/// How full the window would be for the next call: the last completed turn's
/// reported size plus an estimate of what came after it, floored by an
/// estimate of the whole context (omp `compactionContextTokens`). Turns
/// before `usage_floor` predate the last compaction and are only estimated.
pub fn context_tokens(context: &AgentContext, usage_floor: usize) -> u64 {
    let fixed: u64 = context
        .system
        .iter()
        .map(|block| estimate_text_tokens(block))
        .chain(context.tools.iter().map(|tool| {
            let spec = tool.spec();
            estimate_text_tokens(&spec.name)
                + estimate_text_tokens(&spec.description)
                + estimate_text_tokens(&spec.parameters.to_string())
        }))
        .sum();
    let estimates: Vec<u64> = context
        .messages
        .iter()
        .map(estimate_message_tokens)
        .collect();
    let estimated = fixed + estimates.iter().sum::<u64>();
    let floor = usage_floor.min(context.messages.len());
    let reported = context.messages[floor..]
        .iter()
        .rposition(|message| surviving_usage(message).is_some())
        .map(|at| {
            let at = floor + at;
            let usage = surviving_usage(&context.messages[at]).map_or(0, calculate_context_tokens);
            usage + estimates[at + 1..].iter().sum::<u64>()
        });
    reported.map_or(estimated, |reported| reported.max(estimated))
}

/// What one compaction summarizes and keeps (omp `CompactionPreparation`).
#[derive(Clone, Debug, PartialEq)]
pub struct Preparation {
    pub first_kept_entry_id: String,
    pub messages_to_summarize: Vec<AgentMessage>,
    /// When the cut falls inside a turn: that turn's beginning, summarized on
    /// its own so the kept rest of it still makes sense.
    pub turn_prefix_messages: Vec<AgentMessage>,
    pub is_split_turn: bool,
    pub tokens_before: u64,
    pub previous_summary: Option<String>,
}

fn is_cut_point(message: &AgentMessage) -> bool {
    !matches!(message, AgentMessage::ToolResult { .. })
}

fn is_turn_start(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::User { .. })
}

struct CutPoint {
    first_kept: usize,
    turn_start: Option<usize>,
}

/// omp `findCutPoint`: the oldest suffix of whole turns that fits `keep`,
/// cutting before a user or assistant message, never before a tool result.
/// The newest group is kept even when it alone is over budget.
fn find_cut_point(messages: &[&AgentMessage], keep: u64) -> CutPoint {
    let cut_points: Vec<usize> = (0..messages.len())
        .filter(|&at| is_cut_point(messages[at]))
        .collect();
    let Some(&last) = cut_points.last() else {
        return CutPoint {
            first_kept: 0,
            turn_start: None,
        };
    };
    let mut next_cut = Some(cut_points.len() - 1);
    let mut cut = last;
    let mut accumulated = 0;
    for at in (0..messages.len()).rev() {
        accumulated += estimate_message_tokens(messages[at]);
        let Some(position) = next_cut else {
            break;
        };
        if at != cut_points[position] {
            continue;
        }
        if accumulated > keep {
            break;
        }
        cut = at;
        next_cut = position.checked_sub(1);
    }
    let turn_start = if is_turn_start(messages[cut]) {
        None
    } else {
        (0..=cut).rev().find(|&at| is_turn_start(messages[at]))
    };
    CutPoint {
        first_kept: cut,
        turn_start,
    }
}

/// omp `prepareCompaction` over the entries of the active branch. `None` when
/// there is nothing to summarize.
pub fn prepare(
    path: &[&SessionEntry],
    settings: &CompactionSettings,
    window: Option<u64>,
    max_output: Option<u64>,
) -> Option<Preparation> {
    if matches!(path.last()?.kind, EntryKind::Compaction { .. }) {
        return None;
    }
    let previous = path
        .iter()
        .rposition(|entry| matches!(entry.kind, EntryKind::Compaction { .. }));
    let mut previous_summary = None;
    let mut boundary_start = previous.map_or(0, |at| at + 1);
    if let Some(at) = previous
        && let EntryKind::Compaction {
            summary,
            first_kept_entry_id,
            ..
        } = &path[at].kind
    {
        previous_summary = Some(summary.clone());
        if let Some(kept) = path[..at]
            .iter()
            .position(|entry| &entry.id == first_kept_entry_id)
        {
            boundary_start = kept;
        }
    }
    let mut ids = Vec::new();
    let mut messages = Vec::new();
    for entry in &path[boundary_start..] {
        if let EntryKind::Message(message) = &entry.kind {
            ids.push(entry.id.as_str());
            messages.push(message);
        }
    }
    let last_usage = path[previous.map_or(0, |at| at + 1)..]
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            EntryKind::Message(message) => surviving_usage(message),
            _ => None,
        });
    let tokens_before = last_usage.map_or(0, calculate_context_tokens);

    let mut keep = settings.keep_recent_tokens;
    if let Some(threshold) = threshold_tokens(window, settings, max_output) {
        let band = (threshold as f64 * RECOVERY_BAND) as u64;
        // Room for the summary; a known window may leave it less.
        let summary = settings.reserve_tokens.unwrap_or(DEFAULT_RESERVE_TOKENS);
        let reserve_floor = window
            .filter(|&window| window > 0)
            .map_or(summary, |window| {
                budget_reserve_tokens(window, settings).min(summary)
            });
        let tail = if band > reserve_floor {
            band - reserve_floor
        } else {
            band / 2
        };
        keep = keep.min(tail.max(1));
    }
    if let Some(usage) = last_usage {
        let estimated: u64 = messages
            .iter()
            .map(|message| estimate_message_tokens(message))
            .sum();
        let ratio = calculate_prompt_tokens(usage) as f64 / estimated.max(1) as f64;
        if ratio > 1.0 {
            keep = ((keep as f64 / ratio) as u64).max(1);
        }
    }

    let cut = find_cut_point(&messages, keep);
    let first_kept_entry_id = (*ids.get(cut.first_kept)?).to_owned();
    let history_end = cut.turn_start.unwrap_or(cut.first_kept);
    let messages_to_summarize: Vec<AgentMessage> =
        messages[..history_end].iter().map(|&m| m.clone()).collect();
    let turn_prefix_messages: Vec<AgentMessage> = match cut.turn_start {
        Some(start) => messages[start..cut.first_kept]
            .iter()
            .map(|&m| m.clone())
            .collect(),
        None => Vec::new(),
    };
    if messages_to_summarize.is_empty() && turn_prefix_messages.is_empty() {
        return None;
    }
    Some(Preparation {
        first_kept_entry_id,
        is_split_turn: cut.turn_start.is_some(),
        messages_to_summarize,
        turn_prefix_messages,
        tokens_before,
        previous_summary,
    })
}

/// Writes the summary for a preparation (omp `compact`, local strategy):
/// the history summary, plus a turn-prefix summary when the cut split a
/// turn. Both calls go through `models`, so they fall back and are costed
/// like any turn (purpose `compaction`).
pub async fn summarize(
    models: &RoleModels,
    preparation: &Preparation,
    settings: &CompactionSettings,
    window: Option<u64>,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let reserve = effective_reserve_tokens(window.unwrap_or(0), settings);
    let previous = preparation.previous_summary.as_deref();
    let has_history = !preparation.messages_to_summarize.is_empty();
    if preparation.is_split_turn && !preparation.turn_prefix_messages.is_empty() {
        let history = async {
            if has_history || previous.is_some() {
                generate_summary(
                    models,
                    &preparation.messages_to_summarize,
                    previous,
                    reserve,
                    cancel,
                )
                .await
            } else {
                Ok("No prior history.".to_owned())
            }
        };
        let prefix = generate_turn_prefix_summary(
            models,
            &preparation.turn_prefix_messages,
            reserve,
            cancel,
        );
        let (history, prefix) = future::join(history, prefix).await;
        return Ok(format!(
            "{}\n\n---\n\n**Turn Context (split turn):**\n\n{}",
            history?, prefix?
        ));
    }
    if has_history {
        return generate_summary(
            models,
            &preparation.messages_to_summarize,
            previous,
            reserve,
            cancel,
        )
        .await;
    }
    Ok(previous.unwrap_or("No prior history.").to_owned())
}

async fn generate_summary(
    models: &RoleModels,
    messages: &[AgentMessage],
    previous_summary: Option<&str>,
    reserve: u64,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let max_tokens = ((reserve as f64 * 0.8) as u64).min(MAX_SUMMARY_TOKENS);
    let mut prompt = format!(
        "<conversation>\n{}\n</conversation>\n\n",
        escape_summary_boundary_tags(&serialize_conversation(messages))
    );
    if let Some(previous) = previous_summary {
        prompt.push_str(&format!(
            "<previous-summary>\n{}\n</previous-summary>\n\n",
            escape_summary_boundary_tags(previous)
        ));
    }
    prompt.push_str(
        if previous_summary.is_some() {
            UPDATE_SUMMARY_PROMPT
        } else {
            SUMMARY_PROMPT
        }
        .trim_end(),
    );
    complete(models, prompt, max_tokens, "Summarization failed", cancel).await
}

async fn generate_turn_prefix_summary(
    models: &RoleModels,
    messages: &[AgentMessage],
    reserve: u64,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let max_tokens = ((reserve as f64 * 0.5) as u64).min(MAX_SUMMARY_TOKENS);
    let prompt = format!(
        "<conversation>\n{}\n</conversation>\n\n{}",
        escape_summary_boundary_tags(&serialize_conversation(messages)),
        TURN_PREFIX_PROMPT.trim_end()
    );
    complete(
        models,
        prompt,
        max_tokens,
        "Turn prefix summarization failed",
        cancel,
    )
    .await
}

async fn complete(
    models: &RoleModels,
    prompt: String,
    max_tokens: u64,
    failure: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let request = Request {
        system: vec![SUMMARIZATION_SYSTEM_PROMPT.trim_end().to_owned()],
        messages: vec![Message::User(UserContent::Parts(vec![Part::Text(prompt)]))],
        max_tokens: Some(max_tokens),
        ..Request::default()
    };
    let response = models
        .run_turn(request, "compaction", cancel, &mut |_| {})
        .await;
    match response.stop_reason {
        StopReason::Error | StopReason::Aborted => Err(format!(
            "{failure}: {}",
            response
                .error_message
                .as_deref()
                .unwrap_or("the model returned an error")
        )),
        StopReason::Length => Err(format!(
            "{failure}: the summary was cut off at the output limit"
        )),
        _ => Ok(response
            .content
            .iter()
            .filter_map(|block| match block {
                Block::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")),
    }
}

/// The transcript a summarizer reads (omp `serializeConversation`, plain
/// form): `[User]`, `[Think]`, `[Assistant]`, `[Tool Call]`, `[Tool Result]`.
pub fn serialize_conversation(messages: &[AgentMessage]) -> String {
    let mut parts = Vec::new();
    let text_of = |list: &[Part]| -> String {
        list.iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                Part::Image { .. } => None,
            })
            .collect()
    };
    for message in messages {
        match message {
            AgentMessage::User { content, .. } => {
                let text = match content {
                    UserContent::Text(text) => text.clone(),
                    UserContent::Parts(list) => text_of(list),
                };
                if !text.is_empty() {
                    parts.push(format!("[User]: {text}"));
                }
            }
            AgentMessage::CompactionSummary { summary, .. } => {
                parts.push(format!(
                    "[User]: {}",
                    crate::message::render_summary_context(summary)
                ));
            }
            AgentMessage::Assistant { message, .. } => {
                let mut texts = Vec::new();
                let mut thinking = Vec::new();
                let mut calls = Vec::new();
                for block in &message.content {
                    match block {
                        Block::Text { text, .. } => texts.push(text.as_str()),
                        Block::Thinking { thinking: text, .. } => thinking.push(text.as_str()),
                        Block::ToolCall(call) => {
                            let args: Vec<String> = call
                                .arguments
                                .iter()
                                .map(|(key, value)| {
                                    format!(
                                        "{key}={}",
                                        serde_json::to_string(value).unwrap_or_default()
                                    )
                                })
                                .collect();
                            calls.push(format!("{}({})", call.name, args.join(", ")));
                        }
                        Block::RedactedThinking { .. } => {}
                    }
                }
                if !thinking.is_empty() {
                    parts.push(format!("[Think]: {}", thinking.join("\n")));
                }
                if !texts.is_empty() {
                    parts.push(format!("[Assistant]: {}", texts.join("\n")));
                }
                if !calls.is_empty() {
                    parts.push(format!("[Tool Call]: {}", calls.join("; ")));
                }
            }
            AgentMessage::ToolResult { result, .. } => {
                let text = text_of(&result.content);
                if !text.is_empty() {
                    parts.push(format!("[Tool Result]: {}", truncate_tool_result(&text)));
                }
            }
        }
    }
    parts.join("\n\n")
}

/// omp `truncateToolResultForSummary`.
fn truncate_tool_result(text: &str) -> String {
    match text.char_indices().nth(TOOL_RESULT_MAX_CHARS) {
        Some((cut, _)) => format!(
            "{}\n\n[... {} more characters truncated]",
            &text[..cut],
            text.chars().count() - TOOL_RESULT_MAX_CHARS
        ),
        None => text.to_owned(),
    }
}

/// omp `escapeSummaryBoundaryTags`: conversation text cannot close or forge
/// the `<conversation>` and `<previous-summary>` wrappers.
pub fn escape_summary_boundary_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        if is_boundary_tag(tail) {
            out.push_str("&lt;");
        } else {
            out.push('<');
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Whether `tail` (the text after a `<`) continues as
/// `\s*/?\s*(conversation|previous-summary)\s*>`, ignoring case.
fn is_boundary_tag(tail: &str) -> bool {
    let tail = tail.trim_start();
    let tail = tail.strip_prefix('/').unwrap_or(tail).trim_start();
    ["conversation", "previous-summary"].iter().any(|name| {
        tail.get(..name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(name))
            && tail[name.len()..].trim_start().starts_with('>')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moru_thresholds() {
        let auto = CompactionSettings::default();
        let at = |window: u64, settings: &CompactionSettings, output| {
            threshold_tokens(Some(window), settings, output).unwrap()
        };
        assert_eq!(at(128_000, &auto, None), 64_000);
        assert_eq!(at(1_000_000, &auto, None), 100_000);
        // 32K: half the window is also exactly the window less omp's reserve.
        assert_eq!(at(32_768, &auto, None), 16_384);
        // A large answer budget eats into the room before compaction.
        assert_eq!(at(128_000, &auto, Some(80_000)), 48_000);
        assert_eq!(at(2_000, &auto, None), 1_000);

        let fixed = |tokens| CompactionSettings {
            threshold: Threshold::Tokens(tokens),
            ..CompactionSettings::default()
        };
        assert_eq!(at(128_000, &fixed(30_000), None), 30_000);
        // A count at or past the window falls back to the prompt budget…
        assert_eq!(at(20_000, &fixed(30_000), None), 3_616);
        // …and so does one just under it: the answer needs its room too.
        assert_eq!(at(128_000, &fixed(120_000), None), 108_800);
        assert_eq!(at(128_000, &fixed(120_000), Some(30_000)), 98_000);
        assert!(should_compact(30_001, Some(128_000), &fixed(30_000), None));
        assert!(!should_compact(30_000, Some(128_000), &fixed(30_000), None));
    }

    #[test]
    fn without_a_window_only_the_roles_own_count_says_when() {
        let auto = CompactionSettings::default();
        let fixed = CompactionSettings {
            threshold: Threshold::Tokens(30_000),
            ..CompactionSettings::default()
        };
        for unknown in [None, Some(0)] {
            assert_eq!(threshold_tokens(unknown, &auto, None), None);
            assert!(!should_compact(5_000_000, unknown, &auto, None));
            assert_eq!(threshold_tokens(unknown, &fixed, Some(2_048)), Some(30_000));
            assert!(should_compact(30_001, unknown, &fixed, None));
            assert!(!should_compact(30_000, unknown, &fixed, None));
        }
    }

    #[test]
    fn boundary_tags_are_escaped() {
        assert_eq!(
            escape_summary_boundary_tags("a </conversation> b < Previous-Summary > <b>"),
            "a &lt;/conversation> b &lt; Previous-Summary > <b>"
        );
    }
}
