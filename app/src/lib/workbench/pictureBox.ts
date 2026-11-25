import type { PictureRegion } from './ipc';

export const pictureRegionLimit = 32;
export const pictureRedrawLimit = 1024;

export function pictureLanguage(target: string): string {
  try { return new Intl.Locale(target.replaceAll('_', '-')).baseName; }
  catch { return 'und'; }
}

export function withinPicture(rect: PictureRegion['rect'], width: number, height: number): boolean {
  return [rect.x, rect.y, rect.width, rect.height].every(Number.isInteger) &&
    rect.x >= 0 && rect.y >= 0 && rect.width > 0 && rect.height > 0 &&
    rect.x + rect.width <= width && rect.y + rect.height <= height;
}

export function pictureRectsOverlap(a: PictureRegion['rect'], b: PictureRegion['rect']): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

const minFont = 6;
const pictureFont = (pixels: number, family: string) => `650 ${pixels}px ${family}`;

type Metrics = Pick<TextMetrics, 'width' | 'actualBoundingBoxLeft' | 'actualBoundingBoxRight' |
  'actualBoundingBoxAscent' | 'actualBoundingBoxDescent' | 'fontBoundingBoxAscent' | 'fontBoundingBoxDescent'>;
type Typesetter = Pick<CanvasRenderingContext2D, 'font'> & { measureText(text: string): Metrics };
type Line = { text: string; left: number; width: number; baseline: number };
type Layout = { size: number; height: number; lines: Line[] };

export function fitPictureText(context: Typesetter, text: string, width: number, height: number,
  family: string, graphemes: Intl.Segmenter): Layout | null {
  const paragraphs = text.split(/\r\n|[\r\n\u2028\u2029]/u)
    .map((paragraph) => paragraph.split(/([ \t\u3000]+)/u));
  let low = minFont;
  let high = Math.floor(height);
  let best: Layout | null = null;

  function trySize(size: number): Layout | null {
    context.font = pictureFont(size, family);
    const lines: Line[] = [];
    const lineGap = Math.ceil(size * 0.14);
    const measure = (text: string) => {
      const metric = context.measureText(text);
      const left = Math.max(0, metric.actualBoundingBoxLeft);
      const right = Math.max(metric.width, metric.actualBoundingBoxRight);
      return {
        text, left, width: left + right,
        ascent: Math.max(metric.actualBoundingBoxAscent, metric.fontBoundingBoxAscent || size * 0.8),
        descent: Math.max(metric.actualBoundingBoxDescent, metric.fontBoundingBoxDescent || size * 0.2),
      };
    };
    let used = 0;
    let line = measure('');
    const addLine = () => {
      if (lines.length) used += lineGap;
      const baseline = used + line.ascent;
      used = baseline + line.descent;
      if (used > height) return false;
      lines.push({ text: line.text, left: line.left, width: line.width, baseline });
      line = measure('');
      return true;
    };

    for (const runs of paragraphs) {
      let space = '';
      for (const [index, word] of runs.entries()) {
        if (index % 2) { space = word; continue; }
        if (!word) continue;
        const next = measure(line.text + space + word);
        space = '';
        if (next.width <= width) { line = next; continue; }
        if (line.text && !addLine()) return null;
        const unwrapped = measure(word);
        if (unwrapped.width <= width) { line = unwrapped; continue; }
        // Wrap a long word or unspaced text without splitting a grapheme. Shape
        // each whole candidate line so kerning and joining are preserved.
        for (const { segment } of graphemes.segment(word)) {
          const joined = measure(line.text + segment);
          if (joined.width <= width) { line = joined; continue; }
          if (!line.text || !addLine()) return null;
          line = measure(segment);
          if (line.width > width) return null;
        }
      }
      if (!addLine()) return null;
    }
    return { size, height: used, lines };
  }

  // Only render a measured layout: never use fillText's maxWidth (which can
  // horizontally squash text) and never crop or replace text with an ellipsis.
  while (low <= high) {
    const size = Math.floor((low + high) / 2);
    const layout = trySize(size);
    if (layout) { best = layout; low = size + 1; }
    else high = size - 1;
  }
  return best;
}

