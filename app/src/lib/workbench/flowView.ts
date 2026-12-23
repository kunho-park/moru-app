import { progressOf, type ChatRun, type ConnectView, type Cost, type DoneView, type Offer, type PackRow, type ResultSample, type StartView, type WorkView } from './flow';
import { duration, price, usd } from './flowFigures';
import { aiDisplayName, fixLabel, fmt, needCopy, withInstrument, type FlowCopy } from './flowCopy';
import type { AiConnection, Locale, ReviewRow, TextKind } from './ipc';
import { launcherName } from './launcherCopy';
import { providerName } from './providers';

// Pure view-decision helpers shared by the step components and unit tests.

export type ConnectPrimary =
  | { kind: 'looking' }
  | { kind: 'use'; provider: string; label: string }
  | { kind: 'signin'; provider: string; how: 'browser' | 'code'; label: string }
  | { kind: 'open-code'; url: string; code: string; label: string }
  | { kind: 'browser-wait'; label: string }
  | { kind: 'retry-signin'; provider: string; label: string }
  | { kind: 'api-key'; label: string };

/** Deduplicate Claude Code so a computer never displays two Claude Code rows. */
export function visibleConnections(found: readonly AiConnection[] | null): AiConnection[] {
  if (!found) return [];
  const seen = new Set<string>();
  const list: AiConnection[] = [];
  for (const item of found) {
    if (seen.has(item.provider)) continue;
    seen.add(item.provider);
    list.push(item);
  }
  return list;
}

export function aiBillingNote(item: AiConnection, t: FlowCopy): string {
  if (item.kind === 'local') return t.aiLocalNote;
  if (item.kind === 'key') {
    if (item.provider === 'claude-code' && item.account) return fmt(t.aiOrgNote, { org: item.account });
    return t.aiKeyNote;
  }
  return t.aiPlanNote;
}

export function aiStateLabel(state: AiConnection['state'], t: FlowCopy): string {
  const map: Record<AiConnection['state'], keyof FlowCopy> = {
    ready: 'aiStateReady',
    signed_out: 'aiStateSignedOut',
    expired: 'aiStateExpired',
    not_installed: 'aiStateNotInstalled',
    too_old: 'aiStateTooOld',
    needs_consent: 'aiStateNeedsConsent',
    offline: 'aiStateOffline',
    failed: 'aiStateFailed',
  };
  return t[map[state]];
}

export function connectPrimaryAction(connect: ConnectView, t: FlowCopy, apiMode = false, locale: Locale = 'ko'): ConnectPrimary {
  const { signIn, found } = connect;
  if (signIn) {
    if (signIn.step === 'device') return { kind: 'open-code', url: signIn.url, code: signIn.code, label: t.openCodeBrowser };
    if (signIn.step === 'opening' || signIn.step === 'browser') return { kind: 'browser-wait', label: t.cancelSignIn };
    if (signIn.step === 'failed' && signIn.cause === 'not-eligible') {
      return { kind: 'api-key', label: t.connectWithApiKey };
    }
    return { kind: 'retry-signin', provider: signIn.provider, label: t.retrySignIn };
  }
  if (apiMode) return { kind: 'api-key', label: t.connectAndStart };
  if (found === null) return { kind: 'looking' };
  const list = visibleConnections(found);
  const ready = list.find((item) => item.state === 'ready');
  if (ready) {
    const labelName = ready.provider === 'claude-code' && ready.kind === 'key' && ready.account
      ? ready.account
      : aiDisplayName(ready.provider, t, providerName);
    return { kind: 'use', provider: ready.provider, label: fmt(t.startWithAi, { name: withInstrument(labelName, locale) }) };
  }
  const codex = list.find((item) => item.provider === 'openai-codex' || item.provider === 'chatgpt');
  if (codex) {
    const name = aiDisplayName(codex.provider, t, providerName);
    return { kind: 'signin', provider: codex.provider, how: 'browser', label: fmt(t.signInWith, { name }) };
  }
  return { kind: 'api-key', label: t.connectWithApiKey };
}

export function packPrimaryCta(row: PackRow, t: FlowCopy): string {
  if (row.state === 'shared') return t.ctaTakeShared;
  if (row.state === 'updated') return t.ctaUpdatePack;
  if (row.state === 'translated') return t.ctaOpenPack;
  return t.ctaTranslate;
}

export function chosenOffer(start: StartView): Offer | null {
  if (!start.offers?.length) return null;
  return start.offers.find((item) => item.preset === start.chosen) ?? start.offers[0] ?? null;
}

export function activeOfferCost(offer: Offer | null, slow: boolean): { cost: Cost; minutes: Offer['minutes'] } | null {
  if (!offer) return null;
  if (slow && offer.slow) return { cost: offer.slow.cost, minutes: offer.slow.minutes };
  return { cost: offer.cost, minutes: offer.minutes };
}

