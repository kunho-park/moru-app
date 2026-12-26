import { describe, expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, MapPicture, ReviewRow } from './ipc';
import {
  groupPictureRows,
  isPictureRow,
  leftByKey,
  MAP_PICTURES_FILE,
  pictureErrorKind,
  pictureErrorText,
  pictureIdOf,
  pictureLeftReason,
  pictureOrigin,
  pictureRevision,
  pixelDisplaySize,
  translatedPictureIds,
} from './mapPictures';

plugin({
  name: 'svelte-runes-pictures',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});

const { MapPictureShelf } = await import('./mapPictureShelf.svelte');

const picRow = (picture: string, idx: number, source: string, translated: string | null, over: Partial<ReviewRow> = {}): ReviewRow => ({
  id: { file: MAP_PICTURES_FILE, key: `${picture}.${idx}_text`, source_digest: `${picture}-${idx}` },
  source_text: source,
  translated_text: translated,
  status: translated ? 'passed' : 'pending',
  errors: [],
  revision: 1,
  reviewed: Boolean(translated),
  changed: false,
  ...over,
});

const signRow: ReviewRow = {
  id: { file: 'level.dat!/signs/overworld', key: 'sign.0', source_digest: 's0' },
  source_text: 'Entrance',
  translated_text: '입구',
  status: 'passed',
  errors: [],
  revision: 1,
  reviewed: true,
  changed: false,
};

describe('grouping picture rows', () => {
  test('extracts picture ids only from level.dat!/pictures rows and preserves reading order', () => {
    expect(pictureIdOf(signRow.id)).toBeNull();
    expect(isPictureRow(signRow)).toBe(false);
    expect(pictureIdOf({ file: MAP_PICTURES_FILE, key: 'a1b2c3d4e5f6.0_text' })).toBe('a1b2c3d4e5f6');
    expect(pictureIdOf({ file: MAP_PICTURES_FILE, key: 'wall.0.top.12_text' })).toBe('wall.0.top');
    expect(pictureIdOf({ file: MAP_PICTURES_FILE, key: 'not_a_picture_key' })).toBeNull();

    const rows = [
      signRow,
      picRow('pic-a', 0, 'LEVEL 1', '레벨 1'),
      picRow('pic-a', 1, 'START HERE', '여기서 시작', { status: 'warning', changed: true }),
      picRow('pic-b', 0, 'KEEP OUT', null, { status: 'failed' }),
      picRow('pic-c', 0, 'EXIT', '출구'),
    ];
    const groups = groupPictureRows(rows);
    expect(groups.map(g => ({
      picture: g.picture,
      keys: g.rows.map(r => r.id.key),
      translated: g.translated,
      issues: g.issues,
      edited: g.edited,
    }))).toEqual([
      { picture: 'pic-a', keys: ['pic-a.0_text', 'pic-a.1_text'], translated: 2, issues: 1, edited: 1 },
      { picture: 'pic-b', keys: ['pic-b.0_text'], translated: 0, issues: 1, edited: 0 },
      { picture: 'pic-c', keys: ['pic-c.0_text'], translated: 1, issues: 0, edited: 0 },
    ]);
    expect(translatedPictureIds(rows)).toEqual(['pic-a', 'pic-c']);
  });

  test('revision fingerprint changes whenever any line of the picture is edited or changes status', () => {
    const base = [picRow('pic-a', 0, 'LEVEL 1', '레벨 1'), picRow('pic-a', 1, 'GO', '출발')];
    const edited = [base[0]!, { ...base[1]!, translated_text: '시작', revision: 2 }];
    expect(pictureRevision(base)).not.toBe(pictureRevision(edited));
  });
});

