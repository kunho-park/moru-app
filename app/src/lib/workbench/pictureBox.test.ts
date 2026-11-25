import { expect, test } from 'bun:test';
import { canvasPngPixels, fitPictureText, pictureRectsOverlap, withinPicture } from './pictureBox';

const graphemes = new Intl.Segmenter('ko', { granularity: 'grapheme' });

function typeFixture(overhang = 0) {
  return {
    font: '',
    measureText(text: string) {
      const size = Number(this.font.split(' ')[1]?.slice(0, -2));
      const width = Array.from(graphemes.segment(text)).length * size - (text === 'AV' ? 2 : 0);
      return {
        width, actualBoundingBoxLeft: text ? overhang : 0, actualBoundingBoxRight: width,
        actualBoundingBoxAscent: size * 0.75, actualBoundingBoxDescent: size * 0.25,
        fontBoundingBoxAscent: size * 0.75, fontBoundingBoxDescent: size * 0.25,
      };
    },
  };
}

test('wraps full combining clusters and preserves explicit blank lines', () => {
  const layout = fitPictureText(typeFixture(), '한👩🏽‍🚀\n\n글', 6, 27, 'sans-serif', graphemes);
  expect(layout?.lines.map(({ text }) => text)).toEqual(['한', '👩🏽‍🚀', '', '글']);
  expect(layout?.size).toBe(6);
});

test('measures shaped adjacent glyphs as a line and fits the largest size', () => {
  const layout = fitPictureText(typeFixture(), 'AV', 18, 14, 'sans-serif', graphemes);
  expect(layout?.lines.map(({ text }) => text)).toEqual(['AV']);
  expect(layout?.size).toBe(10);
});

test('refuses a glyph overhang or a line that would not fit at minimum size', () => {
  expect(fitPictureText(typeFixture(2), '글', 7, 12, 'sans-serif', graphemes)).toBeNull();
  expect(fitPictureText(typeFixture(), '흙\n돌', 8, 12, 'sans-serif', graphemes)).toBeNull();
});

test('bounds use integer original pixels and permit touching edges', () => {
  const first = { x: 0, y: 0, width: 4, height: 8 };
  const second = { x: 4, y: 4, width: 4, height: 4 };
  expect(withinPicture(second, 8, 8)).toBe(true);
  expect(withinPicture({ ...second, x: 4.5 }, 8, 8)).toBe(false);
  expect(withinPicture({ ...second, x: 5 }, 8, 8)).toBe(false);
  expect(pictureRectsOverlap(first, second)).toBe(false);
  expect(pictureRectsOverlap(first, { ...second, x: 3 })).toBe(true);
});

test('canvas PNG keeps identical image chunks without encoder metadata', async () => {
  const bare = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==';
  const tagged = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAAXNSR0IArs4c6QAAAAlwSFlzAAAOxAAADsQBlSsOGwAAAA1JREFUeJxjEFQy/g8AAhQBZgTg3n8AAAAASUVORK5CYII=';
  const png = canvasPngPixels(Uint8Array.from(atob(tagged), (byte) => byte.charCodeAt(0)).buffer);
  expect(png.type).toBe('image/png');
  expect(Buffer.from(await png.arrayBuffer()).toString('base64')).toBe(bare);
});
