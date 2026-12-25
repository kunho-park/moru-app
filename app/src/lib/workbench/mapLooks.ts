import type { Locale, Look, LookDraft, LookLine, LookSpan, LookValue, MapLook, PlaceLook, ReviewRow } from './ipc';
import { mapCause } from './mapCopy';
import { pixelDisplaySize } from './mapPictures';
import { reviewCopy } from './reviewCopy';
import { issueLines } from './reviewText';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
type Words = readonly [string, string, string, string];

const words = {
  sign: ['표지판', 'Sign', '看板', '告示牌'],
  hangingSign: ['매다는 표지판', 'Hanging sign', '吊り看板', '悬挂式告示牌'],
  signBack: ['뒷면', 'Back', '裏面', '背面'],
  book: ['책', 'Book', '本', '书'],
  bookCover: ['책 표지', 'Book cover', '本の表紙', '书封面'],
  item: ['아이템 툴팁', 'Item tooltip', 'アイテムツールチップ', '物品提示'],
  display: ['글자 표시', 'Text display', 'テキスト表示', '文本展示'],
  entityName: ['몹 이름', 'Entity name', 'モブの名前', '实体名称'],
  containerName: ['상자 이름', 'Container title', 'コンテナ名', '容器标题'],
  mapName: ['지도 표식', 'Map marker', '地図のマーカー', '地图标记'],
  chat: ['채팅', 'Chat', 'チャット', '聊天'],
  title: ['화면 제목', 'Title', 'タイトル', '屏幕标题'],
  actionBar: ['액션바', 'Action bar', 'アクションバー', '快捷栏上方'],
  bossBar: ['보스바', 'Boss bar', 'ボスバー', 'Boss 栏'],
  sidebar: ['점수판', 'Sidebar', 'サイドバー', '计分板'],
  dialog: ['대화 상자', 'Dialog', 'ダイアログ', '对话框'],
  advancement: ['발전 과제', 'Advancement', '進捗', '进度'],
  tooltip: ['툴팁', 'Tooltip', 'ツールチップ', '悬停提示'],
  text: ['게임 글', 'In-game text', 'ゲーム内テキスト', '游戏文本'],
  overworld: ['오버월드', 'Overworld', 'オーバーワールド', '主世界'],
  the_nether: ['네더', 'Nether', 'ネザー', '下界'],
  the_end: ['엔드', 'End', 'エンド', '末地'],
  lookBusy: ['다른 작업이 끝난 뒤 다시 불러와요', 'Busy with another task', '他の処理が終わってから再読み込みします', '正在等待其他操作完成'],
  lookError: ['게임 모습을 불러오지 못했어요', 'Could not load in-game preview', 'ゲーム内の見た目を読み込めませんでした', '无法加载游戏内预览'],
  charsOver: ['{n}자 넘침', '{n} {n|char|chars} over', '{n} 文字はみ出し', '超出 {n} 字'],
  linesCharsOver: ['{lines}줄 · {n}자 넘침', '{lines} lines · {n} chars over', '{lines} 行 · {n} 文字はみ出し', '{lines} 行 · 超出 {n} 字'],
  pagesOver: ['{n}줄 넘침', '{n} {n|line|lines} over', '{n} 行はみ出し', '超出 {n} 行'],
  titleTooWide: ['화면 양쪽이 잘릴 수 있어요', 'May clip at screen edges', '画面の両端が切れるおそれがあります', '屏幕两侧可能会被裁切'],
  refusedCopy: ['사본에 원문 남음', 'Stays original in copy', 'コピーでは原文のまま', '副本中保留原文'],
  valueRuntime: ['실행 시 채워지는 값', 'Filled by game at runtime', 'プレイ時にゲームが入れる値', '运行时由游戏填入的值'],
  bookGen0: ['원본', 'Original', '原本', '原版'],
  bookGen1: ['사본', 'Copy', '写し', '副本'],
  bookGen2: ['사본의 사본', 'Copy of copy', '写しの写し', '副本的副本'],
  bookGen3: ['낡음', 'Tattered', 'ボロボロ', '破损'],
} satisfies Record<string, Words>;

export type SignWoodPalette = {
  plank: string;
  plankAlt: string;
  grain: string;
  border: string;
  bevel: string;
  post: string;
  chain: string;
};

