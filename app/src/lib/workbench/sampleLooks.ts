import type { Look, LookDraft, LookLine, LookSpan, MapLook, MapScene, PlaceLook, ReviewRow } from './ipc';

/** Approximate game-pixel width for dev gallery live-typing recomputation. */
function approxWidth(text: string, bold = false): number {
  let w = 0;
  for (const ch of text) {
    if (ch === ' ') w += bold ? 5 : 4;
    else if (/[il.,:;!|'`]/.test(ch)) w += bold ? 3 : 2;
    else if (ch.charCodeAt(0) > 0x7f) w += bold ? 9 : 8;
    else w += bold ? 7 : 6;
  }
  return w;
}

function makeSignLine(text: string, room: number, color: string, row: number): LookLine {
  const chars = [...text];
  let shown = '';
  let cutText = '';
  let width = 0;
  for (let i = 0; i < chars.length; i++) {
    const ch = chars[i]!;
    const cw = approxWidth(ch);
    if (!cutText && width + cw <= room) {
      shown += ch;
      width += cw;
    } else {
      cutText += ch;
    }
  }
  const x = Math.max(0, Math.floor((room - width) / 2));
  const spans: LookSpan[] = shown ? [{ text: shown, color, x, width, row }] : [];
  const cut: LookSpan[] | undefined = cutText
    ? [{ text: cutText, color, x: x + width, width: approxWidth(cutText), row }]
    : undefined;
  return { spans, width, ...(cut ? { cut } : {}) };
}

function wrapBookLines(text: string, room: number, row: number): { lines: LookLine[]; over?: LookLine[] } {
  const rawParagraphs = text.split('\n');
  const all: LookLine[] = [];
  for (const para of rawParagraphs) {
    if (!para) {
      all.push({ spans: [], width: 0 });
      continue;
    }
    let current = '';
    let width = 0;
    for (const ch of para) {
      const cw = approxWidth(ch);
      if (current && width + cw > room) {
        all.push({ spans: [{ text: current, color: '#000000', x: 0, width, row }], width });
        current = ch;
        width = cw;
      } else {
        current += ch;
        width += cw;
      }
    }
    if (current) all.push({ spans: [{ text: current, color: '#000000', x: 0, width, row }], width });
  }
  const lines = all.slice(0, 14);
  const over = all.slice(14);
  return over.length ? { lines, over } : { lines };
}

/** Real Parkour Alpine sign from LOOKS.md, dynamically updating `cut` and `refused` when edited. */
export function sampleOverflowSignLook(draftText?: string): MapLook {
  const before: Look = {
    kind: 'sign',
    wood: 'oak',
    hanging: false,
    wall: true,
    back: false,
    dye: 'black',
    glowing: true,
    outline: '#f0ebcc',
    width: 90,
    line_height: 10,
    lines: [
      { spans: [{ text: 'powered', color: '#000000', x: 24, width: 42, row: 0 }], width: 42 },
      { spans: [{ text: 'by', color: '#000000', x: 39, width: 12, row: 0 }], width: 12 },
      { spans: [{ text: 'Faxi, the greatest', color: '#000000', x: 0, width: 90, row: 0 }], width: 90 },
      { spans: [{ text: 'Dog of Medehop', color: '#000000', x: 6, width: 79, row: 0 }], width: 79 },
    ],
  };

  let after: Look;
  let refused: PlaceLook['refused'];

  if (draftText === undefined) {
    after = {
      kind: 'sign',
      wood: 'oak',
      hanging: false,
      wall: true,
      back: false,
      dye: 'black',
      glowing: true,
      outline: '#f0ebcc',
      width: 90,
      line_height: 10,
      lines: [
        { spans: [{ text: '여기 전기는', color: '#000000', x: 23, width: 44, row: 0 }], width: 44 },
        {
          spans: [{ text: '메데호프에서 가장', color: '#000000', x: 11, width: 68, row: 0 }],
          width: 68,
          cut: [{ text: ' 위대하고 가장 용감한 개', color: '#000000', x: 79, width: 96, row: 0 }],
        },
        {
          spans: [{ text: '팍시가 하루도 쉬지', color: '#000000', x: 9, width: 72, row: 0 }],
          width: 72,
          cut: [{ text: ' 않고', color: '#000000', x: 81, width: 20, row: 0 }],
        },
        {
          spans: [{ text: '직접 발전기를 돌려서', color: '#000000', x: 5, width: 80, row: 0 }],
          width: 80,
          cut: [{ text: ' 보내 드려요', color: '#000000', x: 85, width: 48, row: 0 }],
        },
      ],
    };
    refused = [{ row: 0, why: 'text is too long for a sign (4 line(s) of about 15 Latin, 11 Korean or 10 full-width characters); shorten it' }];
  } else {
    const raw = draftText.split('\n');
    const lines = Array.from({ length: 4 }, (_, i) => makeSignLine(raw[i] ?? '', 90, '#000000', 0));
    const hasCut = lines.some(l => Boolean(l.cut?.length)) || raw.length > 4;
    after = { ...before, lines };
    if (hasCut) {
      refused = [{ row: 0, why: 'text is too long for a sign (4 line(s) of about 15 Latin, 11 Korean or 10 full-width characters); shorten it' }];
    }
  }

  return {
    places: [{
      dimension: 'overworld',
      at: [-91, 42, -37],
      rows: [{ file: 'level.dat!/signs/overworld', key: '-91_42_-37.front' }],
      before,
      after,
      ...(refused ? { refused } : {}),
    }],
    count: 1,
  };
}

/** Multi-row hanging birch sign where 2 separate rows share one sign preview. */
export function sampleHangingSignLook(texts: readonly LookDraft[] = []): MapLook {
  const row0 = texts.find(t => t.key === '12_68_-5.front.0')?.text ?? '북쪽 성문';
  const row1 = texts.find(t => t.key === '12_68_-5.front.1')?.text ?? '출입 금지 구역입니다';
  const before: Look = {
    kind: 'sign',
    wood: 'birch',
    hanging: true,
    wall: true,
    back: false,
    dye: 'dark_oak',
    glowing: false,
    width: 60,
    line_height: 9,
    lines: [
      makeSignLine('North Gate', 60, '#222222', 0),
      { spans: [], width: 0 },
      makeSignLine('Keep Out', 60, '#5a1e16', 1),
      { spans: [], width: 0 },
    ],
  };
  const l0 = makeSignLine(row0, 60, '#222222', 0);
  const l2 = makeSignLine(row1, 60, '#5a1e16', 1);
  const after: Look = {
    ...before,
    lines: [l0, { spans: [], width: 0 }, l2, { spans: [], width: 0 }],
  };
  const refused: { row: number; why: string }[] = [];
  if (l0.cut?.length) refused.push({ row: 0, why: 'text is too long for a hanging sign (4 lines of about 10 Latin or 7 Korean characters); shorten it' });
  if (l2.cut?.length) refused.push({ row: 1, why: 'text is too long for a hanging sign (4 lines of about 10 Latin or 7 Korean characters); shorten it' });
  return {
    places: [{
      dimension: 'overworld',
      at: [12, 68, -5],
      rows: [
        { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.0' },
        { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.1' },
      ],
      before,
      after,
      ...(refused.length ? { refused } : {}),
    }],
    count: 1,
  };
}

/** Standing spruce sign appearing in 7 places (first 4 shown to page through). */
export function sampleMultiPlaceSignLook(draftText?: string): MapLook {
  const text = draftText ?? '체크포인트 1\n진행 저장됨';
  const lines = text.split('\n');
  const build = (wood: string, back: boolean, at: [number, number, number], dimension: string): PlaceLook => ({
    dimension,
    at,
    rows: [{ file: 'level.dat!/signs/overworld', key: 'checkpoint.sign' }],
    before: {
      kind: 'sign', wood, hanging: false, wall: false, back, dye: 'white', glowing: true, outline: '#666666',
      width: 90, line_height: 10,
      lines: [
        makeSignLine('CHECKPOINT 1', 90, '#ffffff', 0),
        makeSignLine('Progress saved', 90, '#ffffff', 0),
        { spans: [], width: 0 },
        { spans: [], width: 0 },
      ],
    },
    after: {
      kind: 'sign', wood, hanging: false, wall: false, back, dye: 'white', glowing: true, outline: '#666666',
      width: 90, line_height: 10,
      lines: [
        makeSignLine(lines[0] ?? '', 90, '#ffffff', 0),
        makeSignLine(lines[1] ?? '', 90, '#ffffff', 0),
        makeSignLine(lines[2] ?? '', 90, '#ffffff', 0),
        makeSignLine(lines[3] ?? '', 90, '#ffffff', 0),
      ],
    },
  });
  return {
    places: [
      build('spruce', false, [40, 64, 12], 'overworld'),
      build('spruce', true, [40, 64, 12], 'overworld'),
      build('crimson', false, [-18, 72, 95], 'the_nether'),
      build('warped', false, [5, 58, -110], 'the_end'),
    ],
    count: 7,
  };
}

/** Book page from LOOKS.md (fits cleanly) and an overflowing book page with `over` lines. */
export function sampleBookOverflowLook(draftText?: string): MapLook {
  const beforeText = "Fabex' Thoughts:\n\n1. Don't take it too seriously!\n\n2. Every jump has a rhythm once you find the ice edge.";
  const afterText = draftText ?? (
    '파벡스의 생각과 회고록:\n\n'
    + '1. 으으, 너무 딱딱하게 굴지 마세요! 알파인 정상까지 오르는 길은 생각보다 길지만 차근차근 뛰다 보면 금방 익숙해져요.\n\n'
    + '2. 얼음 모서리에서 점프할 때는 한 박자 늦게 뛰어야 미끄러지지 않고 다음 발판 끝에 정확히 닿아요.\n\n'
    + '3. 마지막 구간에서는 바람 소리를 들으며 타이밍을 맞추고, 절대 뒤돌아보지 말고 곧장 결승선까지 달려가세요!'
  );
  const beforeWrapped = wrapBookLines(beforeText, 114, 0);
  const afterWrapped = wrapBookLines(afterText, 114, 0);
  const title: LookLine = { spans: [{ text: "Fabex' Thoughts", color: '#ffffff', x: 0, width: 82 }], width: 82 };
  const refused = afterWrapped.over?.length
    ? [{ row: 0, why: 'text is too long for a book page (14 lines of about 19 Latin or 14 Korean characters); shorten it' }]
    : undefined;
  return {
    places: [{
      dimension: 'overworld',
      at: [-88, 43, -34],
      rows: [{ file: 'level.dat!/books', key: 'fabex_thoughts.page.1' }],
      before: {
        kind: 'book', signed: true, title, generation: 0, page: 1, pages: 5,
        width: 114, line_height: 9, ...beforeWrapped,
      },
      after: {
        kind: 'book', signed: true, title, generation: 0, page: 1, pages: 5,
        width: 114, line_height: 9, ...afterWrapped,
      },
      ...(refused ? { refused } : {}),
    }],
    count: 1,
  };
}

/** Book cover (`page: null`, title + author). */
export function sampleBookCoverLook(texts: readonly LookDraft[] = []): MapLook {
  const titleText = texts.find(t => t.key === 'fabex_thoughts.title')?.text ?? '파벡스의 회고록';
  const authorText = texts.find(t => t.key === 'fabex_thoughts.author')?.text ?? '파벡스';
  return {
    places: [{
      rows: [
        { file: 'level.dat!/books', key: 'fabex_thoughts.title' },
        { file: 'level.dat!/books', key: 'fabex_thoughts.author' },
      ],
      before: {
        kind: 'book', signed: true, generation: 1, page: null, pages: 5, width: 114, line_height: 9, lines: [],
        title: { spans: [{ text: "Fabex' Thoughts", color: '#ffffff', x: 0, width: approxWidth("Fabex' Thoughts"), row: 0 }], width: approxWidth("Fabex' Thoughts") },
        author: { spans: [{ text: 'Fabex', color: '#aaaaaa', x: 0, width: approxWidth('Fabex'), row: 1 }], width: approxWidth('Fabex') },
      },
      after: {
        kind: 'book', signed: true, generation: 1, page: null, pages: 5, width: 114, line_height: 9, lines: [],
        title: { spans: [{ text: titleText, color: '#ffffff', x: 0, width: approxWidth(titleText), row: 0 }], width: approxWidth(titleText) },
        author: { spans: [{ text: authorText, color: '#aaaaaa', x: 0, width: approxWidth(authorText), row: 1 }], width: approxWidth(authorText) },
      },
    }],
    count: 1,
  };
}

/** Showcase of every remaining Look kind from LOOKS.md for DevGallery inspection. */
export const sampleAllLookKinds: { id: string; look: MapLook }[] = [
  { id: 'sign-overflow', look: sampleOverflowSignLook() },
  { id: 'sign-hanging', look: sampleHangingSignLook() },
  { id: 'sign-multi-place', look: sampleMultiPlaceSignLook() },
  { id: 'book-overflow', look: sampleBookOverflowLook() },
  { id: 'book-cover', look: sampleBookCoverLook() },
  {
    id: 'item-tooltip',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/items', key: 'ice_pick.name' }],
        before: {
          kind: 'item', id: 'diamond_pickaxe', line_height: 10,
          name: { spans: [{ text: 'Alpine Ice Pick', color: '#55ffff', italic: true, x: 0, width: 82, row: 0 }], width: 82 },
          lore: [
            { spans: [{ text: 'Holds firm on packed ice.', color: '#aa00aa', italic: true, x: 0, width: 132 }], width: 132 },
            { spans: [{ text: 'Summit Gear · Tier II', color: '#aaaaaa', x: 0, width: 110 }], width: 110 },
          ],
        },
        after: {
          kind: 'item', id: 'diamond_pickaxe', line_height: 10,
          name: { spans: [{ text: '알파인 얼음 곡괭이', color: '#55ffff', italic: true, x: 0, width: 76, row: 0 }], width: 76 },
          lore: [
            { spans: [{ text: '단단한 얼음 위에서 미끄러지지 않아요.', color: '#aa00aa', italic: true, x: 0, width: 152 }], width: 152 },
            { spans: [{ text: '정상 장비 · 2단계', color: '#aaaaaa', x: 0, width: 78 }], width: 78 },
          ],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'text-display',
    look: {
      places: [{
        dimension: 'overworld',
        at: [-69, 39, -61],
        rows: [{ file: 'level.dat!/displays/overworld', key: '-69_39_-61.text' }],
        before: {
          kind: 'display', width: 100, line_height: 10, align: 'center', background: '#00000040', opacity: 255, shadow: false, see_through: false,
          lines: [
            { spans: [{ text: 'Are you playing on', color: '#ffff55', x: 1.5, width: 95, row: 0 }], width: 95 },
            { spans: [{ text: '26.3? Otherwise the', color: '#ffff55', x: 0, width: 98, row: 0 }], width: 98 },
            { spans: [{ text: 'map will not work!', color: '#ffff55', x: 6.5, width: 85, row: 0 }], width: 85 },
          ],
        },
        after: {
          kind: 'display', width: 100, line_height: 10, align: 'center', background: '#00000040', opacity: 255, shadow: false, see_through: false,
          lines: [
            { spans: [{ text: '26.3 버전으로 플레이 중인가요?', color: '#ffff55', x: 0, width: 118, row: 0 }], width: 118 },
            { spans: [{ text: '아니면 맵이 작동하지 않아요!', color: '#ffff55', x: 5, width: 108, row: 0 }], width: 108 },
          ],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'name-entity',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/names', key: 'entity.larry' }],
        before: { kind: 'name', of: 'entity', id: 'villager', line: { spans: [{ text: 'Larry', color: '#ffffff', x: 0, width: 30, row: 0 }], width: 30 } },
        after: { kind: 'name', of: 'entity', id: 'villager', line: { spans: [{ text: '래리', color: '#ffffff', x: 0, width: 18, row: 0 }], width: 18 } },
      }],
      count: 1,
    },
  },
  {
    id: 'name-container',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/names', key: 'container.supply' }],
        before: { kind: 'name', of: 'container', id: 'chest', line: { spans: [{ text: 'Summit Supply Chest', color: '#404040', x: 0, width: 110, row: 0 }], width: 110 } },
        after: { kind: 'name', of: 'container', id: 'chest', line: { spans: [{ text: '정상 보급 상자', color: '#404040', x: 0, width: 64, row: 0 }], width: 64 } },
      }],
      count: 1,
    },
  },
  {
    id: 'name-map',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/names', key: 'map.north_harbor' }],
        before: { kind: 'name', of: 'map', id: 'banner', line: { spans: [{ text: 'North Harbor', color: '#ffffff', x: 0, width: 66, row: 0 }], width: 66 } },
        after: { kind: 'name', of: 'map', id: 'banner', line: { spans: [{ text: '북쪽 항구', color: '#ffffff', x: 0, width: 42, row: 0 }], width: 42 } },
      }],
      count: 1,
    },
  },
  {
    id: 'chat-values-obfuscated',
    look: {
      places: [{
        file: 'datapacks/alpine/function/level1.mcfunction',
        line: 24,
        rows: [{ file: 'level.dat!/functions/alpine', key: 'level1#24' }],
        before: {
          kind: 'chat', width: 320, line_height: 9,
          lines: [
            {
              spans: [
                { text: '[', color: '#ffffff', x: 0, width: 5 },
                { text: 'Server', color: '#55ff55', x: 5, width: 34, value: { kind: 'selector', name: '@s' } },
                { text: '] Best time: ', color: '#ffffff', x: 39, width: 63, row: 0 },
                { text: '0', color: '#ffff55', bold: true, x: 102, width: 7, value: { kind: 'score', name: 'level1_stunden' } },
                { text: 'h · Secret ', color: '#ffffff', x: 109, width: 54, row: 0 },
                { text: 'XYZ', color: '#ff55ff', obfuscated: true, x: 163, width: 18, row: 0 },
              ],
              width: 181,
            },
            {
              spans: [{ text: 'Reach the summit before dusk.', color: '#aaaaaa', x: 4, width: 158, row: 0 }],
              width: 162,
            },
          ],
        },
        after: {
          kind: 'chat', width: 320, line_height: 9,
          lines: [
            {
              spans: [
                { text: '[', color: '#ffffff', x: 0, width: 5 },
                { text: 'Server', color: '#55ff55', x: 5, width: 34, value: { kind: 'selector', name: '@s' } },
                { text: '] 최고 기록: ', color: '#ffffff', x: 39, width: 54, row: 0 },
                { text: '0', color: '#ffff55', bold: true, x: 93, width: 7, value: { kind: 'score', name: 'level1_stunden' } },
                { text: '시간 · 비밀 ', color: '#ffffff', x: 100, width: 50, row: 0 },
                { text: 'XYZ', color: '#ff55ff', obfuscated: true, x: 150, width: 18, row: 0 },
              ],
              width: 168,
            },
            {
              spans: [{ text: '해가 지기 전에 정상에 올라가세요.', color: '#aaaaaa', x: 4, width: 136, row: 0 }],
              width: 140,
            },
          ],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'title-subtitle',
    look: {
      places: [{
        file: 'datapacks/level3/function/eisbahn_cutscene.mcfunction',
        line: 50,
        rows: [{ file: 'level.dat!/functions/level3', key: 'eisbahn_cutscene#50.subtitle.styled' }],
        before: {
          kind: 'title',
          title: { spans: [{ text: 'ICE TRACK', color: '#55ffff', bold: true, x: 0, width: 56 }], width: 56 },
          subtitle: {
            spans: [
              { text: 'You have ', color: '#ffffff', x: 0, width: 50, row: 0 },
              { text: '45 SECONDS', color: '#aa0000', bold: true, underlined: true, x: 50, width: 68, row: 0 },
              { text: ' to reach the finish line.', color: '#ffffff', x: 118, width: 122, row: 0 },
            ],
            width: 240,
          },
        },
        after: {
          kind: 'title',
          title: { spans: [{ text: '얼음 트랙', color: '#55ffff', bold: true, x: 0, width: 42 }], width: 42 },
          subtitle: {
            spans: [
              { text: '결승선까지 ', color: '#ffffff', x: 0, width: 44, row: 0 },
              { text: '45초', color: '#aa0000', bold: true, underlined: true, x: 44, width: 24, row: 0 },
              { text: ' 남았습니다.', color: '#ffffff', x: 68, width: 48, row: 0 },
            ],
            width: 116,
          },
        },
      }],
      count: 1,
    },
  },
  {
    id: 'action-bar',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/functions/alpine', key: 'checkpoint.actionbar' }],
        before: { kind: 'action_bar', line: { spans: [{ text: 'Checkpoint saved!', color: '#55ff55', x: 0, width: 92, row: 0 }], width: 92 } },
        after: { kind: 'action_bar', line: { spans: [{ text: '체크포인트가 저장되었어요!', color: '#55ff55', x: 0, width: 108, row: 0 }], width: 108 } },
      }],
      count: 1,
    },
  },
  {
    id: 'boss-bar',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/level', key: 'bossbar.frost_king' }],
        before: { kind: 'boss_bar', color: 'purple', overlay: 'notched_10', line: { spans: [{ text: 'Frost King — Phase II', color: '#ffffff', x: 0, width: 116, row: 0 }], width: 116 } },
        after: { kind: 'boss_bar', color: 'purple', overlay: 'notched_10', line: { spans: [{ text: '서리 왕 — 2단계', color: '#ffffff', x: 0, width: 72, row: 0 }], width: 72 } },
      }],
      count: 1,
    },
  },
  {
    id: 'sidebar',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/level', key: 'sidebar.alpine' }],
        before: {
          kind: 'sidebar', width: 78, line_height: 9,
          title: { spans: [{ text: 'Parkour Alpine', color: '#ffff55', bold: true, x: 0, width: 78, row: 0 }], width: 78 },
          entries: [
            { name: { spans: [{ text: 'Level', color: '#ffffff', x: 0, width: 28 }], width: 28 }, score: { spans: [{ text: '3', color: '#ff5555', x: 74, width: 6 }], width: 6 } },
            { name: { spans: [{ text: 'Falls', color: '#aaaaaa', x: 0, width: 24 }], width: 24 }, score: { spans: [{ text: '12', color: '#ff5555', x: 68, width: 12 }], width: 12 } },
          ],
        },
        after: {
          kind: 'sidebar', width: 66, line_height: 9,
          title: { spans: [{ text: '파쿠르 알파인', color: '#ffff55', bold: true, x: 4, width: 58, row: 0 }], width: 58 },
          entries: [
            { name: { spans: [{ text: '단계', color: '#ffffff', x: 0, width: 18 }], width: 18 }, score: { spans: [{ text: '3', color: '#ff5555', x: 62, width: 6 }], width: 6 } },
            { name: { spans: [{ text: '낙하', color: '#aaaaaa', x: 0, width: 18 }], width: 18 }, score: { spans: [{ text: '12', color: '#ff5555', x: 56, width: 12 }], width: 12 } },
          ],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'dialog',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/dialogs/harbour/harbour', key: 'rules.title' }],
        before: {
          kind: 'dialog', columns: 2,
          title: { spans: [{ text: 'Harbour rules', color: '#ffffff', x: 0, width: 68, row: 0 }], width: 68 },
          body: [
            {
              width: 192,
              lines: [
                { spans: [{ text: 'Nobody leaves the harbour at night.', color: '#ffffff', x: 10, width: 172 }], width: 172 },
                { spans: [{ text: 'The lamps go out at ten.', color: '#ffffff', x: 35, width: 122 }], width: 122 },
              ],
            },
            {
              item: 'bell',
              width: 192,
              lines: [{ spans: [{ text: 'Do not ring it', color: '#ffffff', x: 0, width: 66 }], width: 66 }],
            },
          ],
          inputs: [
            { of: 'text', width: 200, label: { spans: [{ text: 'Your name', color: '#ffffff', x: 0, width: 52 }], width: 52 } },
            { of: 'number_range', width: 200, label: { spans: [{ text: 'Fare: 3', color: '#ffffff', x: 0, width: 34 }], width: 34 } },
            { of: 'single_option', width: 200, label: { spans: [{ text: 'Boat', color: '#ffffff', x: 0, width: 24 }], width: 24 }, options: [{ spans: [{ text: 'With a sail', color: '#ffffff', x: 0, width: 52 }], width: 52 }] },
            { of: 'boolean', width: 200, label: { spans: [{ text: 'Show timer', color: '#ffffff', x: 0, width: 58 }], width: 58 } },
          ],
          buttons: [
            { width: 150, label: { spans: [{ text: 'I promise', color: '#ffffff', x: 0, width: 46 }], width: 46 } },
            { width: 150, label: { spans: [{ text: 'Never', color: '#ffffff', x: 0, width: 28 }], width: 28 } },
          ],
          exit: { width: 150, label: { spans: [{ text: 'Leave', color: '#ffffff', x: 0, width: 28 }], width: 28 } },
        },
        after: {
          kind: 'dialog', columns: 2,
          title: { spans: [{ text: '항구 규칙', color: '#ffffff', x: 0, width: 40, row: 0 }], width: 40 },
          body: [
            {
              width: 192,
              lines: [
                { spans: [{ text: '밤에는 아무도 항구를 떠날 수 없어요. 등불은 열', color: '#ffffff', x: 4, width: 184 }], width: 184 },
                { spans: [{ text: '시에 꺼져요.', color: '#ffffff', x: 70, width: 52 }], width: 52 },
              ],
            },
            {
              item: 'bell',
              width: 192,
              lines: [{ spans: [{ text: '울리지 마세요', color: '#ffffff', x: 0, width: 56 }], width: 56 }],
            },
          ],
          inputs: [
            { of: 'text', width: 200, label: { spans: [{ text: '이름', color: '#ffffff', x: 0, width: 18 }], width: 18 } },
            { of: 'number_range', width: 200, label: { spans: [{ text: '뱃삯: 3', color: '#ffffff', x: 0, width: 32 }], width: 32 } },
            { of: 'single_option', width: 200, label: { spans: [{ text: '배', color: '#ffffff', x: 0, width: 10 }], width: 10 }, options: [{ spans: [{ text: '돛단배', color: '#ffffff', x: 0, width: 26 }], width: 26 }] },
            { of: 'boolean', width: 200, label: { spans: [{ text: '타이머 표시', color: '#ffffff', x: 0, width: 48 }], width: 48 } },
          ],
          buttons: [
            { width: 150, label: { spans: [{ text: '약속할게요', color: '#ffffff', x: 0, width: 44 }], width: 44 } },
            { width: 150, label: { spans: [{ text: '싫어요', color: '#ffffff', x: 0, width: 26 }], width: 26 } },
          ],
          exit: { width: 150, label: { spans: [{ text: '나가기', color: '#ffffff', x: 0, width: 26 }], width: 26 } },
        },
      }],
      count: 1,
    },
  },
  {
    id: 'advancement',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/advancements', key: 'summit.title' }],
        before: {
          kind: 'advancement', frame: 'challenge', icon: 'nether_star', width: 125, description_width: 178,
          title: [{ spans: [{ text: 'Alpine Conqueror', color: '#ff55ff', x: 0, width: 92, row: 0 }], width: 92 }],
          description: [{ spans: [{ text: 'Finish all 10 courses without falling.', color: '#aaaaaa', x: 0, width: 178 }], width: 178 }],
        },
        after: {
          kind: 'advancement', frame: 'challenge', icon: 'nether_star', width: 125, description_width: 184,
          title: [{ spans: [{ text: '알파인 정복자', color: '#ff55ff', x: 0, width: 58, row: 0 }], width: 58 }],
          description: [{ spans: [{ text: '한 번도 떨어지지 않고 10개 코스를 완주하세요.', color: '#aaaaaa', x: 0, width: 184 }], width: 184 }],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'tooltip-hover',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/functions/alpine', key: 'hover.hint' }],
        before: {
          kind: 'tooltip', width: 240, line_height: 10,
          lines: [{ spans: [{ text: 'Click to teleport to Level 1', color: '#ffff55', x: 0, width: 146, row: 0 }], width: 146 }],
        },
        after: {
          kind: 'tooltip', width: 240, line_height: 10,
          lines: [{ spans: [{ text: '클릭해 레벨 1로 이동하기', color: '#ffff55', x: 0, width: 104, row: 0 }], width: 104 }],
        },
      }],
      count: 1,
    },
  },
  {
    id: 'plain-text',
    look: {
      places: [{
        rows: [{ file: 'level.dat!/level', key: 'level_name' }],
        before: { kind: 'text', lines: [{ spans: [{ text: 'Parkour Alpine v1.7', color: '#ffffff', x: 0, width: 102, row: 0 }], width: 102 }] },
        after: { kind: 'text', lines: [{ spans: [{ text: '파쿠르 알파인 v1.7', color: '#ffffff', x: 0, width: 82, row: 0 }], width: 82 }] },
      }],
      count: 1,
    },
  },
];

