import { describe, expect, test } from 'bun:test';
import type { DesktopClient, MapLook, PlaceLook, ReviewRow } from './ipc';
import {
  groupSceneRowsByLook,
  inspectLookOverflow,
  lookCanvasSize,
  lookDisplaySize,
  lookErrorKind,
  lookErrorText,
  lookKindLabel,
  overflowSummaryFor,
  spanTextFit,
} from './mapLooks';
import { MapLookShelf } from './mapLookShelf.svelte';
import { sampleAllLookKinds, sampleBookOverflowLook, sampleHangingSignLook, sampleOverflowSignLook } from './sampleLooks';

function row(file: string, key: string, translated = '번역'): ReviewRow {
  return {
    id: { file, key, source_digest: `${file}:${key}` },
    source_text: 'Source',
    translated_text: translated,
    status: 'passed',
    errors: [],
    revision: 1,
    reviewed: false,
    changed: false,
  };
}

describe('overflow inspection and field badges', () => {
  test('counts cut lines, lost characters and refusal on an overflowing sign', () => {
    const place = sampleOverflowSignLook().places[0]!;
    const ov = inspectLookOverflow(place, false);
    expect(ov.cutLines.length).toBe(3);
    expect(ov.cutChars).toBe(21);
    expect(ov.refused.length).toBe(1);

    const beforeOv = inspectLookOverflow(place, true);
    expect(beforeOv.cutLines.length).toBe(0);
    expect(beforeOv.refused.length).toBe(0);

    for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
      const badge = overflowSummaryFor(place, locale, 0);
      expect(badge).not.toBeNull();
      expect(badge!.refused).toBe(true);
      expect(badge!.label).toContain('21');
    }
  });

  test('attributes cut overflow strictly to the affected row in a multi-row sign', () => {
    const place = sampleHangingSignLook().places[0]!;
    expect(overflowSummaryFor(place, 'ko', 0)).toBeNull();
    const row1Badge = overflowSummaryFor(place, 'ko', 1);
    expect(row1Badge).not.toBeNull();
    expect(row1Badge!.tone).toBe('danger');
  });

  test('reports overflowing book lines and character count below page 14', () => {
    const place = sampleBookOverflowLook().places[0]!;
    const ov = inspectLookOverflow(place, false);
    expect(ov.overLines).toBeGreaterThan(0);
    expect(ov.overChars).toBeGreaterThan(0);
    const badge = overflowSummaryFor(place, 'ko', 0);
    expect(badge).not.toBeNull();
    expect(badge!.label).toContain(`${ov.overLines}줄`);
    expect(badge!.label).toContain(`${ov.overChars}자 넘침`);
  });

  test('reports cut characters on chat lines and labels map markers distinctly from entities', () => {
    const chatPlace: PlaceLook = {
      rows: [{ file: 'level.dat!/functions/test', key: 'say#1' }],
      before: { kind: 'chat', width: 320, line_height: 9, lines: [{ spans: [{ text: 'Short', color: '#ffffff', x: 0, width: 30, row: 0 }], width: 30 }] },
      after: {
        kind: 'chat', width: 320, line_height: 9,
        lines: [{
          spans: [{ text: 'Long', color: '#ffffff', x: 0, width: 310, row: 0 }],
          width: 310,
          cut: [{ text: '넘친글', color: '#ffffff', x: 310, width: 24, row: 0 }],
        }],
      },
    };
    const badge = overflowSummaryFor(chatPlace, 'ko', 0);
    expect(badge?.label).toBe('3자 넘침');
    expect(lookCanvasSize(chatPlace.after!).width).toBeGreaterThan(lookCanvasSize(chatPlace.before).width);

    const mapMarker = sampleAllLookKinds.find(item => item.id === 'name-map')!.look.places[0]!.after!;
    const entityName = sampleAllLookKinds.find(item => item.id === 'name-entity')!.look.places[0]!.after!;
    expect(lookKindLabel(mapMarker, 'ko')).toBe('지도 표식');
    expect(lookKindLabel(mapMarker, 'en')).toBe('Map marker');
    expect(lookCanvasSize(mapMarker).height).toBeGreaterThan(lookCanvasSize(entityName).height);
  });

  test('uses sidebar.width, advancement.description_width, and tooltip.width when sizing canvases', () => {
    const wideSidebar = lookCanvasSize({
      kind: 'sidebar', width: 140, line_height: 9,
      title: { spans: [{ text: 'Hi', color: '#ffffff', x: 0, width: 12 }], width: 12 },
      entries: [],
    });
    expect(wideSidebar.width).toBeGreaterThanOrEqual(152);

    const wideAdv = lookCanvasSize({
      kind: 'advancement', frame: 'task', icon: null, width: 125, description_width: 190,
      title: [{ spans: [{ text: 'Title', color: '#ffffff', x: 0, width: 30 }], width: 30 }],
      description: [{ spans: [{ text: 'Short', color: '#55ff55', x: 0, width: 30 }], width: 30 }],
    });
    expect(wideAdv.width).toBe(232);
  });

  test('detects runtime values and obfuscated spans', () => {
    const chat = sampleAllLookKinds.find(item => item.id === 'chat-values-obfuscated')!.look.places[0]!;
    const ov = inspectLookOverflow(chat, false);
    expect(ov.hasValues).toBe(true);
    expect(ov.hasObfuscated).toBe(true);
  });
});