const WOOD_PALETTES: Record<string, SignWoodPalette> = {
  oak: { plank: '#b8945f', plankAlt: '#ae8a56', grain: '#947444', border: '#6d532d', bevel: '#cca972', post: '#8a6b3e', chain: '#4b5059' },
  spruce: { plank: '#7c5a37', plankAlt: '#725231', grain: '#5d4126', border: '#46301b', bevel: '#916c45', post: '#5a3f24', chain: '#4b5059' },
  birch: { plank: '#d6ca9e', plankAlt: '#ccc094', grain: '#b4a87e', border: '#877d5b', bevel: '#e6dbb2', post: '#a89c74', chain: '#4b5059' },
  jungle: { plank: '#a87854', plankAlt: '#9e6f4c', grain: '#865b3c', border: '#64422a', bevel: '#bd8d68', post: '#7f5639', chain: '#4b5059' },
  acacia: { plank: '#b46237', plankAlt: '#a85a31', grain: '#8e4925', border: '#6a3419', bevel: '#c9764a', post: '#844423', chain: '#4b5059' },
  dark_oak: { plank: '#4c321c', plankAlt: '#452d18', grain: '#372312', border: '#27170b', bevel: '#604127', post: '#382413', chain: '#4b5059' },
  mangrove: { plank: '#7d3933', plankAlt: '#73332d', grain: '#5e2722', border: '#451a17', bevel: '#944a43', post: '#5c2622', chain: '#4b5059' },
  cherry: { plank: '#e3b8b2', plankAlt: '#d8aca6', grain: '#c1948e', border: '#956a66', bevel: '#f0cac4', post: '#b48782', chain: '#4b5059' },
  bamboo: { plank: '#cfb758', plankAlt: '#c4ac4e', grain: '#a7913c', border: '#7b6a28', bevel: '#e0ca6e', post: '#9e8938', chain: '#4b5059' },
  pale_oak: { plank: '#ddd9d1', plankAlt: '#d2cec6', grain: '#b8b3ab', border: '#8c877f', bevel: '#ece9e2', post: '#aaa59d', chain: '#4b5059' },
  crimson: { plank: '#6e334a', plankAlt: '#642d42', grain: '#502234', border: '#3a1625', bevel: '#84425c', post: '#4f2234', chain: '#4b5059' },
  warped: { plank: '#2d746e', plankAlt: '#286a64', grain: '#1f5651', border: '#143c38', bevel: '#3d8b84', post: '#1f544f', chain: '#4b5059' },
};

const BOSS_BAR_COLORS: Record<string, { fill: string; track: string; edge: string }> = {
  pink: { fill: '#ec46b8', track: '#4c163b', edge: '#f88ad6' },
  blue: { fill: '#3aa0f2', track: '#15344f', edge: '#7cc4fa' },
  red: { fill: '#df3d36', track: '#4c1513', edge: '#f27873' },
  green: { fill: '#4bd44b', track: '#184418', edge: '#89eb89' },
  yellow: { fill: '#e8d838', track: '#4a4412', edge: '#f5ec7d' },
  purple: { fill: '#9f46df', track: '#321647', edge: '#c683f2' },
  white: { fill: '#ebebeb', track: '#484848', edge: '#ffffff' },
};

export function signWoodPalette(wood: string | null): SignWoodPalette {
  const key = (wood ?? 'oak').replace(/^minecraft:/, '');
  return WOOD_PALETTES[key] ?? WOOD_PALETTES.oak!;
}

export function bossBarPalette(color: string): { fill: string; track: string; edge: string } {
  return BOSS_BAR_COLORS[color.toLowerCase()] ?? BOSS_BAR_COLORS.white!;
}

export function bossBarNotches(overlay: string): number {
  const match = /notched_(\d+)/i.exec(overlay);
  return match ? Number(match[1]) : 0;
}

export function lookRowKey(file: string, key: string): string {
  return `${file}\0${key}`;
}

export function lookDraftSignature(revision: string, texts: readonly LookDraft[]): string {
  if (!texts.length) return revision;
  const sorted = [...texts].sort((a, b) => a.file.localeCompare(b.file) || a.key.localeCompare(b.key));
  return `${revision}\n${sorted.map(item => `${item.file}\0${item.key}\0${item.text}`).join('\n')}`;
}