export function formatOfferPrice(cost: Cost, locale: Locale, t: FlowCopy): { primary: string; secondary: string | null } {
  if (cost.unpriced) return { primary: t.priceUnknown, secondary: cost.unpriced };
  if (cost.payer.kind === 'free') return { primary: t.priceFree, secondary: null };
  if (cost.payer.kind === 'plan') {
    const share = cost.share
      ? fmt(t.planShareDetail, { low: Math.max(1, Math.round(cost.share[0] * 100)), high: Math.max(1, Math.round(cost.share[1] * 100)) })
      : null;
    return { primary: t.pricePlanShare, secondary: share };
  }
  if (cost.usd) {
    const formatted = price(cost.usd, locale);
    return { primary: formatted.about, secondary: `US${formatted.usd}` };
  }
  return { primary: t.priceUnknown, secondary: null };
}

export function formatCapLine(cost: Cost | null, t: FlowCopy): string | null {
  if (!cost) return null;
  if (cost.unpriced) return fmt(t.capLineUnpriced, { model: cost.unpriced });
  if (cost.payer.kind === 'free') return t.capLineFree;
  if (cost.payer.kind === 'plan') return t.capLinePlan;
  if (cost.capUsd != null) {
    const cap = usd(cost.capUsd);
    if (cost.payer.kind === 'organization' && cost.payer.account) {
      return fmt(t.capLineOrg, { cap, org: cost.payer.account });
    }
    return fmt(t.capLinePaid, { cap, payer: providerName(cost.payer.provider) });
  }
  return null;
}

export function formatOfferTime(minutes: Offer['minutes'], locale: Locale, t: FlowCopy): string {
  return minutes ? duration(minutes, locale) : t.timeUnknown;
}

export type StartActionInfo = {
  headline: string;
  ctaLabel: string;
  ctaKind: 'begin' | 'connect-ai' | 'restore-scope';
  disabled: boolean;
};

export function startActionInfo(start: StartView, locale: Locale, t: FlowCopy): StartActionInfo {
  const num = new Intl.NumberFormat(locale).format(start.lines);
  if (start.blocked === 'no_ai') {
    return { headline: t.startTitleNoAi, ctaLabel: t.startCtaConnectAi, ctaKind: 'connect-ai', disabled: false };
  }
  if (start.blocked === 'nothing') {
    return { headline: t.startTitleNothing, ctaLabel: t.startCtaRestoreAll, ctaKind: 'restore-scope', disabled: false };
  }
  const updated = start.kept > 0 && !start.map;
  const headline = start.map
    ? fmt(t.startTitleMap, { lines: num })
    : updated
      ? fmt(t.startTitleUpdated, { lines: num })
      : fmt(t.startTitleFresh, { lines: num });
  const baseCta = start.map
    ? t.startCtaMap
    : updated
      ? fmt(t.startCtaUpdated, { lines: num })
      : t.startCtaFresh;
  const ctaLabel = start.blocked === 'counting' ? t.startCounting : start.blocked === 'starting' ? t.startStarting : baseCta;
  return {
    headline,
    ctaLabel,
    ctaKind: 'begin',
    disabled: start.blocked === 'counting' || start.blocked === 'starting' || !start.offers?.length,
  };
}

/** Whole-run progress ratio 0..1; never shows 100% until all stages are complete. */
export function wholeRunProgress(work: WorkView): number | null {
  if (work.starting || work.job.status === 'queued') return null;
  const raw = work.job.progress ?? progressOf(work.stages);
  const allDone = work.stages.length > 0 && work.stages.every((stage) => stage.state === 'done');
  if (!allDone && raw >= 1) return 0.99;
  return Math.max(0, Math.min(1, raw));
}

export type WorkRecoveryAction =
  | { kind: 'none' }
  | { kind: 'fix'; label: string; tone: 'warn' | 'danger'; title: string; sub: string }
  | { kind: 'resume-other'; provider: string; label: string; tone: 'warn'; title: string }
  | { kind: 'check-now'; label: string; tone: 'warn'; title: string }
  | { kind: 'resume'; label: string; tone: 'info' | 'warn'; title: string };

