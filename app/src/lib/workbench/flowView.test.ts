import { describe, expect, test } from 'bun:test';
import { flowCopy, fmt, jobLabel, packStateLabel, withInstrument, withSubject } from './flowCopy';
import { flowSamples } from './flowSamples';
import {
  activeOfferCost,
  aiBillingNote,
  chatPriceButtonLabel,
  chosenOffer,
  connectionAction,
  connectPrimaryAction,
  donePrimaryAction,
  formatCapLine,
  formatOfferPrice,
  packPrimaryCta,
  startActionInfo,
  visibleConnections,
  wholeRunProgress,
  workRecoveryAction,
} from './flowView';
import type { Locale } from './ipc';

const locales: Locale[] = ['ko', 'en', 'ja', 'zh-CN'];

describe('flowCopy completeness', () => {
  test('every key has non-empty copy in all four languages and avoids model jargon on main path', () => {
    for (const locale of locales) {
      const t = flowCopy(locale);
      for (const [key, value] of Object.entries(t)) {
        expect(value.trim().length, `${locale}.${key}`).toBeGreaterThan(0);
      }
      if (locale === 'ko') {
        expect(t.connectTitle).not.toContain('모델');
        expect(t.startTitleNoAi).not.toContain('모델');
      }
    }
  });
});

describe('Step 0 connect view logic', () => {
  const ko = flowCopy('ko');

  test('renders Claude Code as one row and shows organization billing clearly', () => {
    const planItems = visibleConnections(flowSamples['0-ready'].connect.found);
    expect(planItems.filter((c) => c.provider === 'claude-code')).toHaveLength(1);
    expect(aiBillingNote(planItems[0]!, ko)).toContain('구독');

    const orgItems = visibleConnections(flowSamples['0-organization'].connect.found);
    expect(orgItems.filter((c) => c.provider === 'claude-code')).toHaveLength(1);
    expect(aiBillingNote(orgItems[0]!, ko)).toContain('Example Studio');
    expect(aiBillingNote(orgItems[0]!, ko)).toContain('과금');
  });

  test('picks the right single primary action per connect state', () => {
    expect(connectPrimaryAction(flowSamples['0-looking'].connect, ko).kind).toBe('looking');
    expect(connectPrimaryAction(flowSamples['0-ready'].connect, ko)).toMatchObject({ kind: 'use', provider: 'claude-code' });
    const orgPrimary = connectPrimaryAction(flowSamples['0-organization'].connect, ko);
    expect(orgPrimary.kind).toBe('use');
    if (orgPrimary.kind === 'use') expect(orgPrimary.label).toContain('Example Studio');
    expect(connectPrimaryAction(flowSamples['0-none'].connect, ko).kind).toBe('signin');
    expect(connectPrimaryAction(flowSamples['0-code'].connect, ko).kind).toBe('code');
    expect(connectPrimaryAction(flowSamples['0-browser'].connect, ko).kind).toBe('waiting');
    expect(connectPrimaryAction(flowSamples['0-failed'].connect, ko)).toMatchObject({ kind: 'signin', provider: 'openai-codex', label: ko.retrySignIn });
  });

  test('a sign-in that was refused keeps nobody from another AI', () => {
    const refused = flowSamples['0-plan-small'].connect;
    // There is nothing to use yet: another account, not the same one again.
    expect(connectPrimaryAction(refused, ko)).toMatchObject({ kind: 'signin', provider: 'openai-codex' });
    // The key form sends the key, whatever happened to a sign-in before.
    for (const id of ['0-plan-small', '0-failed', '0-cancelled'] as const) {
      expect(connectPrimaryAction(flowSamples[id].connect, ko, true).kind).toBe('save-key');
    }
    const local = { ...flowSamples['0-local'].connect, signIn: refused.signIn };
    expect(connectPrimaryAction(local, ko)).toMatchObject({ kind: 'use', provider: 'ollama' });
    // One that only did not work is offered again, unless the person picked something else.
    const failed = { ...local, signIn: flowSamples['0-failed'].connect.signIn };
    expect(connectPrimaryAction(failed, ko)).toMatchObject({ kind: 'signin', provider: 'openai-codex' });
    expect(connectPrimaryAction(failed, ko, false, 'ollama')).toMatchObject({ kind: 'use', provider: 'ollama' });
  });

  test('every AI in the list does something when it is pressed', () => {
    const found = [...flowSamples['0-none'].connect.found!, ...flowSamples['0-ready'].connect.found!];
    expect(found.map(connectionAction)).toEqual(['install', 'signin', 'again', 'use', 'signin', 'use']);
    const claude = flowSamples['0-ready'].connect.found![0]!;
    expect((['too_old', 'signed_out', 'expired', 'failed'] as const).map(state => connectionAction({ ...claude, state })))
      .toEqual(['install', 'signin', 'signin', 'again']);
  });

  test('a key of the person’s own is not an organization’s', () => {
    const own = { ...flowSamples['0-organization'].connect.found![0]!, account: null };
    expect(aiBillingNote(own, ko)).toBe(ko.aiKeyNote);
    expect(connectPrimaryAction({ ...flowSamples['0-organization'].connect, found: [own] }, ko)).toMatchObject({ label: 'Claude Code로 시작' });
  });
});