describe('MapPictureShelf caching and redrawing', () => {
  const samplePic = (tag: string): MapPicture => ({
    width: 256,
    height: 128,
    about: 'blue sign',
    before: `data:image/png;base64,before-${tag}`,
    after: `data:image/png;base64,after-${tag}`,
    left: [],
  });

  test('fetches once for the same revision and asks again when a line of that picture changes', async () => {
    let calls = 0;
    const client = {
      kind: 'native',
      async call(command: string, args: { id: string; picture: string }) {
        expect(command).toBe('picture');
        expect(args).toEqual({ id: 'job-1', picture: 'pic-a' });
        calls++;
        return samplePic(`v${calls}`);
      },
    } as unknown as DesktopClient;

    const shelf = new MapPictureShelf(client, 'job-1');
    const rev1 = pictureRevision([picRow('pic-a', 0, 'LEVEL 1', '레벨 1')]);
    await shelf.ensure('pic-a', rev1);
    expect(calls).toBe(1);
    expect(shelf.get('pic-a')).toMatchObject({ status: 'ready', refreshing: false, data: { after: 'data:image/png;base64,after-v1' } });

    // Same revision does not re-fetch.
    await shelf.ensure('pic-a', rev1);
    expect(calls).toBe(1);

    // Editing a line changes the revision and asks the backend again.
    const rev2 = pictureRevision([picRow('pic-a', 0, 'LEVEL 1', '1단계', { revision: 2 })]);
    await shelf.ensure('pic-a', rev2);
    expect(calls).toBe(2);
    expect(shelf.get('pic-a')).toMatchObject({ status: 'ready', refreshing: false, data: { after: 'data:image/png;base64,after-v2' } });
  });

  test('keeps the previous image visible while refreshing and handles picture-gone, busy and errors', async () => {
    let reply!: (pic: MapPicture) => void;
    let mode: 'pending' | 'gone' | 'busy' | 'error' = 'pending';
    const client = {
      kind: 'native',
      call() {
        if (mode === 'pending') return new Promise<MapPicture>(resolve => { reply = resolve; });
        if (mode === 'gone') return Promise.reject(new Error('picture-gone: The map has no such picture any more.'));
        if (mode === 'busy') return Promise.reject(new Error('Another operation is still using this job or session.'));
        return Promise.reject(new Error('world-open: session.lock'));
      },
    } as unknown as DesktopClient;

    const shelf = new MapPictureShelf(client, 'job-1');
    const first = shelf.ensure('pic-a', 'r1');
    expect(shelf.get('pic-a')).toMatchObject({ status: 'loading', data: null, refreshing: false });
    reply(samplePic('v1'));
    await first;

    // Refreshing keeps the old pixels in place until the redraw finishes.
    const second = shelf.ensure('pic-a', 'r2');
    expect(shelf.get('pic-a')).toMatchObject({ status: 'ready', refreshing: true, data: { after: 'data:image/png;base64,after-v1' } });
    reply(samplePic('v2'));
    await second;
    expect(shelf.get('pic-a')).toMatchObject({ status: 'ready', refreshing: false, data: { after: 'data:image/png;base64,after-v2' } });

    mode = 'busy';
    await shelf.ensure('pic-a', 'r3');
    expect(shelf.get('pic-a')).toMatchObject({ status: 'busy', data: { after: 'data:image/png;base64,after-v2' } });

    mode = 'error';
    await shelf.ensure('pic-a', 'r4');
    expect(shelf.get('pic-a')?.status).toBe('error');

    mode = 'gone';
    await shelf.ensure('pic-a', 'r5');
    expect(shelf.get('pic-a')).toMatchObject({ status: 'gone', data: null });
  });
});