export function workRecoveryAction(work: WorkView, locale: Locale, t: FlowCopy): WorkRecoveryAction {
  if (work.need) {
    const { title, sub } = needCopy(work.need.what, t);
    const lines = work.rest ? new Intl.NumberFormat(locale).format(work.rest.lines) : '';
    const danger = work.need.what === 'folder' || work.need.what === 'disk' || work.need.what === 'trouble';
    return {
      kind: 'fix',
      label: fixLabel(work.need.fix, t),
      tone: danger ? 'danger' : 'warn',
      title,
      sub: fmt(sub, { lines }),
    };
  }
  if (work.waiting) {
    const title = work.waiting.why === 'limit' ? t.workWaitLimitTitle
      : work.waiting.why === 'network' ? t.workWaitNetworkTitle
      : t.workWaitRetryTitle;
    // One that bills is the person's to choose, at its price.
    const alt = work.waiting.why === 'limit' ? work.others.find(({ cost }) => cost.payer.kind === 'free' || cost.payer.kind === 'plan') : undefined;
    if (alt) {
      const { provider } = alt.ai;
      const name = withInstrument(aiDisplayName(provider, t, providerName), locale);
      return { kind: 'resume-other', provider, label: fmt(t.ctaContinueOtherAi, { name }), tone: 'warn', title };
    }
    return { kind: 'check-now', label: t.ctaCheckNow, tone: 'warn', title };
  }
  if (work.job.status === 'stopped') return { kind: 'resume', label: t.ctaResume, tone: 'info', title: t.workStoppedTitle };
  if (work.job.status === 'paused') {
    return {
      kind: 'resume',
      label: t.ctaResume,
      tone: work.pausedBy === 'limit' ? 'warn' : 'info',
      title: work.pausedBy === 'limit' ? t.workPausedLimitTitle : t.workPausedTitle,
    };
  }
  return { kind: 'none' };
}

export type DonePrimary = {
  kind: 'play-game' | 'open-launcher' | 'other-pack' | 'open-map-folder' | 'apply-now' | 'retry-left' | 'review-all';
  label: string;
  secondaryKind: 'other-pack' | 'save-zip' | 'play-game' | 'open-launcher' | null;
  secondaryLabel: string | null;
  headline: string;
  emblemTone: 'sage' | 'warn' | 'info';
};

export function donePrimaryAction(done: DoneView, locale: Locale, t: FlowCopy): DonePrimary {
  const num = new Intl.NumberFormat(locale);
  const launcher = done.job.pack.launcher ? launcherName(done.job.pack.launcher) : '';
  const playAction = done.play === 'start'
    ? { kind: 'play-game' as const, label: t.ctaLaunchGame }
    : done.play === 'open' && launcher
      ? { kind: 'open-launcher' as const, label: fmt(t.ctaOpenLauncher, { launcher }) }
      : { kind: 'other-pack' as const, label: t.ctaOtherPack };

  if (done.copy) {
    return {
      kind: 'open-map-folder',
      label: t.ctaOpenMapFolder,
      secondaryKind: 'save-zip',
      secondaryLabel: t.ctaSaveZip,
      headline: t.doneMapTitle,
      emblemTone: 'sage',
    };
  }
  if (done.place.state === 'waiting' && done.place.hold === 'game_unsure') {
    return {
      kind: 'apply-now',
      label: t.ctaGameIsClosed,
      secondaryKind: 'other-pack',
      secondaryLabel: t.ctaOtherPack,
      headline: t.doneUnsureTitle,
      emblemTone: 'warn',
    };
  }
  if (done.place.state === 'waiting' && done.place.hold === 'game') {
    return {
      kind: 'apply-now',
      label: t.ctaApplyGameNow,
      secondaryKind: 'other-pack',
      secondaryLabel: t.ctaOtherPack,
      headline: t.doneRunningTitle,
      emblemTone: 'info',
    };
  }
  if (done.place.state === 'failed' || done.place.state === 'off') {
    return {
      kind: 'apply-now',
      label: t.ctaApplyGameNow,
      secondaryKind: 'other-pack',
      secondaryLabel: t.ctaOtherPack,
      headline: done.place.state === 'failed' ? t.doneFailedPlaceTitle : t.doneTakenOutTitle,
      emblemTone: done.place.state === 'failed' ? 'warn' : 'info',
    };
  }
  if (done.unreviewed) {
    return {
      kind: 'review-all',
      label: t.ctaReviewAll,
      secondaryKind: playAction.kind,
      secondaryLabel: playAction.label,
      headline: t.doneV20Title,
      emblemTone: 'info',
    };
  }
  if (done.left.length > 0 && !done.retry.running) {
    const leftCount = done.quality?.left ?? done.left.reduce((sum, item) => sum + item.lines, 0);
    return {
      kind: 'retry-left',
      label: fmt(t.ctaRetryLeft, { n: num.format(leftCount) }),
      secondaryKind: playAction.kind,
      secondaryLabel: playAction.label,
      headline: fmt(t.donePartialTitle, { n: num.format(leftCount) }),
      emblemTone: 'warn',
    };
  }
  return {
    kind: playAction.kind,
    label: playAction.label,
    secondaryKind: playAction.kind === 'other-pack' ? null : 'other-pack',
    secondaryLabel: playAction.kind === 'other-pack' ? null : t.ctaOtherPack,
    headline: t.doneTitle,
    emblemTone: 'sage',
  };
}