export function lookErrorKind(detail: string): 'gone' | 'world-open' | 'world-changed' | 'busy' | 'error' {
  if (/^look-gone:/i.test(detail)) return 'gone';
  if (/^world-open:/i.test(detail)) return 'world-open';
  if (/^world-changed:/i.test(detail)) return 'world-changed';
  if (/^busy:/i.test(detail) || /Another operation is still using this job/i.test(detail)) return 'busy';
  return 'error';
}

export function lookErrorText(detail: string, locale: Locale): string {
  const col = index[locale];
  const kind = lookErrorKind(detail);
  if (kind === 'busy') return words.lookBusy[col];
  return mapCause(detail, locale) ?? words.lookError[col];
}

export function lookKindLabel(look: Look, locale: Locale): string {
  const col = index[locale];
  switch (look.kind) {
    case 'sign': {
      const base = look.hanging ? words.hangingSign[col] : words.sign[col];
      return look.back ? `${base} · ${words.signBack[col]}` : base;
    }
    case 'book': return look.page === null ? words.bookCover[col] : words.book[col];
    case 'item': return words.item[col];
    case 'display': return words.display[col];
    case 'name': return look.of === 'container' ? words.containerName[col] : look.of === 'map' ? words.mapName[col] : words.entityName[col];
    case 'chat': return words.chat[col];
    case 'title': return words.title[col];
    case 'action_bar': return words.actionBar[col];
    case 'boss_bar': return words.bossBar[col];
    case 'sidebar': return words.sidebar[col];
    case 'dialog': return words.dialog[col];
    case 'advancement': return words.advancement[col];
    case 'tooltip': return words.tooltip[col];
    case 'text': return words.text[col];
  }
}

export function lookGenerationLabel(generation: number, locale: Locale): string {
  const col = index[locale];
  if (generation <= 0) return words.bookGen0[col];
  if (generation === 1) return words.bookGen1[col];
  if (generation === 2) return words.bookGen2[col];
  return words.bookGen3[col];
}

export function lookPlaceMeta(place: PlaceLook, locale: Locale): string {
  const col = index[locale];
  const parts: string[] = [];
  if (place.dimension) {
    const dim = place.dimension.replace(/^minecraft:/, '');
    if (dim === 'overworld') parts.push(words.overworld[col]);
    else if (dim === 'the_nether') parts.push(words.the_nether[col]);
    else if (dim === 'the_end') parts.push(words.the_end[col]);
    else parts.push(dim);
  }
  if (place.at) parts.push(place.at.join(' '));
  if (!parts.length && place.file) {
    const short = place.file.split('/').slice(-2).join('/');
    parts.push(place.line != null ? `${short}:${place.line}` : short);
  }
  return parts.join(' · ');
}

export function lookValueLabel(value: LookValue): string {
  return `${value.kind}: ${value.name}`;
}

export function valueRuntimeHint(locale: Locale): string {
  return words.valueRuntime[index[locale]];
}

/** Trim leading/trailing ASCII spaces out of SVG textLength so glyphs aren't stretched into whitespace. */
export function spanTextFit(span: LookSpan): { visible: string; x: number | null; fitWidth: number | null } {
  const spacePx = span.bold ? 5 : 4;
  const lead = /^ */.exec(span.text)?.[0].length ?? 0;
  const trail = / *$/.exec(span.text)?.[0].length ?? 0;
  const visible = span.text.slice(lead, span.text.length - trail);
  if (span.x === null || span.width === null) {
    return { visible, x: span.x, fitWidth: span.width };
  }
  if (!visible.length) {
    return { visible: '', x: span.x, fitWidth: 0 };
  }
  const x = span.x + lead * spacePx;
  const shrunk = span.width - (lead + trail) * spacePx;
  return { visible, x, fitWidth: shrunk > 1 ? shrunk : span.width };
}

export type CutLineInfo = {
  line: number;
  chars: number;
  px: number;
  text: string;
  rows: number[];
};

export type LookOverflow = {
  cutLines: CutLineInfo[];
  cutChars: number;
  cutPx: number;
  overLines: number;
  overChars: number;
  titleWide: boolean;
  refused: { row: number; why: string }[];
  hasValues: boolean;
  hasObfuscated: boolean;
};

