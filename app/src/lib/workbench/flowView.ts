import { progressOf, type ChatRun, type ConnectView, type Cost, type DoneView, type Offer, type PackRow, type StartView, type WorkView } from './flow';
import { duration, price, usd } from './flowFigures';
import { aiDisplayName, fixLabel, fmt, needCopy, withInstrument, type FlowCopy } from './flowCopy';
import type { AiConnection, Locale } from './ipc';
import { launcherName } from './launcherCopy';
import { isAccount, providerName } from './providers';
import { picturesLeftOut } from './scope';

// Pure view-decision helpers shared by the step components and unit tests.

export type ConnectPrimary =
  | { kind: 'looking' }
  /** The browser waits for the person; pressing calls it off. */
  | { kind: 'waiting'; label: string }
  | { kind: 'code'; label: string }
  | { kind: 'use'; provider: string; label: string }
  | { kind: 'signin'; provider: string; label: string }
  /** The form for a key or a server: sends it, or opens it. */
  | { kind: 'save-key' | 'form'; label: string };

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

/** What pressing one of the AIs does while it cannot translate yet. `install`: Claude Code is missing or too old. */
export function connectionAction({ provider, state }: AiConnection): 'use' | 'signin' | 'install' | 'again' {
  if (state === 'ready') return 'use';
  if (state === 'not_installed' || state === 'too_old') return 'install';
  return isAccount(`${provider}/`) && state !== 'offline' && !(provider === 'claude-code' && state === 'failed') ? 'signin' : 'again';
}

/** The big button. `form`: the key form is open. `chosen`: the AI the person picked from the list. */
export function connectPrimaryAction(connect: ConnectView, t: FlowCopy, form = false, chosen: string | null = null, locale: Locale = 'ko'): ConnectPrimary {
  const { signIn, found } = connect;
  if (signIn?.step === 'device') return { kind: 'code', label: t.openCodeBrowser };
  if (signIn?.step === 'opening' || signIn?.step === 'browser') return { kind: 'waiting', label: t.cancelSignIn };
  if (form) return { kind: 'save-key', label: t.connectAndStart };
  if (found === null) return { kind: 'looking' };
  const list = visibleConnections(found);
  // Trying once more is no help to an account that may not use it.
  const again = signIn && !(signIn.step === 'failed' && signIn.cause === 'not-eligible') ? signIn.provider : null;
  const works = list.filter(item => item.state === 'ready');
  const ready = works.find(item => item.provider === chosen) ?? (again ? undefined : works[0]);
  if (ready) return { kind: 'use', provider: ready.provider, label: fmt(t.startWithAi, { name: withInstrument(connectionName(ready, t), locale) }) };
  if (again) return { kind: 'signin', provider: again, label: t.retrySignIn };
  const other = list.find(item => item.provider !== signIn?.provider && connectionAction(item) === 'signin');
  if (other) return { kind: 'signin', provider: other.provider, label: fmt(t.signInWith, { name: aiDisplayName(other.provider, t, providerName) }) };
  return { kind: 'form', label: t.connectWithApiKey };
}

/** An organization that pays goes by its own name. */
function connectionName({ provider, kind, account }: AiConnection, t: FlowCopy): string {
  return provider === 'claude-code' && kind === 'key' && account ? account : aiDisplayName(provider, t, providerName);
}