describe('span fitting and whole-step scaling across all Look kinds', () => {
  test('trims leading and trailing spaces out of SVG textLength', () => {
    const fit = spanTextFit({ text: 'You have ', color: '#ffffff', x: 0, width: 50 });
    expect(fit.visible).toBe('You have');
    expect(fit.x).toBe(0);
    expect(fit.fitWidth).toBe(46);

    const lead = spanTextFit({ text: ' 45', color: '#ffffff', bold: true, x: 10, width: 20 });
    expect(lead.visible).toBe('45');
    expect(lead.x).toBe(15);
    expect(lead.fitWidth).toBe(15);
  });

  test('computes positive game-pixel dimensions and integer zoom for every Look kind', () => {
    for (const { look } of sampleAllLookKinds) {
      const target = look.places[0]!.after ?? look.places[0]!.before;
      const canvas = lookCanvasSize(target);
      expect(canvas.width).toBeGreaterThan(0);
      expect(canvas.height).toBeGreaterThan(0);
      const display = lookDisplaySize(target, 640, 480);
      expect(display.width).toBeGreaterThan(0);
      expect(display.height).toBeGreaterThan(0);
      if (display.zoom >= 1) expect(Number.isInteger(display.zoom)).toBe(true);
      for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
        expect(lookKindLabel(target, locale).length).toBeGreaterThan(0);
      }
    }
  });
});

describe('multi-row scene grouping', () => {
  test('groups rows sharing one PlaceLook even when only a later row loaded first', () => {
    const r0 = row('level.dat!/signs/overworld', '12_68_-5.front.0', '북쪽 성문');
    const r1 = row('level.dat!/signs/overworld', '12_68_-5.front.1', '출입 금지');
    const r2 = row('level.dat!/signs/overworld', 'other.sign', '다른 표지판');
    const hanging = sampleHangingSignLook();

    const groups = groupSceneRowsByLook([r0, r1, r2], (r) => r.id.key === '12_68_-5.front.1' ? hanging : null);
    expect(groups.length).toBe(2);
    expect(groups[0]!.rows.map(r => r.id.key)).toEqual(['12_68_-5.front.0', '12_68_-5.front.1']);
    expect(groups[1]!.rows.map(r => r.id.key)).toEqual(['other.sign']);
  });
});