/** Rows & scenes for the `view-review-map` (맵 장면) gallery view showing shared multi-row signs, books, and all look states. */
export const sampleMapSceneRows: ReviewRow[] = [
  {
    id: { file: 'level.dat!/signs/overworld', key: '-91_42_-37.front', source_digest: 'ms0' },
    source_text: 'powered\nby\nFaxi, the greatest\nDog of Medehop',
    translated_text: '여기 전기는\n메데호프에서 가장 위대하고 가장 용감한 개\n팍시가 하루도 쉬지 않고\n직접 발전기를 돌려서 보내 드려요',
    status: 'failed',
    errors: ['text is too long for a sign (4 line(s) of about 15 Latin, 11 Korean or 10 full-width characters); shorten it'],
    revision: 1, reviewed: false, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.0', source_digest: 'ms1' },
    source_text: 'North Gate',
    translated_text: '북쪽 성문',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.1', source_digest: 'ms2' },
    source_text: 'Keep Out',
    translated_text: '출입 금지 구역입니다',
    status: 'warning', errors: ['text is too long for a hanging sign (4 lines of about 10 Latin or 7 Korean characters); shorten it'], revision: 1, reviewed: false, changed: false,
  },
  {
    id: { file: 'level.dat!/books', key: 'fabex_thoughts.page.1', source_digest: 'ms3' },
    source_text: "Fabex' Thoughts:\n\n1. Don't take it too seriously!\n\n2. Every jump has a rhythm once you find the ice edge.",
    translated_text: '파벡스의 생각과 회고록:\n\n1. 으으, 너무 딱딱하게 굴지 마세요! 알파인 정상까지 오르는 길은 생각보다 길지만 차근차근 뛰다 보면 금방 익숙해져요.\n\n2. 얼음 모서리에서 점프할 때는 한 박자 늦게 뛰어야 미끄러지지 않고 다음 발판 끝에 정확히 닿아요.\n\n3. 마지막 구간에서는 바람 소리를 들으며 타이밍을 맞추고, 절대 뒤돌아보지 말고 곧장 결승선까지 달려가세요!',
    status: 'warning', errors: ['text is too long for a book page (14 lines of about 19 Latin or 14 Korean characters); shorten it'], revision: 1, reviewed: false, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: 'checkpoint.sign', source_digest: 'ms4' },
    source_text: 'CHECKPOINT 1\nProgress saved',
    translated_text: '체크포인트 1\n진행 저장됨',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
  {
    id: { file: 'level.dat!/functions/alpine', key: 'level1#24', source_digest: 'ms5' },
    source_text: 'Best time: %1$s h · Secret XYZ',
    translated_text: '최고 기록: %1$s시간 · 비밀 XYZ',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: 'state.loading', source_digest: 'ms6' },
    source_text: 'Ice Cavern',
    translated_text: '얼음 동굴',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: 'state.world-open', source_digest: 'ms7' },
    source_text: 'East Bridge',
    translated_text: '동쪽 다리',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
  {
    id: { file: 'level.dat!/signs/overworld', key: 'state.gone', source_digest: 'ms8' },
    source_text: 'Removed Marker',
    translated_text: '지워진 표식',
    status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  },
];