describe('Step 3 start screen facts, CTA and cap', () => {
  const ko = flowCopy('ko');

  test('uses updated line count on the CTA for updated packs and restores scope when all left out', () => {
    const updated = startActionInfo(flowSamples['3-start-updated'].start!, 'ko', ko);
    expect(updated.ctaLabel).toBe('새 1,840줄 번역');
    expect(updated.headline).toContain('1,840');

    const empty = startActionInfo(flowSamples['3-all-left-out'].start!, 'ko', ko);
    expect(empty.ctaKind).toBe('restore-scope');

    const noAi = startActionInfo(flowSamples['3-no-ai'].start!, 'ko', ko);
    expect(noAi.ctaKind).toBe('connect-ai');

    const mapPicOnly = startActionInfo({ ...flowSamples['3-start-map'].start!, lines: 0, pictures: 4 }, 'ko', ko);
    expect(mapPicOnly.headline).toContain('4');
    expect(mapPicOnly.ctaKind).toBe('begin');

    const packPicOnly = startActionInfo({ ...flowSamples['3-start'].start!, lines: 0, pictures: 312 }, 'ko', ko);
    expect(packPicOnly.headline).toContain('312');
    expect(packPicOnly.ctaKind).toBe('begin');

    const mapPackWay = startActionInfo(flowSamples['3-start-map-all-covered'].start!, 'ko', ko);
    expect(mapPackWay.headline).toContain('871');
    expect(mapPackWay.ctaLabel).toBe(ko.startCtaMapPack);
  });

  test('never invents a price for an unpriced preset and states exact USD cap for priced presets', () => {
    const pricedStart = flowSamples['3-start'].start!;
    const pricedActive = activeOfferCost(chosenOffer(pricedStart), false)!;
    expect(formatOfferPrice(pricedActive.cost, 'ko', ko).primary).toContain('원');
    expect(formatCapLine(pricedActive.cost, ko)).toContain('US$0.31');

    const unpricedStart = flowSamples['3-start-unpriced'].start!;
    const unpricedActive = activeOfferCost(chosenOffer(unpricedStart), false)!;
    expect(formatOfferPrice(unpricedActive.cost, 'ko', ko).primary).toBe(ko.priceUnknown);
    expect(formatCapLine(unpricedActive.cost, ko)).toContain('custom/my-model');
    expect(formatCapLine(unpricedActive.cost, ko)).not.toContain('US$');
  });

  test('a limit that an unknown price cannot keep stops the button and is named under it', () => {
    const start = flowSamples['3-start-over-limit'].start!;
    const stopped = startActionInfo(start, 'ko', ko);
    expect(stopped.disabled).toBe(true);
    expect(stopped.note).toBe('단가 미확인 (custom/my-model) · 상한 US$5.00 적용 불가');
    expect(startActionInfo({ ...start, blocked: null, limitUsd: null }, 'ko', ko)).toMatchObject({ disabled: false, note: ko.capLineUnpriced.replace('{model}', 'custom/my-model') });
  });
});

describe('Step 4 working progress and recovery buttons', () => {
  const ko = flowCopy('ko');

  test('never displays 100% while review or follow-up stages remain unfinished', () => {
    const base = flowSamples['4-working'].work!;
    const reviewing = { ...base, job: { ...base.job, progress: 1 } };
    expect(wholeRunProgress(reviewing)).toBeLessThan(1);
    expect(wholeRunProgress(flowSamples['4-starting'].work!)).toBeNull();
  });

  test('picks left-column recovery button for waiting, needs-you, and paused states', () => {
    expect(workRecoveryAction(flowSamples['4-working'].work!, 'ko', ko).kind).toBe('none');
    expect(workRecoveryAction(flowSamples['4-wait-limit'].work!, 'ko', ko).kind).toBe('resume-other');
    expect(workRecoveryAction(flowSamples['4-wait-network'].work!, 'ko', ko).kind).toBe('check-now');
    expect(workRecoveryAction(flowSamples['4-need-credit'].work!, 'ko', ko)).toMatchObject({ kind: 'fix', label: ko.fix_top_up });
    expect(workRecoveryAction(flowSamples['4-need-map-pack'].work!, 'ko', ko)).toMatchObject({ kind: 'fix', tone: 'danger', label: ko.fix_find_pack });
    expect(workRecoveryAction(flowSamples['4-paused'].work!, 'ko', ko).kind).toBe('resume');
  });
});