describe('MapLookShelf live caching, coalescing and error states', () => {
  test('coalesces rapid keystrokes into one follow-up call and keeps data visible while refreshing', async () => {
    let calls = 0;
    const seenTexts: string[][] = [];
    const resolvers: ((look: MapLook) => void)[] = [];
    const client: DesktopClient = {
      kind: 'offline',
      call(command, args, ..._listener) {
        expect<string>(command).toBe('map_look');
        calls++;
        const { texts } = args as { texts: { text: string }[] };
        seenTexts.push(texts.map(t => t.text));
        return new Promise<MapLook>((resolve) => { resolvers.push(resolve); }) as never;
      },
    };

    const shelf = new MapLookShelf(client, 'job-1');
    const p1 = shelf.ensure('level.dat!/signs/overworld', '-91_42_-37.front', 'rev-1', []);
    expect(shelf.get('level.dat!/signs/overworld', '-91_42_-37.front')?.status).toBe('loading');
    expect(calls).toBe(1);

    // Rapid typing while first call is in flight: intermediate drafts collapse to the latest one.
    void shelf.ensure('level.dat!/signs/overworld', '-91_42_-37.front', 'rev-1', [{ file: 'level.dat!/signs/overworld', key: '-91_42_-37.front', text: '짧' }]);
    void shelf.ensure('level.dat!/signs/overworld', '-91_42_-37.front', 'rev-1', [{ file: 'level.dat!/signs/overworld', key: '-91_42_-37.front', text: '짧은 글' }]);
    expect(calls).toBe(1);

    resolvers.shift()!(sampleOverflowSignLook());
    await Promise.resolve();
    await Promise.resolve();
    expect(calls).toBe(2);
    expect(seenTexts[1]).toEqual(['짧은 글']);

    // While second call is refreshing, previous pixels/data remain visible.
    const mid = shelf.get('level.dat!/signs/overworld', '-91_42_-37.front');
    expect(mid?.status).toBe('ready');
    expect(mid?.refreshing).toBe(true);
    expect(mid?.data).not.toBeNull();

    resolvers.shift()!(sampleOverflowSignLook('짧은 글'));
    await p1;
    const final = shelf.get('level.dat!/signs/overworld', '-91_42_-37.front');
    expect(final?.refreshing).toBe(false);
    expect(final?.data?.places[0]?.refused).toBeUndefined();
  });

  test('retries once on world-changed and classifies look-gone and world-open', async () => {
    let attempts = 0;
    const client: DesktopClient = {
      kind: 'offline',
      async call(_command, args, ..._listener) {
        const { key } = args as { key: string };
        if (key === 'changed') {
          attempts++;
          if (attempts === 1) throw new Error('world-changed: file modified');
          return sampleOverflowSignLook() as never;
        }
        if (key === 'gone') throw new Error('look-gone: missing');
        if (key === 'open') throw new Error('world-open: session.lock');
        throw new Error('boom');
      },
    };
    const shelf = new MapLookShelf(client, 'job-1');
    await shelf.ensure('level.dat!/signs/overworld', 'changed', 'r1');
    expect(attempts).toBe(2);
    expect(shelf.get('level.dat!/signs/overworld', 'changed')?.status).toBe('ready');

    await shelf.ensure('level.dat!/signs/overworld', 'gone', 'r1');
    expect(shelf.get('level.dat!/signs/overworld', 'gone')?.status).toBe('gone');

    await shelf.ensure('level.dat!/signs/overworld', 'open', 'r1');
    expect(shelf.get('level.dat!/signs/overworld', 'open')?.status).toBe('world-open');
    // Calling ensure again with the same signature must not loop-retry an error state.
    let extraCalls = 0;
    const countingShelf = new MapLookShelf({
      kind: 'offline',
      async call() { extraCalls++; throw new Error('world-open: lock'); },
    }, 'job-2');
    await countingShelf.ensure('level.dat!/signs/overworld', 'open', 'r1');
    await countingShelf.ensure('level.dat!/signs/overworld', 'open', 'r1');
    expect(extraCalls).toBe(1);
    await countingShelf.load('level.dat!/signs/overworld', 'open', 'r1');
    expect(extraCalls).toBe(2);
    expect(lookErrorKind('world-open: lock')).toBe('world-open');
    expect(lookErrorText('world-open: lock', 'ko')).toContain('마인크래프트');
  });

  test('handles PlaceLook with zero places as gone', async () => {
    const empty: MapLook = { places: [] as PlaceLook[], count: 0 };
    const client: DesktopClient = {
      kind: 'offline',
      async call() { return empty as never; },
    };
    const shelf = new MapLookShelf(client, 'job-1');
    await shelf.ensure('level.dat!/signs/overworld', 'empty', 'r1');
    expect(shelf.get('level.dat!/signs/overworld', 'empty')?.status).toBe('gone');
  });
});
