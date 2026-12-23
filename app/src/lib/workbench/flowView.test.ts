import { describe, expect, test } from 'bun:test';
import { flowCopy } from './flowCopy';
import { flowSamples } from './flowSamples';
import {
  activeOfferCost,
  aiBillingNote,
  chatPriceButtonLabel,
  chosenOffer,
  connectPrimaryAction,
  donePrimaryAction,
  formatCapLine,
  formatOfferPrice,
  pickResultSamples,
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
    expect(connectPrimaryAction(flowSamples['0-code'].connect, ko).kind).toBe('open-code');
    expect(connectPrimaryAction(flowSamples['0-plan-small'].connect, ko).kind).toBe('api-key');
    expect(connectPrimaryAction(flowSamples['0-failed'].connect, ko).kind).toBe('retry-signin');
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
    expect(donePrimaryAction(flowSamples['5-done-2.0'].done!, 'ko', ko).kind).toBe('review-all');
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

describe('Done result sample selection', () => {
  test('picks varied real translated lines and skips failed or unchanged entries', () => {
    const picked = pickResultSamples([
      { id: { file: 'config/ftbquests/quests/chapters/harbor.snbt', key: 'quests[0].subtitle', source_digest: '1' }, source_text: 'Mira waits under the broken crane before the tide comes in.', translated_text: '미라는 밀물이 들기 전 부서진 기중기 아래에서 기다려요.', status: 'passed', errors: [], revision: 1, reviewed: false, changed: false },
      { id: { file: 'assets/mod/lang/en_us.json', key: 'item.mod.pale_ink', source_digest: '2' }, source_text: 'Pale Ink', translated_text: '창백한 잉크', status: 'passed', errors: [], revision: 1, reviewed: false, changed: false },
      { id: { file: 'assets/mod/lang/en_us.json', key: 'item.mod.broken', source_digest: '3' }, source_text: 'Broken %s', translated_text: '부서진', status: 'failed', errors: ['dropped'], revision: 1, reviewed: false, changed: false },
      { id: { file: 'assets/mod/lang/en_us.json', key: 'item.mod.same', source_digest: '4' }, source_text: 'Stone', translated_text: 'Stone', status: 'warning', errors: [], revision: 1, reviewed: false, changed: false },
      { id: { file: 'data/guide/patchouli_books/guide/en_us/entries/intro.json', key: 'pages.0.text', source_digest: '5' }, source_text: 'Combine two runes at the forge.', translated_text: '대장간에서 룬 두 개를 조합하세요.', status: 'passed', errors: [], revision: 1, reviewed: false, changed: true, corrected: { before: '조합해라', category: 'style', reason: '말투', model: 'm' } },
    ], 3);
    expect(picked).toHaveLength(3);
    expect(picked.map((p) => p.kind)).toContain('quests');
    expect(picked.map((p) => p.kind)).toContain('language');
    expect(picked.map((p) => p.kind)).toContain('books');
    expect(picked.every((p) => p.text !== p.source && p.key !== 'item.mod.broken')).toBe(true);
  });
});