describe('Step 5 done CTA variants', () => {
  const ko = flowCopy('ko');

  test('adapts primary CTA to start game, open launcher, or translate another pack', () => {
    const startGame = donePrimaryAction(flowSamples['5-done'].done!, 'ko', ko);
    expect(startGame.kind).toBe('play-game');
    expect(startGame.label).toBe('게임 켜기');
    expect(startGame.secondaryKind).toBe('other-pack');

    const openLauncher = donePrimaryAction({ ...flowSamples['5-done'].done!, play: 'open' }, 'ko', ko);
    expect(openLauncher.kind).toBe('open-launcher');
    expect(openLauncher.label).toBe('CurseForge 열기');
    expect(openLauncher.secondaryKind).toBe('other-pack');

    const otherOnly = donePrimaryAction({ ...flowSamples['5-done'].done!, play: null }, 'ko', ko);
    expect(otherOnly.kind).toBe('other-pack');
    expect(otherOnly.label).toBe('다른 모드팩 번역하기');
    expect(otherOnly.secondaryKind).toBeNull();
  });

  test('handles map, partial, game-running, and 2.0 unreviewed states cleanly', () => {
    expect(donePrimaryAction(flowSamples['5-done-map'].done!, 'ko', ko).kind).toBe('open-map-folder');
    expect(donePrimaryAction(flowSamples['5-done-partial'].done!, 'ko', ko).kind).toBe('retry-left');
    expect(donePrimaryAction(flowSamples['5-done-unsure'].done!, 'ko', ko).kind).toBe('apply-now');
    expect(donePrimaryAction(flowSamples['5-done-2.0'].done!, 'ko', ko)).toMatchObject({ kind: 'review', headline: ko.doneV20Title });
  });

  test('a job of today with lines nobody read is no older job', () => {
    expect(donePrimaryAction(flowSamples['5-done-quick'].done!, 'ko', ko)).toMatchObject({ kind: 'play-game', headline: ko.doneTitle });
  });

  test('lines that were corrected go wherever the translation is used, in one press', () => {
    const corrected = flowSamples['5-done-corrected'].done!;
    expect(donePrimaryAction(corrected, 'ko', ko)).toMatchObject({ kind: 'send-fixes', label: '고친 줄 반영하기', secondaryKind: 'play-game' });
    const map = { ...flowSamples['5-done-map'].done!, behind: { place: true, share: false } };
    expect(donePrimaryAction(map, 'ko', ko)).toMatchObject({ kind: 'send-fixes', secondaryKind: 'open-map-folder' });
    // Taken out of the game, it can still be behind on the site.
    const out = { ...flowSamples['5-done-taken-out'].done!, behind: { place: false, share: true } };
    expect(donePrimaryAction(out, 'ko', ko)).toMatchObject({ kind: 'apply-now', secondaryKind: 'send-fixes' });
  });

  test('recommends resource-pack-only save first when it covers every row of a map', () => {
    const baseMap = flowSamples['5-done-map'].done!;
    expect(donePrimaryAction(baseMap, 'ko', ko).kind).toBe('open-map-folder');
    expect(donePrimaryAction({ ...baseMap, packOnly: { covered: 871, total: 871, full: true } }, 'ko', ko))
      .toMatchObject({ kind: 'save-pack', secondaryKind: 'open-map-folder' });
    expect(donePrimaryAction({ ...baseMap, packOnly: { covered: 620, total: 871, full: false } }, 'ko', ko).kind)
      .toBe('open-map-folder');
  });

  test('shows pack-specific headline and folder CTA for a job that ran as pack-only', () => {
    const packDone = donePrimaryAction(flowSamples['5-done-map-way-pack'].done!, 'ko', ko);
    expect(packDone).toMatchObject({ kind: 'open-map-folder', label: ko.ctaOpenPackFolder, headline: ko.doneMapPackTitle });
  });

  test('says what the last step waits for', () => {
    expect(donePrimaryAction(flowSamples['5-done-folder'].done!, 'ko', ko)).toMatchObject({ kind: 'find-folder', headline: ko.doneFolderTitle });
    const failed = { ...flowSamples['5-done-not-in-game'].done!, job: flowSamples['5-done-map'].done!.job, copy: null };
    expect(donePrimaryAction(failed, 'ko', ko)).toMatchObject({ label: ko.ctaMakeCopy, headline: ko.doneFailedCopyTitle });
  });
});