/// Retain canvas-encoded pixels, not encoder-specific ancillary chunks.
/// WebKit/CoreGraphics can tag its sRGB output with an embedded color profile,
/// which is unnecessary here and not accepted by the native raster compositor.
export function canvasPngPixels(buffer: ArrayBuffer): Blob {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  if (bytes.length < 20 || view.getUint32(0) !== 0x89504e47 || view.getUint32(4) !== 0x0d0a1a0a)
    throw new Error('Canvas did not encode a PNG');
  const parts = [bytes.subarray(0, 8)];
  for (let offset = 8; offset + 12 <= bytes.length;) {
    const end = offset + 12 + view.getUint32(offset);
    if (end > bytes.length) break;
    const kind = view.getUint32(offset + 4);
    // Bit 5 of the first type byte distinguishes ancillary from critical.
    if (!(kind & 0x20000000)) parts.push(bytes.subarray(offset, end));
    if (kind === 0x49454e44 && end === bytes.length) return new Blob(parts, { type: 'image/png' }); // IEND
    offset = end;
  }
  throw new Error('Canvas encoded an incomplete PNG');
}

async function canvasPngBase64(canvas: HTMLCanvasElement): Promise<string> {
  // Canvas and FileReader are callback-only on the app's ES2023 baseline.
  const encoded = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new Error('Canvas could not encode the PNG'));
    }, 'image/png');
  });
  const png = canvasPngPixels(await encoded.arrayBuffer());
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    const prefix = 'data:image/png;base64,';
    reader.onload = () => {
      const result = reader.result;
      if (typeof result === 'string' && result.startsWith(prefix)) resolve(result.slice(prefix.length));
      else reject(new Error('Canvas could not encode the PNG'));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(png);
  });
}

export async function buildPictureOverlay(width: number, height: number, regions: PictureRegion[], target: string):
  Promise<{ png: string } | { overflowAt: number }> {
  const language = pictureLanguage(target);
  const graphemes = new Intl.Segmenter(language, { granularity: 'grapheme' });
  const style = getComputedStyle(document.documentElement);
  const prefix = language.split('-')[0];
  const fontToken = prefix === 'ja' ? '--font-ja' : prefix === 'zh' ? '--font-zh' : prefix === 'ko' ? '--font-ko' : '--font-en';
  const fontFamily = style.getPropertyValue(fontToken).trim() || '"Pretendard Variable", system-ui, sans-serif';
  // Request the bundled font before measuring; the token's local families are
  // deliberate fallbacks if it cannot be loaded or does not cover the text.
  await document.fonts.load(pictureFont(16, '"Pretendard Variable"')).catch(() => undefined);

  const canvas = document.createElement('canvas');
  canvas.lang = language;
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d', { colorSpace: 'srgb' });
  if (!ctx) throw new Error('Canvas 2D is unavailable');
  const script = new Intl.Locale(language).maximize().script;
  ctx.direction = script && /^(Arab|Hebr|Thaa|Nkoo|Adlm|Syrc|Rohg)$/u.test(script) ? 'rtl' : 'ltr';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'alphabetic';
  const back = style.getPropertyValue('--bg-deep').trim();
  const ink = style.getPropertyValue('--fg').trim();

  for (const [index, { rect, translation }] of regions.entries()) {
    const padding = Math.max(1, Math.min(12, Math.floor(Math.min(rect.width, rect.height) / 12)));
    const innerWidth = rect.width - 2 * padding;
    const innerHeight = rect.height - 2 * padding;
    const layout = fitPictureText(ctx, translation, innerWidth, innerHeight, fontFamily, graphemes);
    if (!layout) return { overflowAt: index };
    ctx.fillStyle = back;
    ctx.fillRect(rect.x, rect.y, rect.width, rect.height);
    ctx.fillStyle = ink;
    ctx.font = pictureFont(layout.size, fontFamily);
    const top = rect.y + padding + (innerHeight - layout.height) / 2;
    for (const line of layout.lines) {
      ctx.fillText(line.text, rect.x + padding + (innerWidth - line.width) / 2 + line.left, top + line.baseline);
    }
  }

  return { png: await canvasPngBase64(canvas) };
}