function allLinesOf(look: Look): LookLine[] {
  switch (look.kind) {
    case 'sign': return look.lines;
    case 'book': return [...(look.title ? [look.title] : []), ...(look.author ? [look.author] : []), ...look.lines, ...(look.over ?? [])];
    case 'item': return [...(look.name ? [look.name] : []), ...look.lore];
    case 'display':
    case 'chat':
    case 'tooltip':
    case 'text':
      return look.lines;
    case 'name':
    case 'action_bar':
    case 'boss_bar':
      return [look.line];
    case 'title':
      return [...(look.title ? [look.title] : []), ...(look.subtitle ? [look.subtitle] : [])];
    case 'sidebar':
      return [
        ...(look.title ? [look.title] : []),
        ...look.entries.flatMap(entry => [entry.name, ...(entry.score ? [entry.score] : [])]),
      ];
    case 'dialog':
      return [
        ...(look.title ? [look.title] : []),
        ...look.body.flatMap(b => b.lines),
        ...look.inputs.flatMap(i => [...(i.label ? [i.label] : []), ...(i.options ?? [])]),
        ...look.buttons.flatMap(b => [b.label, ...(b.tooltip ?? [])]),
        ...(look.exit ? [look.exit.label, ...(look.exit.tooltip ?? [])] : []),
      ];
    case 'advancement':
      return [...look.title, ...look.description];
  }
}

function countVisibleChars(text: string): number {
  const trimmed = text.trim();
  return [...(trimmed || text)].length;
}

/** Measure cut characters, page overflow lines, refusal status, and special spans for a look. */
export function inspectLookOverflow(place: PlaceLook, showingOriginal = false): LookOverflow {
  const look = showingOriginal ? place.before : (place.after ?? place.before);
  const lines = allLinesOf(look);
  const cutLines: CutLineInfo[] = [];
  let cutChars = 0;
  let cutPx = 0;
  let hasValues = false;
  let hasObfuscated = false;

  lines.forEach((line, idx) => {
    for (const span of line.spans) {
      if (span.value) hasValues = true;
      if (span.obfuscated) hasObfuscated = true;
    }
    if (line.cut?.length) {
      let text = '';
      let px = 0;
      const rows = new Set<number>();
      for (const span of line.cut) {
        if (span.value) hasValues = true;
        if (span.obfuscated) hasObfuscated = true;
        text += span.text;
        if (span.width != null) px += span.width;
        if (span.row != null) rows.add(span.row);
      }
      const chars = countVisibleChars(text);
      if (chars > 0) {
        cutLines.push({ line: idx, chars, px: Math.round(px), text, rows: [...rows] });
        cutChars += chars;
        cutPx += Math.round(px);
      }
    }
  });

  const overLines = look.kind === 'book' ? (look.over?.length ?? 0) : 0;
  let overChars = 0;
  if (look.kind === 'book' && look.over?.length) {
    for (const line of look.over) {
      const text = line.spans.map(s => s.text).join('');
      overChars += countVisibleChars(text);
    }
  }

  // Standard 16:9 GUI-3 viewport is ~427 game pixels wide; 4× title clips beyond that.
  const titleWide = look.kind === 'title' && Boolean(look.title?.width && look.title.width * 4 > 427);
  const refused = showingOriginal ? [] : (place.refused ?? []);

  return { cutLines, cutChars, cutPx, overLines, overChars, titleWide, refused, hasValues, hasObfuscated };
}

function replaceVars(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)(?:\|([^|}]*)\|([^}]*))?\}/g, (whole, name: string, one?: string, other = '') => {
    const value = vars[name];
    if (value === undefined) return whole;
    return one === undefined ? String(value) : String(value) === '1' ? one : other;
  });
}

export type FieldOverflowBadge = {
  label: string;
  refused: boolean;
  refusedLabel: string | null;
  refusedReasons: string[];
  tone: 'danger' | 'warn';
};