describe('Chat price confirmation button', () => {
  const ko = flowCopy('ko');

  test('prints local estimate and exact USD cap on the start button, or unknown when unpriced', () => {
    const pricedLabel = chatPriceButtonLabel({
      state: 'price',
      pack: flowSamples['1-home'].packs.packs[0]!,
      lines: 14000,
      preset: 'best',
      minutes: [20, 30],
      cost: { payer: { kind: 'key', provider: 'openrouter', account: null }, usd: [2.8, 3.8], capUsd: 3.8, share: null, unpriced: null },
    }, 'ko', ko);
    expect(pricedLabel).toContain('원');
    expect(pricedLabel).toContain('US$3.80');

    const unpricedLabel = chatPriceButtonLabel({
      state: 'price',
      pack: flowSamples['1-home'].packs.packs[0]!,
      lines: 14000,
      preset: 'balanced',
      minutes: null,
      cost: { payer: { kind: 'key', provider: 'custom', account: null }, usd: null, capUsd: null, share: null, unpriced: 'custom/x' },
    }, 'ko', ko);
    expect(unpricedLabel).toBe(ko.chatStartUnpriced);
  });
});

describe('Words with names and numbers in them', () => {
  const t = Object.fromEntries(locales.map(locale => [locale, flowCopy(locale)])) as Record<Locale, ReturnType<typeof flowCopy>>;

  test('로 or 으로 follows the way a name is read', () => {
    const read = (name: string) => withInstrument(name, 'ko').slice(name.length);
    for (const name of ['ChatGPT', 'ChatGPT (Codex)', 'DeepSeek', 'Mistral', 'Claude Code', 'Ollama', 'OpenAI', 'OpenRouter', 'Groq', 'GPT-5', 'Gemini 3 Flash', 'DeepSeek V3.2',
      'Llama 4 Scout', '서울', '모루']) expect(`${name} ${read(name)}`).toBe(`${name} 로`);
    for (const name of ['Claude Sonnet', 'Qwen', 'Grok', 'GLM', 'Claude Opus 4.6', 'GPT-4.0', '번역팀', '구글 제미나이 팀']) expect(`${name} ${read(name)}`).toBe(`${name} 으로`);
    expect(locales.slice(1).map(locale => withInstrument('ChatGPT', locale))).toEqual(['ChatGPT', 'ChatGPT', 'ChatGPT']);
  });

  test('이 or 가 follows the way a model name is read, including ㄹ endings like Sol', () => {
    const read = (name: string) => withSubject(name, 'ko').slice(name.length);
    for (const name of ['GPT-6 Luna', 'Gemini 2.5 Flash', 'Gemini 2.5 Pro', 'Claude Sonnet 4.5', 'GPT-5.4 Mini', '모루']) {
      expect(`${name} ${read(name)}`).toBe(`${name} 가`);
    }
    for (const name of ['GPT-6 Sol', 'Mistral', 'Claude Sonnet', 'Claude Opus 4.6', 'GPT-5.1', 'Grok', 'Google', '서울']) {
      expect(`${name} ${read(name)}`).toBe(`${name} 이`);
    }
    expect(locales.slice(1).map(locale => withSubject('GPT-6 Sol', locale))).toEqual(['GPT-6 Sol', 'GPT-6 Sol', 'GPT-6 Sol']);
  });

  test('one line is one line', () => {
    const lines = (n: string) => locales.map(locale => fmt(t[locale].startTitleFresh, { lines: n }));
    expect(lines('1')[1]).toBe('Translate 1 line?');
    expect(lines('1,200')[1]).toBe('Translate 1,200 lines?');
    expect(lines('1')[0]).toBe('1줄을 번역할까요?');
    // Nothing with a number in it is left without its other form.
    for (const [key, words] of Object.entries(t.en)) {
      expect(words, key).not.toMatch(/\{\w+\} (?:\w+ )?(?:lines|files|mods|chunks|strings|downloads)\b/);
    }
  });

  test('a job that stands still says what it waits for', () => {
    const card = flowSamples['1-active-job'].past[0]!;
    expect(jobLabel(card, t.ko)).toBe('번역 중');
    expect(jobLabel({ ...card, status: 'needs', need: 'sign_in' }, t.ko)).toBe('로그인 필요');
    expect(jobLabel({ ...card, status: 'waiting', waits: 'limit' }, t.en)).toBe('Waiting for a limit');
    expect(jobLabel({ ...card, status: 'done', hold: 'name' }, t.ko)).toBe('공유 이름 필요');
    expect(jobLabel({ ...card, status: 'done', hold: 'game' }, t.en)).toBe('Waiting for game');
    const [pack] = flowSamples['1-home'].packs.packs.filter(pack => pack.state === 'open');
    expect([packStateLabel(pack!, t.ko), packPrimaryCta(pack!, t.ko)]).toEqual(['로그인 필요', '열기']);
  });
});