export const sampleMapScenes: MapScene[] = [
  {
    id: 'scene-generator',
    kind: 'sign',
    rows: [{ file: 'level.dat!/signs/overworld', key: '-91_42_-37.front' }],
    shown: [{ row: 0, holder: 'signs', dimension: 'overworld', at: [-91, 42, -37] }],
  },
  {
    id: 'scene-north-gate',
    kind: 'sign',
    rows: [
      { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.0' },
      { file: 'level.dat!/signs/overworld', key: '12_68_-5.front.1' },
    ],
    shown: [{ row: 0, holder: 'signs', dimension: 'overworld', at: [12, 68, -5] }],
  },
  {
    id: 'scene-book',
    kind: 'book',
    rows: [{ file: 'level.dat!/books', key: 'fabex_thoughts.page.1' }],
    shown: [{ row: 0, holder: 'book_pages', dimension: 'overworld', at: [-88, 43, -34] }],
  },
  {
    id: 'scene-checkpoints',
    kind: 'sign',
    rows: [
      { file: 'level.dat!/signs/overworld', key: 'checkpoint.sign' },
      { file: 'level.dat!/functions/alpine', key: 'level1#24' },
    ],
    shown: [{ row: 0, holder: 'signs', dimension: 'overworld', at: [40, 64, 12] }],
  },
];

export function resolveSampleLook(
  file: string,
  key: string,
  texts: readonly LookDraft[],
  rowsPool: readonly ReviewRow[],
): Promise<MapLook> {
  if (key === 'state.loading') return new Promise(() => {});
  if (key === 'state.world-open') return Promise.reject(new Error('world-open: session.lock is held by Minecraft'));
  if (key === 'state.gone') return Promise.reject(new Error('look-gone: The map has no such row any more.'));

  const textFor = (k: string) => {
    const draft = texts.find(item => item.key === k);
    if (draft) return draft.text;
    const found = rowsPool.find(r => r.id.key === k);
    return found?.translated_text ?? undefined;
  };

  if (key === '-91_42_-37.front') {
    const draft = texts.find(t => t.key === key)?.text;
    const saved = rowsPool.find(r => r.id.key === key)?.translated_text;
    const isInitial = draft === undefined && saved === sampleMapSceneRows[0]!.translated_text;
    return Promise.resolve(sampleOverflowSignLook(isInitial ? undefined : (draft ?? saved ?? '')));
  }
  if (key === '12_68_-5.front.0' || key === '12_68_-5.front.1') {
    const merged: LookDraft[] = [
      { file, key: '12_68_-5.front.0', text: textFor('12_68_-5.front.0') ?? '북쪽 성문' },
      { file, key: '12_68_-5.front.1', text: textFor('12_68_-5.front.1') ?? '출입 금지 구역입니다' },
    ];
    return Promise.resolve(sampleHangingSignLook(merged));
  }
  if (key === 'fabex_thoughts.page.1') {
    return Promise.resolve(sampleBookOverflowLook(textFor(key)));
  }
  if (key === 'checkpoint.sign') {
    return Promise.resolve(sampleMultiPlaceSignLook(textFor(key)));
  }
  if (key === 'sign.gate.0') {
    return Promise.resolve(sampleOverflowSignLook(textFor(key) ?? undefined));
  }
  if (key === 'story.gate.say.1') {
    return Promise.resolve(sampleAllLookKinds.find(k => k.id === 'title-subtitle')!.look);
  }
  if (key === 'level1#24') {
    return Promise.resolve(sampleAllLookKinds.find(k => k.id === 'chat-values-obfuscated')!.look);
  }
  return Promise.reject(new Error('look-gone: No look for this row.'));
}