/** Concise actionable overflow indicator to show right beside a review input field (or whole look). */
export function overflowSummaryFor(
  place: PlaceLook | null | undefined,
  locale: Locale,
  rowIndex?: number | null,
): FieldOverflowBadge | null {
  if (!place) return null;
  const col = index[locale];
  const info = inspectLookOverflow(place, false);
  const num = new Intl.NumberFormat(locale);

  const relevantCuts = rowIndex == null
    ? info.cutLines
    : info.cutLines.filter(item => item.rows.length === 0 || item.rows.includes(rowIndex));
  const cutChars = relevantCuts.reduce((sum, item) => sum + item.chars, 0);

  const look = place.after ?? place.before;
  let overLines = 0;
  let overChars = 0;
  if (look.kind === 'book' && look.over?.length) {
    const matched = rowIndex == null
      ? look.over
      : look.over.filter(line => line.spans.some(span => span.row === rowIndex) || line.spans.every(span => span.row == null));
    if (matched.length > 0) {
      overLines = look.over.length;
      for (const line of matched) {
        overChars += countVisibleChars(line.spans.map(span => span.text).join(''));
      }
    }
  }

  const relevantRefused = rowIndex == null
    ? info.refused
    : info.refused.filter(item => item.row === rowIndex);

  const parts: string[] = [];
  if (cutChars > 0) {
    if (relevantCuts.length > 1) {
      parts.push(replaceVars(words.linesCharsOver[col], { lines: num.format(relevantCuts.length), n: num.format(cutChars) }));
    } else {
      parts.push(replaceVars(words.charsOver[col], { n: num.format(cutChars) }));
    }
  }
  if (overLines > 0) {
    if (overChars > 0) {
      parts.push(replaceVars(words.linesCharsOver[col], { lines: num.format(overLines), n: num.format(overChars) }));
    } else {
      parts.push(replaceVars(words.pagesOver[col], { n: num.format(overLines) }));
    }
  }
  if (!parts.length && info.titleWide && rowIndex == null) {
    parts.push(words.titleTooWide[col]);
  }

  if (!parts.length && !relevantRefused.length) return null;

  const t = reviewCopy(locale);
  const refusedReasons = relevantRefused.map(item => issueLines([item.why], t, '', item.why)[0] ?? item.why);
  const refusedLabel = relevantRefused.length > 0 ? words.refusedCopy[col] : null;
  const label = parts.join(' · ') || refusedLabel || '';
  return {
    label,
    refused: relevantRefused.length > 0,
    refusedLabel,
    refusedReasons: [...new Set(refusedReasons)],
    tone: relevantRefused.length > 0 || cutChars > 0 || overLines > 0 ? 'danger' : 'warn',
  };
}

/** Estimate the natural width of a LookLine in game pixels, including any cut suffix. */
export function measureLineWidth(line: LookLine | null | undefined, includeCut = false): number {
  if (!line) return 0;
  let max = line.width ?? 0;
  const check = (spans: readonly LookSpan[]) => {
    for (const span of spans) {
      const end = (span.x ?? 0) + (span.width ?? span.text.length * 6);
      if (end > max) max = end;
    }
  };
  check(line.spans);
  if (includeCut && line.cut?.length) check(line.cut);
  return Math.ceil(max);
}