export function chatPriceButtonLabel(run: Extract<ChatRun, { state: 'price' }>, locale: Locale, t: FlowCopy): string {
  if (run.cost.unpriced || !run.cost.usd || run.cost.capUsd == null) return t.chatStartUnpriced;
  const { about } = price(run.cost.usd, locale);
  return fmt(t.chatStartWithPrice, { price: about, cap: usd(run.cost.capUsd) });
}

export function formatRelativeTime(ms: number, now: number, t: FlowCopy): string {
  const diffMin = Math.max(0, Math.round((now - ms) / 60_000));
  if (diffMin < 1) return t.timeNow;
  if (diffMin < 60) return fmt(t.timeMinAgo, { n: diffMin });
  const hours = Math.round(diffMin / 60);
  if (hours < 24) return fmt(t.timeHourAgo, { n: hours });
  return fmt(t.timeDayAgo, { n: Math.round(hours / 24) });
}

export function formatCountdown(targetMs: number, now: number, locale: Locale): string {
  const mins = Math.max(1, Math.round((targetMs - now) / 60_000));
  return duration([mins, mins], locale);
}

export function inferTextKind(file: string): TextKind {
  if (file.startsWith('level.dat!/') || file.startsWith('world/')) return 'world';
  if (/quest|ftbquests/i.test(file)) return 'quests';
  if (/patchouli|book|guide/i.test(file)) return 'books';
  if (/kubejs|script/i.test(file)) return 'scripts';
  if (/fancymenu|menu/i.test(file)) return 'menus';
  if (/advancement|data\//i.test(file)) return 'data';
  return 'language';
}

const stripFormatting = (text: string) =>
  text.replace(/(?:§|&)[0-9a-fk-orA-FK-OR]/g, '').replace(/\$\([^)]*\)|\/\$/g, '').replace(/\\n/g, ' ').replace(/\s+/g, ' ').trim();

/** Pick up to `max` real, varied translated lines (quest/book/dialogue, item name, refined) for Step 5. */
export function pickResultSamples(rows: readonly ReviewRow[], max = 3): ResultSample[] {
  type Candidate = { sample: ResultSample; bucket: 'story' | 'name' | 'other'; score: number };
  const candidates: Candidate[] = [];

  for (const row of rows) {
    if (row.status === 'failed' || !row.translated_text) continue;
    const source = stripFormatting(row.source_text);
    const text = stripFormatting(row.translated_text);
    if (!source || !text || source === text) continue;
    if (source.length < 3 || source.length > 180 || text.length > 220) continue;
    if (/\{\{[A-Z]+\d*\}\}|^https?:\/\//.test(text)) continue;

    const kind = inferTextKind(row.id.file);
    const isItemKey = /^(?:item|block|entity|biome|enchantment|effect|fluid)\./i.test(row.id.key);
    const isStory = kind === 'quests' || kind === 'books' || kind === 'world' || /subtitle|desc|dialogue|dialog|story|say/i.test(row.id.key);
    const bucket: Candidate['bucket'] = isStory ? 'story' : isItemKey || (kind === 'language' && source.length <= 36) ? 'name' : 'other';

    let score = 0;
    if (row.status === 'passed') score += 3;
    if (row.corrected) score += 2;
    if (bucket === 'story' && source.length >= 20 && source.length <= 120) score += 4;
    if (bucket === 'name' && source.length >= 5 && source.length <= 32 && !source.includes('%')) score += 4;
    if (!/[%{}]/.test(source)) score += 2;
    if (source.includes(' ')) score += 1;

    candidates.push({
      bucket,
      score,
      sample: { file: row.id.file, key: row.id.key, kind, source, text, corrected: Boolean(row.corrected) },
    });
  }

  candidates.sort((a, b) => b.score - a.score);
  const picked: ResultSample[] = [];
  const usedKeys = new Set<string>();
  const usedFiles = new Set<string>();

  const take = (predicate: (c: Candidate) => boolean) => {
    const match = candidates.find((c) => !usedKeys.has(`${c.sample.file}\0${c.sample.key}`) && predicate(c));
    if (!match) return false;
    usedKeys.add(`${match.sample.file}\0${match.sample.key}`);
    usedFiles.add(match.sample.file);
    picked.push(match.sample);
    return true;
  };

  // Prefer one story/quest/dialogue line, one crisp item/name, then one from a fresh file or corrected line.
  take((c) => c.bucket === 'story');
  if (picked.length < max) take((c) => c.bucket === 'name');
  if (picked.length < max) take((c) => Boolean(c.sample.corrected) && !usedFiles.has(c.sample.file));
  if (picked.length < max) take((c) => !usedFiles.has(c.sample.file));
  while (picked.length < max) {
    if (!take(() => true)) break;
  }
  return picked;
}
