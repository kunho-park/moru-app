import { expect, test } from 'bun:test';
import type { ExportResult, Locale, ReviewRow } from './ipc';
import { artifactAmount, artifactFacts, currentCounts, deliveryProblem, publicationCopy, receiptTitle } from './publication';

const locales: Locale[] = ['ko', 'en', 'ja', 'zh-CN'];

test('every word is there in every language', () => {
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(Object.values(text).every(value => value.trim().length > 0)).toBe(true);
  }
});

test('an export or an apply that fails as a whole says why and what to do', () => {
  const known = [
    ['no installable translations in this job: mods/a.jar!/a.json / pages[0].text: markup /$ dropped (1x); it must appear exactly as in the source', 'nothingToInstall'],
    ['The Minecraft version has changed. Start a new translation for this pack version.', 'versionChanged'],
    ['C:\\Users\\me\\Desktop\\Pack 한글패치.zip: disk full', 'diskFull'],
    ['D:\\: access denied', 'cannotWrite'],
    ['\\\\nas\\packs: access denied', 'cannotWrite'],
    ['pack.mcmeta: access denied', 'cannotWrite'],
    ['/mnt/cd: read-only location', 'cannotWrite'],
    ['C:\\Users\\me\\a\\b: name too long or not allowed', 'badPath'],
    ['C:\\Users\\me\\Desktop\\Pack 한글패치: in use by another program', 'fileInUse'],
    ['E:\\packs: not found', 'folderGone'],
    ['The folder moved or was replaced. Choose the original folder again.', 'folderMoved'],
    ['The approved modpack folder moved or now points somewhere else. Reattach the folder.', 'folderMoved'],
    ['Choose an output directory outside the source modpack.', 'insidePack'],
  ] as const;
  for (const locale of locales) {
    const text = publicationCopy(locale);
    for (const [raw, cause] of known) expect(deliveryProblem(locale, raw)).toBe(text[cause]);
    for (const raw of [null, undefined, '', 'Another apply is still running.', 'HTTP 404: not found', 'HTTP 403: access denied']) {
      expect(deliveryProblem(locale, raw)).toBeNull();
    }
  }
});

test('exported files are labelled by kind: archives are required, the lock is a record', () => {
  const folder = '/exports/FTB Evolution Lite 한글패치 1.4.0';
  const manifest: ExportResult = {
    directory: folder, automatic: true,
    files: [`${folder}/FTB Evolution Lite 한글패치 1.4.0.zip`, `${folder}/FTB Evolution Lite 한글패치 1.4.0 원문 병기 덮어쓰기.zip`, `${folder}/moru.lock`],
    sizes: { [`${folder}/FTB Evolution Lite 한글패치 1.4.0.zip`]: 19_000, [`${folder}/moru.lock`]: 58_500 },
    kinds: {
      [`${folder}/FTB Evolution Lite 한글패치 1.4.0.zip`]: 'resource_pack',
      [`${folder}/FTB Evolution Lite 한글패치 1.4.0 원문 병기 덮어쓰기.zip`]: 'overrides_bilingual',
      [`${folder}/moru.lock`]: 'moru_lock',
    },
  };
  const [pack, bilingual, lock] = artifactFacts(manifest);
  expect(pack).toMatchObject({ name: 'FTB Evolution Lite 한글패치 1.4.0.zip', kind: 'resource', required: true, bilingual: false });
  expect(bilingual).toMatchObject({ kind: 'bilingualOverrides', required: true, bilingual: true, size: undefined });
  expect(lock).toMatchObject({ name: 'moru.lock', kind: 'lock', required: false });
  expect(artifactAmount(pack!, 'ko')).toBe('필수 · 19kB');
  expect(artifactAmount(lock!, 'ko')).toBe('기록 · 58.5kB');
  expect(artifactAmount(bilingual!, 'ko')).toBe('필수');
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(artifactAmount(lock!, locale)).toStartWith(`${text.record} · `);
    expect(text.record).not.toBe(text.required);
  }
  expect(artifactFacts(null)).toEqual([]);
});

test('the receipt calls the automatic save a save and only a chosen folder an export', () => {
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(receiptTitle(locale, true, false)).toBe(text.autoSaved);
    expect(receiptTitle(locale, false, false)).toBe(text.exported);
    expect(receiptTitle(locale, true, true)).toBe(text.refreshingExport);
    expect(new Set([text.autoSaved, text.exported, text.refreshingExport]).size).toBe(3);
  }
  expect(receiptTitle('ko', true, false)).toBe('자동 저장했어요');
  expect(receiptTitle('ko', false, false)).toBe('내보냈어요');
});

test('counts follow review once its rows are loaded, else the run summary', () => {
  const stats = { translated_entries: 450, failed_entries: 3, pending_entries: 0 };
  expect(currentCounts(null, stats)).toEqual(stats);
  expect(currentCounts(null, null)).toBeNull();
  const rows: Pick<ReviewRow, 'status'>[] = [
    ...Array.from({ length: 452 }, () => ({ status: 'passed' as const })),
    { status: 'warning' }, { status: 'pending' }, { status: 'tm_hit' },
  ];
  expect(currentCounts(rows, stats)).toEqual({ translated_entries: 453, failed_entries: 0, pending_entries: 1 });
});