/** Game-pixel canvas dimensions for each Look kind so SVG scales in clean whole integer steps. */
export function lookCanvasSize(look: Look): { width: number; height: number; maxZoom: number } {
  switch (look.kind) {
    case 'sign': {
      const boardW = look.width + (look.hanging ? 8 : 6);
      const boardH = look.line_height * 4 + 8;
      const topPad = look.hanging ? 16 : 4;
      const bottomPad = !look.hanging && !look.wall ? 14 : 4;
      let maxCutW = 0;
      for (const line of look.lines) {
        if (!line.cut?.length) continue;
        const firstX = line.cut[0]!.x ?? look.width;
        let lineEnd = firstX;
        for (const span of line.cut) {
          const end = (span.x ?? lineEnd) + (span.width ?? span.text.length * 6);
          if (end > lineEnd) lineEnd = end;
        }
        maxCutW = Math.max(maxCutW, Math.ceil(lineEnd - firstX));
      }
      const cutPad = maxCutW > 0 ? Math.min(124, maxCutW + 10) : 0;
      return { width: boardW + 8 + cutPad, height: topPad + boardH + bottomPad, maxZoom: 4 };
    }
    case 'book': {
      const overCount = look.over?.length ?? 0;
      const overH = overCount > 0 ? 12 + overCount * look.line_height + 6 : 0;
      return { width: 160, height: 176 + overH, maxZoom: 2 };
    }
    case 'item': {
      const lines = (look.name ? 1 : 0) + look.lore.length;
      const maxW = Math.max(
        measureLineWidth(look.name),
        ...look.lore.map(l => measureLineWidth(l)),
        look.id ? look.id.length * 6 : 48,
      );
      const gap = look.name && look.lore.length > 0 ? 2 : 0;
      const contentH = Math.max(1, lines) * look.line_height + gap;
      return { width: Math.max(76, maxW + 16), height: contentH + 14, maxZoom: 3 };
    }
    case 'display': {
      const maxW = Math.max(36, ...look.lines.map(l => measureLineWidth(l, true)));
      const contentH = Math.max(1, look.lines.length) * look.line_height;
      return { width: Math.min(340, maxW + 22), height: contentH + 18, maxZoom: 3 };
    }
    case 'name': {
      if (look.of === 'container') {
        const w = Math.max(176, measureLineWidth(look.line) + 16);
        return { width: w, height: 42, maxZoom: 3 };
      }
      if (look.of === 'map') {
        const w = Math.max(88, measureLineWidth(look.line) + 28);
        return { width: w, height: 42, maxZoom: 3 };
      }
      const w = Math.max(48, measureLineWidth(look.line) + 20);
      return { width: w, height: 24, maxZoom: 4 };
    }
    case 'chat': {
      const maxLineW = Math.max(150, ...look.lines.map(l => measureLineWidth(l)));
      const boxW = Math.min(look.width + 8, Math.ceil(maxLineW + 14));
      let maxCutW = 0;
      for (const line of look.lines) {
        if (!line.cut?.length) continue;
        const firstX = line.cut[0]!.x ?? look.width;
        let lineEnd = firstX;
        for (const span of line.cut) {
          const end = (span.x ?? lineEnd) + (span.width ?? span.text.length * 6);
          if (end > lineEnd) lineEnd = end;
        }
        maxCutW = Math.max(maxCutW, Math.ceil(lineEnd - firstX));
      }
      const cutPad = maxCutW > 0 ? Math.min(124, maxCutW + 10) : 0;
      const h = Math.max(1, look.lines.length) * look.line_height + 12;
      return { width: boxW + 4 + cutPad, height: h, maxZoom: 3 };
    }
    case 'title': {
      const tw = measureLineWidth(look.title);
      const sw = measureLineWidth(look.subtitle);
      // Render at half of screen 4x/2x (2x title, 1x subtitle) so proportions stay 2:1 and whole-step zoom scales cleanly.
      const neededW = Math.max(180, Math.min(320, Math.max(tw * 2, sw) + 28));
      const h = (look.title ? 26 : 0) + (look.subtitle ? 14 : 0) + 18;
      return { width: neededW, height: Math.max(40, h), maxZoom: 2 };
    }
    case 'action_bar': {
      const w = Math.max(186, Math.min(340, measureLineWidth(look.line) + 24));
      return { width: w, height: 34, maxZoom: 3 };
    }
    case 'boss_bar': {
      const w = Math.max(198, Math.min(340, measureLineWidth(look.line) + 16));
      return { width: w, height: 28, maxZoom: 3 };
    }
    case 'sidebar': {
      const entries = look.entries.slice(0, 15);
      const titleW = measureLineWidth(look.title);
      const rowW = entries.reduce((m, entry) => {
        const nw = measureLineWidth(entry.name);
        const sw = entry.score ? measureLineWidth(entry.score) : 0;
        const placedScoreEnd = entry.score?.spans[0]?.x != null && entry.score.spans[0].x > 0
          ? sw - 2 : nw + (sw > 0 ? sw + 6 : 0);
        return Math.max(m, nw, placedScoreEnd);
      }, 48);
      const innerW = look.width != null ? Math.ceil(look.width) : Math.max(titleW, rowW);
      const boxW = Math.max(innerW + 4, 52);
      const lines = (look.title ? 1 : 0) + entries.length;
      return { width: Math.max(68, boxW + 8), height: Math.max(1, lines) * look.line_height + 12, maxZoom: 3 };
    }
    case 'dialog': {
      const bodyW = look.body.reduce((m, b) => Math.max(m, b.width + (b.item ? 22 : 0)), 0);
      const inputW = look.inputs.reduce((m, i) => {
        const labelW = i.of === 'boolean' ? 22 + measureLineWidth(i.label) : i.width;
        return Math.max(m, i.width, labelW);
      }, 0);
      const cols = Math.max(1, look.columns || 1);
      const btnMaxW = look.buttons.reduce((m, b) => Math.max(m, b.width), 0);
      const gridW = btnMaxW > 0 ? cols * btnMaxW + (cols - 1) * 4 : 0;
      const exitW = look.exit?.width ?? 0;
      const innerW = Math.max(140, Math.min(310, Math.max(measureLineWidth(look.title), bodyW, inputW, gridW, exitW)));
      let y = 12;
      if (look.title) y += 16;
      for (const b of look.body) {
        const h = Math.max(b.item ? 16 : 0, Math.max(1, b.lines.length) * 10);
        y += h + (b.item ? 8 : 6);
      }
      for (const inp of look.inputs) {
        const labelAbove = inp.of === 'text' && inp.label !== null;
        y += (labelAbove ? 11 : 0) + 20 + 6;
      }
      if (look.buttons.length > 0) {
        const rows = Math.ceil(look.buttons.length / cols);
        y += rows * 20 + (rows - 1) * 4 + 8;
      }
      if (look.exit) y += 22;
      return { width: innerW + 20, height: Math.max(64, y + 8), maxZoom: 2 };
    }
    case 'advancement': {
      const textW = Math.max(
        look.width,
        look.description_width,
        ...look.title.map(l => measureLineWidth(l)),
        ...look.description.map(l => measureLineWidth(l)),
      );
      const w = Math.max(160, textW + 42);
      const titleH = Math.max(1, look.title.length) * 10;
      const descH = look.description.length * 10;
      return { width: w, height: Math.max(36, 14 + titleH + (descH ? descH + 4 : 0)), maxZoom: 3 };
    }
    case 'tooltip': {
      const room = Math.max(look.width, 200);
      const maxW = Math.max(48, Math.min(room, Math.max(0, ...look.lines.map(l => measureLineWidth(l)))));
      return { width: maxW + 16, height: Math.max(1, look.lines.length) * look.line_height + 14, maxZoom: 3 };
    }
    case 'text': {
      const maxW = Math.max(48, ...look.lines.map(l => measureLineWidth(l, true)));
      return { width: Math.min(340, maxW + 16), height: Math.max(1, look.lines.length) * 10 + 14, maxZoom: 3 };
    }
  }
}

