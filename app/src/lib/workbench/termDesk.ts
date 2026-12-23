import type { Locale, TermCandidates, TermMessage, TermProposals } from './ipc';
import { laneName } from './laneFiles.svelte';
import type { TermText } from './termCopy';

/** terms.jsonl keeps the newest 2,000 messages; so does the view. */
export const termLimit = 2_000;

type Party = TermMessage['from'];

/** Consecutive messages of one kind from one speaker read as one turn. */
export type TermTurn = { key: number; from: Party; kind: TermMessage['kind']; at: number; messages: TermMessage[] };

export type TermThread = {
  turns: TermTurn[];
  /** Questions no later answer with the same term settled, oldest first. */
  open: TermMessage[];
  /** The answer that settled each question, by question id. */
  answers: Map<number, TermMessage>;
  /** The file of the lane each answer went back to, by answer id. */
  lanes: Map<number, string>;
  /** The newest ledger version any message carried. */
  ledger: number;
  questions: number;
  replies: number;
};

/** The saved record and this session's events: one message per id, oldest first. */
export function mergeTerms(saved: readonly TermMessage[], live: readonly TermMessage[]): TermMessage[] {
  const byId = new Map<number, TermMessage>();
  for (const message of saved) byId.set(message.id, message);
  for (const message of live) byId.set(message.id, message);
  return [...byId.values()].sort((a, b) => a.id - b.id).slice(-termLimit);
}

function sameParty(a: Party, b: Party): boolean {
  if (a.kind !== 'lane' || b.kind !== 'lane') return a.kind === b.kind;
  return a.request_id === b.request_id && a.file === b.file;
}

/** An answer settles every earlier question with its exact term; a later
 * question about the same term waits for a later answer. */
export function termThread(messages: readonly TermMessage[]): TermThread {
  const turns: TermTurn[] = [];
  const waiting = new Map<string, TermMessage[]>();
  const answers = new Map<number, TermMessage>();
  const lanes = new Map<number, string>();
  // Request ids restart with each run: an answer goes back to the latest lane that used its id.
  const asked = new Map<number, string>();
  let ledger = 0, questions = 0, replies = 0;
  for (const message of messages) {
    ledger = Math.max(ledger, message.ledger);
    if (message.kind === 'question') {
      questions++;
      const queue = waiting.get(message.term);
      if (queue) queue.push(message);
      else waiting.set(message.term, [message]);
      if (message.from.kind === 'lane') asked.set(message.from.request_id, message.from.file);
    } else if (message.kind === 'answer') {
      replies++;
      for (const question of waiting.get(message.term) ?? []) answers.set(question.id, message);
      waiting.delete(message.term);
      const file = message.to.kind === 'lane' ? asked.get(message.to.request_id) : undefined;
      if (file !== undefined) lanes.set(message.id, file);
    }
    const last = turns.at(-1);
    if (last && last.kind === message.kind && sameParty(last.from, message.from)) last.messages.push(message);
    else turns.push({ key: message.id, from: message.from, kind: message.kind, at: message.at_ms, messages: [message] });
  }
  const open = [...waiting.values()].flat().sort((a, b) => a.id - b.id);
  return { turns, open, answers, lanes, ledger, questions, replies };
}

/** Lanes whose question still waits for the term agent. */
export function askingLanes(messages: readonly TermMessage[]): Set<number> {
  return new Set(termThread(messages).open.flatMap(question => question.from.kind === 'lane' ? [question.from.request_id] : []));
}

/** Files whose lane has a question still waiting for the term agent. */
export function askingFiles(messages: readonly TermMessage[]): Set<string> {
  return new Set(termThread(messages).open.flatMap(question => question.from.kind === 'lane' ? [question.from.file] : []));
}

/** The newest turns holding at least `limit` messages, and how many older messages stay hidden. */
export function recentTurns(turns: readonly TermTurn[], limit: number): { shown: TermTurn[]; hidden: number } {
  let count = 0, start = turns.length;
  while (start > 0 && count < limit) count += turns[--start]!.messages.length;
  let hidden = 0;
  for (let i = 0; i < start; i++) hidden += turns[i]!.messages.length;
  return { shown: turns.slice(start), hidden };
}

/** Who speaks or is spoken to: a lane by the mod a player knows, its request number and file. */
export type TermParty = { name: string; request: number | null; file: string | null };

/** A lane by its mod and request; the checker and the term agent by role. */
export function speaker(from: Party, text: TermText, locale?: Locale): TermParty {
  if (from.kind === 'lane') return { name: laneName(from.file, locale), request: from.request_id, file: from.file };
  return { name: from.kind === 'checker' ? text.checker : text.agent, request: null, file: null };
}

/** Where an answer went: the asking lane, or the channel for the checker's questions. */
export function recipient(message: TermMessage, thread: TermThread, text: TermText, locale?: Locale): TermParty {
  const to = message.to;
  if (to.kind !== 'lane') return { name: to.kind === 'channel' ? text.channel : text.agent, request: null, file: null };
  const file = thread.lanes.get(message.id) ?? null;
  return { name: file === null ? '' : laneName(file, locale), request: to.request_id, file };
}

/** Each question's term once, newest first: what moru.gg is asked about. */
export function questionTerms(messages: readonly TermMessage[]): string[] {
  const seen = new Set<string>();
  const terms: string[] = [];
  for (const message of messages.toReversed()) {
    const key = message.term.trim().toLowerCase();
    if (message.kind !== 'question' || !key || seen.has(key)) continue;
    seen.add(key);
    terms.push(message.term);
  }
  return terms;
}

/** moru.gg's contested groups by lowercased term. */
export function candidatesByTerm(groups: readonly TermCandidates[]): Map<string, TermCandidates[]> {
  const byTerm = new Map<string, TermCandidates[]>();
  for (const group of groups) {
    const key = group.term.trim().toLowerCase();
    byTerm.set(key, [...byTerm.get(key) ?? [], group]);
  }
  return byTerm;
}

/** The readings a question card shows as evidence: each once, most backed first. */
export function candidateTargets(groups: readonly TermCandidates[] | undefined): string[] {
  const targets: string[] = [];
  for (const group of groups ?? []) {
    for (const { target } of group.candidates) if (!targets.includes(target)) targets.push(target);
  }
  return targets;
}

/** A finished job's line for the terms it offered moru.gg; null when it offered none. */
export function proposalLine(summary: TermProposals | null | undefined, text: TermText, number: (n: number) => string): string | null {
  if (!summary || (!summary.sent && !summary.waiting)) return null;
  if (!summary.sent) return `${text.proposals.replace('{n}', number(summary.waiting))} · ${text.toSend}`;
  const parts = [text.proposals.replace('{n}', number(summary.sent)), text.accepted.replace('{n}', number(summary.accepted))];
  if (summary.waiting) parts.push(text.toSendCount.replace('{n}', number(summary.waiting)));
  return parts.join(' · ');
}