export function packPrimaryCta(row: PackRow, t: FlowCopy): string {
  if (row.state === 'open') return t.viewRunning;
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

/** 「5시간 한도의 12% · 주간 한도의 2%」, empty when the provider says nothing of it. */
export function planUseLine(use: DoneView['planUse'], t: FlowCopy): string {
  const part = (percent: number | null, words: string) => percent === null ? [] : [fmt(words, { n: Math.max(1, Math.round(percent)) })];
  return use.flatMap(({ session, week }) => [...part(session, t.planSession), ...part(week, t.planWeek)]).join(' · ');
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

/** What a button that asks an AI comes to, for right beside it. */
export function priceNote(cost: Cost, locale: Locale, t: FlowCopy): string {
  const cap = formatCapLine(cost, t);
  return cost.usd && cap ? `${formatOfferPrice(cost, locale, t).primary} · ${cap}` : cap ?? formatOfferPrice(cost, locale, t).primary;
}

export function formatOfferTime(minutes: Offer['minutes'], locale: Locale, t: FlowCopy): string {
  return minutes ? duration(minutes, locale) : t.timeUnknown;
}

export type StartActionInfo = {
  headline: string;
  ctaLabel: string;
  ctaKind: 'begin' | 'connect-ai' | 'restore-scope';
  disabled: boolean;
  /** Under the button: who pays and up to what, or the limit that keeps it from starting. */
  note: string | null;
};

export function startActionInfo(start: StartView, locale: Locale, t: FlowCopy): StartActionInfo {
  const num = new Intl.NumberFormat(locale).format(start.lines);
  if (start.blocked === 'no_ai') {
    return { headline: t.startTitleNoAi, ctaLabel: t.startCtaConnectAi, ctaKind: 'connect-ai', disabled: false, note: null };
  }
  if (start.blocked === 'nothing') {
    return { headline: t.startTitleNothing, ctaLabel: t.startCtaRestoreAll, ctaKind: 'restore-scope', disabled: false, note: null };
  }
  const updated = start.kept > 0 && !start.map;
  const packWay = Boolean(start.map && start.scope.way === 'pack');
  const picturesOnly = Boolean(start.lines === 0 && (start.pictures ?? 0) > 0 && !picturesLeftOut(start.scope) && !packWay);
  const picNum = new Intl.NumberFormat(locale).format(start.pictures ?? 0);
  const headline = start.map
    ? packWay
      ? picturesOnly
        ? fmt(t.startTitleMapPackPictures, { pictures: picNum })
        : fmt(t.startTitleMapPack, { lines: num })
      : picturesOnly
        ? fmt(t.startTitleMapPictures, { pictures: picNum })
        : fmt(t.startTitleMap, { lines: num })
    : picturesOnly
      ? fmt(t.startTitlePackPictures, { pictures: picNum })
      : updated
        ? fmt(t.startTitleUpdated, { lines: num })
        : fmt(t.startTitleFresh, { lines: num });
  const baseCta = start.map
    ? packWay ? t.startCtaMapPack : t.startCtaMap
    : updated
      ? fmt(t.startCtaUpdated, { lines: num })
      : t.startCtaFresh;
  const ctaLabel = start.blocked === 'counting' ? t.startCounting : start.blocked === 'starting' ? t.startStarting : baseCta;
  const cost = activeOfferCost(chosenOffer(start), start.slow)?.cost ?? null;
  return {
    headline,
    ctaLabel,
    ctaKind: 'begin',
    disabled: start.blocked !== null || !start.offers?.length,
    note: start.blocked === 'limit_unpriced' && cost?.unpriced && start.limitUsd !== null
      ? fmt(t.capLineRefused, { model: cost.unpriced, cap: usd(start.limitUsd) })
      : formatCapLine(cost, t),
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
    const danger = work.need.what === 'folder' || work.need.what === 'map_pack' || work.need.what === 'disk' || work.need.what === 'trouble';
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

type DoneButton =
  | 'play-game' | 'open-launcher' | 'other-pack' | 'open-map-folder' | 'apply-now' | 'find-folder' | 'send-fixes' | 'retry-left' | 'review'
  | 'save-zip' | 'save-pack';
export type DonePrimary = {
  kind: DoneButton;
  label: string;
  secondaryKind: DoneButton | null;
  secondaryLabel: string | null;
  headline: string;
  emblemTone: 'sage' | 'warn' | 'info';
};

export function donePrimaryAction(done: DoneView, locale: Locale, t: FlowCopy): DonePrimary {
  const num = new Intl.NumberFormat(locale);
  type Button = { kind: DoneButton; label: string };
  const launcher = done.job.pack.launcher ? launcherName(done.job.pack.launcher) : '';
  const other: Button = { kind: 'other-pack', label: t.ctaOtherPack };
  const play: Button = done.play === 'start' ? { kind: 'play-game', label: t.ctaLaunchGame }
    : done.play === 'open' && launcher ? { kind: 'open-launcher', label: fmt(t.ctaOpenLauncher, { launcher }) } : other;
  const left = num.format(done.quality?.left ?? done.left.reduce((sum, item) => sum + item.lines, 0));
  const retry: Button | null = done.left.length > 0 && !done.retry.running && !done.takenFrom
    ? { kind: 'retry-left', label: fmt(t.ctaRetryLeft, { n: left }) } : null;
  const send: Button | null = done.behind.place || done.behind.share ? { kind: 'send-fixes', label: t.ctaSendFixes } : null;
  const say = (headline: string, emblemTone: DonePrimary['emblemTone'], first: Button, second: Button | null): DonePrimary => ({
    ...first, headline, emblemTone,
    secondaryKind: second && second.kind !== first.kind ? second.kind : null,
    secondaryLabel: second && second.kind !== first.kind ? second.label : null,
  });

  const { place } = done;
  const { map } = done.job.pack;
  const packWay = Boolean(map && (done.copy?.way === 'pack' || done.job.way === 'pack'));
  const now: Button = { kind: 'apply-now', label: map ? (packWay ? t.ctaMakePack : t.ctaMakeCopy) : t.ctaApplyGameNow };
  if (place.state === 'waiting' && place.hold === 'folder') {
    return say(t.doneFolderTitle, 'warn', { kind: 'find-folder', label: t.fix_find_folder }, other);
  }
  if (place.state === 'waiting' && place.hold === 'game_unsure') {
    return say(t.doneUnsureTitle, 'warn', { kind: 'apply-now', label: t.ctaGameIsClosed }, other);
  }
  if (place.state === 'waiting' && place.hold === 'game') return say(t.doneRunningTitle, 'info', now, other);
  const folder: Button | null = done.copy
    ? { kind: 'open-map-folder', label: packWay ? t.ctaOpenPackFolder : t.ctaOpenMapFolder }
    : done.job.pack.zip ? { kind: 'open-map-folder', label: t.ctaOpenFolder } : null;
  const packOnlyBtn: Button | null = !packWay && done.packOnly ? { kind: 'save-pack', label: t.ctaSavePack } : null;
  if (folder) {
    const headline = done.copy ? (packWay ? t.doneMapPackTitle : t.doneMapTitle) : t.doneTitle;
    if (send) return say(t.behindTitle, 'warn', send, folder);
    if (done.copy && done.packOnly?.full && packOnlyBtn) {
      return say(headline, 'sage', packOnlyBtn, retry ?? folder);
    }
    return say(headline, 'sage', folder, retry ?? (done.copy && !packWay ? { kind: 'save-zip', label: t.ctaSaveZip } : other));
  }
  if (map && done.packOnly?.full && packOnlyBtn && place.state === 'done') {
    return say(t.doneMapTitle, 'sage', packOnlyBtn, retry ?? { kind: 'save-zip', label: t.ctaSaveZip });
  }
  if (place.state === 'failed') return say(map ? (packWay ? t.doneFailedPackTitle : t.doneFailedCopyTitle) : t.doneFailedPlaceTitle, 'warn', now, other);
  if (place.state === 'off') return say(done.takenOut ? t.doneTakenOutTitle : t.doneTitle, done.takenOut ? 'info' : 'sage', now, send ?? other);
  if (send) return say(t.behindTitle, 'warn', send, play);
  if (done.older) return say(t.doneV20Title, 'info', { kind: 'review', label: t.ctaReviewAll }, play);
  if (retry) return say(fmt(t.donePartialTitle, { n: left }), 'warn', retry, play);
  return say(t.doneTitle, 'sage', play, other);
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