describe('pixel scaling, modpack origins, left reasons and errors', () => {
  test('enlarges small coarse pictures by whole integer steps and scales soft-edge pictures smoothly without upscaling', () => {
    expect(pixelDisplaySize(128, 128, 420, 420)).toEqual({ width: 384, height: 384, zoom: 3 });
    expect(pixelDisplaySize(256, 128, 520, 300)).toEqual({ width: 512, height: 256, zoom: 2 });
    expect(pixelDisplaySize(640, 512, 320, 400)).toEqual({ width: 320, height: 256, zoom: 0.5 });
    // Soft-edge modpack pictures (coarse: false) never upscale past 1x and shrink smoothly up to 4000px.
    expect(pixelDisplaySize(256, 128, 600, 400, 4, false)).toEqual({ width: 256, height: 128, zoom: 1 });
    expect(pixelDisplaySize(4000, 2000, 500, 400, 4, false)).toEqual({ width: 500, height: 250, zoom: 0.125 });
  });

  test('detects modpack picture rows and labels them by mod or menu instead of only Picture N', () => {
    const places = new Map([
      ['config/fancymenu/assets/exit.png', { name: null, kind: 'pictures' as const }],
      ['mods/create.jar!/assets/create/textures/gui/title.png', { name: 'Create', kind: 'pictures' as const }],
    ]);
    const menuRow: ReviewRow = {
      id: { file: 'config/fancymenu/assets/exit.png', key: 'menu01.0_text', source_digest: 'm0' },
      source_text: 'EXIT', translated_text: '나가기', status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    };
    const modRow: ReviewRow = {
      id: { file: 'mods/create.jar!/assets/create/textures/gui/title.png', key: 'mod01.0_text', source_digest: 'c0' },
      source_text: 'CREATE', translated_text: '크리에이트', status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    };
    expect(pictureIdOf(menuRow.id, places)).toBe('menu01');
    expect(pictureIdOf(modRow.id, places)).toBe('mod01');
    expect(isPictureRow(menuRow, places)).toBe(true);
    const groups = groupPictureRows([menuRow, modRow], places);
    expect(groups.map(g => g.picture)).toEqual(['menu01', 'mod01']);
    expect(pictureOrigin(groups[0]!, 0, places, 'ko', n => `그림 ${n}`)).toEqual({ title: '메뉴', file: 'exit.png' });
    expect(pictureOrigin(groups[1]!, 1, places, 'ko', n => `그림 ${n}`)).toEqual({ title: 'Create', file: 'title.png' });
    expect(pictureOrigin({ file: MAP_PICTURES_FILE }, 0, places, 'ko', n => `그림 ${n}`)).toEqual({ title: '그림 1', file: null });
  });

  test('translates known undrawn reasons including missing fonts and error codes in all four languages', () => {
    for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
      expect(pictureLeftReason('the letters of this text were not found in its picture', locale).length).toBeGreaterThan(0);
      expect(pictureLeftReason('no font has the letters of this translation', locale).length).toBeGreaterThan(0);
      expect(pictureLeftReason('the translation came out wrong in its picture', locale))
        .not.toBe(pictureLeftReason('unknown reason', locale));
      for (const reason of [
        'its letters have more colours than new ones could',
        "its letters can't be told from what they stand on",
        'a translation would hardly be seen in its place',
      ]) {
        expect(pictureLeftReason(reason, locale)).not.toBe(pictureLeftReason('unknown reason', locale));
      }
      const missing = 'the font East Sea Dokdo could not be fetched: no connection (dns error)';
      expect(pictureLeftReason(missing, locale)).toContain('East Sea Dokdo');
      expect(pictureLeftReason(missing, locale)).not.toContain('dns');
      expect(pictureErrorText('picture-gone: missing', locale).length).toBeGreaterThan(0);
      expect(pictureErrorText('world-open: lock', locale).length).toBeGreaterThan(0);
    }
    expect(pictureErrorKind('picture-gone: missing')).toBe('gone');
    expect(pictureErrorKind('Another operation is still using this job or session.')).toBe('busy');
    expect(pictureErrorKind('world-open: lock')).toBe('error');
    expect(leftByKey({ left: [['p.0_text', 'no font has the letters of this translation']] }).get('p.0_text'))
      .toBe('no font has the letters of this translation');
  });
});