export function lookDisplaySize(
  look: Look,
  maxWidth: number,
  maxHeight: number,
): { viewW: number; viewH: number; width: number; height: number; zoom: number } {
  const { width: viewW, height: viewH, maxZoom } = lookCanvasSize(look);
  const fit = pixelDisplaySize(viewW, viewH, maxWidth, maxHeight, maxZoom);
  return { viewW, viewH, ...fit };
}

export type SceneLookGroup = {
  /** Primary row whose `map_look` drives this group. */
  anchor: ReviewRow;
  /** All rows in this scene that belong to the same sign/page/title look. */
  rows: ReviewRow[];
};

/** Group rows inside a map scene when a loaded `PlaceLook` says several rows share one sign, book page or title. */
export function groupSceneRowsByLook(
  rows: readonly ReviewRow[],
  lookOf: (row: ReviewRow) => MapLook | null | undefined,
): SceneLookGroup[] {
  const byCoord = new Map<string, ReviewRow>();
  for (const row of rows) byCoord.set(lookRowKey(row.id.file, row.id.key), row);

  // Map every sibling row mentioned in any loaded PlaceLook to its shared member list.
  const siblingsOf = new Map<string, string[]>();
  for (const row of rows) {
    const place = lookOf(row)?.places[0];
    if (!place || place.rows.length <= 1) continue;
    const keys = place.rows
      .map(ref => lookRowKey(ref.file, ref.key))
      .filter(k => byCoord.has(k));
    if (keys.length <= 1) continue;
    for (const k of keys) {
      if (!siblingsOf.has(k)) siblingsOf.set(k, keys);
    }
  }

  const used = new Set<string>();
  const groups: SceneLookGroup[] = [];
  for (const row of rows) {
    const key = lookRowKey(row.id.file, row.id.key);
    if (used.has(key)) continue;
    const siblingKeys = siblingsOf.get(key) ?? [key];
    const groupRows: ReviewRow[] = [];
    for (const k of siblingKeys) {
      if (used.has(k)) continue;
      const found = byCoord.get(k);
      if (found) {
        used.add(k);
        groupRows.push(found);
      }
    }
    if (groupRows.length > 0) {
      groups.push({ anchor: groupRows[0]!, rows: groupRows });
    }
  }
  return groups;
}
