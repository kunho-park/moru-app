import { expect, test } from 'bun:test';
import type { ExportResult, Locale, ReviewRow, Stats } from './ipc';
import { artifactAmount, artifactFacts, currentCounts, deliveryProblem, exclusionNote, modShareNote, passingRows, publicationCopy, publicationStage, publishRefusal, receiptTitle, retriedStats, siteHost, updateOffer, withheldNote } from './publication';

const site = 'https://moru.gg';
const example = {
  state: 'completed', is_example: false, is_mock: false, publication: null, publication_pending: false,
} satisfies Parameters<typeof publicationStage>[0];
const receipt = { pack_id: 'pack-example', url: `${site}/ko/pack/pack-example` };
const locales: Locale[] = ['ko', 'en', 'ja', 'zh-CN'];

test('only completed real translation jobs can offer sharing', () => {
  expect(publicationStage(example, site, false)).toBe('ready');
  expect(publicationStage(example, 'http://127.0.0.1:4194', false)).toBe('ready');
  expect(publicationStage(example, null, false)).toBe('unavailable');
  for (const job of [
    { ...example, state: 'running' as const },
    { ...example, is_example: true },
    { ...example, is_mock: true },
    { ...example, is_map: true },
  ]) expect(publicationStage(job, site, false)).toBe('ineligible');
});

test('a known failure is retryable but an unconfirmed registration is not a receipt', () => {
  expect(publicationStage(example, site, true)).toBe('failed');
  expect(publicationStage({ ...example, publication_pending: true }, site, true)).toBe('unconfirmed');
  expect(publicationStage({ ...example, publication_pending: true, publication: receipt }, site, true)).toBe('published');
});

test('reviewed changes after publishing are offered to the same post only to the same kind of uploader', () => {
  const anonymous = { ...receipt, review_revision: 2, anonymous: true };
  const account = { ...anonymous, anonymous: false };
  expect(updateOffer(anonymous, false)).toBeNull(); // Unchanged since publishing.
  expect(updateOffer({ ...anonymous, changed: true }, false)).toBe('update');
  expect(updateOffer({ ...account, changed: true }, true)).toBe('update');
  expect(updateOffer({ ...anonymous, changed: true }, true)).toBe('anonymousPost');
  expect(updateOffer({ ...account, changed: true }, false)).toBe('accountPost');
  expect(updateOffer(null, true)).toBeNull();

  const changed = { ...example, publication: { ...anonymous, changed: true } };
  expect(publicationStage(changed, site, false)).toBe('changed');
  expect(publicationStage(changed, null, false)).toBe('published');
  expect(publicationStage({ ...example, publication: anonymous }, site, false)).toBe('published');
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(publishRefusal(locale, 'could not register the pack: HTTP 403')).toBe(text.notOwner);
    expect(publishRefusal(locale, 'Moru may already have registered this update. Check the site before sending it again. timed out')).toBe(text.unconfirmed);
  }
});

test('exclusions are local counts from this run or from the saved publication', () => {
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    const run = { unsupported_files: ['private-name'] };
    expect(exclusionNote(locale, null)).toBeNull(); // Completed job reopened before publishing.
    expect(exclusionNote(locale, null, run)).toContain('1');
    expect(exclusionNote(locale, null, run)).not.toContain('private-name');
    expect(exclusionNote(locale, { ...receipt, excluded_source_files: 16 }, run)).toContain('16');
    expect(exclusionNote(locale, { ...receipt, excluded_source_files: 0 })).toContain('0');
    expect(exclusionNote(locale, receipt)).toBeNull(); // Saved before the count was kept.
  }
});

test('every desktop locale has pending and receipt actions', () => {
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(Object.values(text).every(value => value.trim().length > 0)).toBe(true);
    expect(text.submit).not.toBe(text.openPublication);
  }
});

test('withheld rows come from the receipt, or from the run before publishing', () => {
  const stats = { failed_entries: 3, pending_entries: 2 };
  for (const locale of locales) {
    expect(withheldNote(locale, null, stats)).toContain('5');
    expect(withheldNote(locale, null, { failed_entries: 0, pending_entries: 0 })).toBeNull();
    expect(withheldNote(locale, null)).toBeNull();
    expect(withheldNote(locale, { ...receipt, withheld_rows: 12 }, stats)).toContain('12');
    // Before withheld rows were counted, publishing required every row to be finished.
    expect(withheldNote(locale, receipt, stats)).toBeNull();
  }
  expect(withheldNote('ko', null, { failed_entries: 12, pending_entries: 0 })).toBe('원문 유지 12줄');
});

test('known local refusals get a short cause; anything else stays generic', () => {
  const known = [
    ['Only completed jobs can be published.', 'notCompleted'],
    ['only a completed job can be published', 'notCompleted'],
    ['source files or keys changed; translate the updated pack before publishing', 'sourceChanged'],
    ["mods/a.jar!/assets/a/lang/en_us.json / item.a: the pack's source changed since translation; translate the current pack before exporting", 'sourceChanged'],
    ['The job or its source changed after publication was approved.', 'sourceChanged'],
    ['The Minecraft version has changed. Translate the updated pack before publishing.', 'versionChanged'],
    ['The Minecraft version has changed. Start a new translation for this pack version.', 'versionChanged'],
    ['no translated rows can be delivered: mods/a.jar!/data/a.json: not found', 'nothingToPublish'],
    ['no installable translations in this job', 'nothingToPublish'],
    ['Use a public pack name and version, not a local path.', 'localPathName'],
    ['The selected modpack does not have a usable name. Rename the job, then publish it.', 'unnamedPack'],
    ['moru.lock: disk full', 'diskFull'],
  ] as const;
  for (const locale of locales) {
    const text = publicationCopy(locale);
    for (const [raw, cause] of known) expect(publishRefusal(locale, raw)).toBe(text[cause]);
    for (const raw of [null, undefined, '', 'Moru may already have registered this pack.', 'upload failed: HTTP 500']) {
      expect(publishRefusal(locale, raw)).toBeNull();
    }
    expect(text.retryFailed).toContain('{count}');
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

test('a retry saves only passing answers and counts what left the failed state as translated', () => {
  const id = (key: string) => ({ file: 'assets/a/lang/en_us.json', key, source_digest: key });
  const change = (key: string, blocking: boolean) => ({
    id: id(key), before: null, after: '번역', revision: 0, baseline: null,
    issues: [{ code: 'length', message: 'Translation is much longer than source (ratio: 4.0x)', blocking }],
  });
  const preview = { job: null, changes: [change('warned', false), change('broken', true)], failures: [{ id: id('lost'), errors: ['timed out'] }] };
  expect(passingRows(preview)).toEqual([id('warned')]);

  const stats: Stats = {
    total_files: 1, total_entries: 10, translated_entries: 5, failed_entries: 4, tm_hits: 1, skipped_entries: 0,
    pending_entries: 0, usage: { calls: 3, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
    duration_seconds: 9, coverage_percent: 60, quality_score: 0.6,
  };
  expect(retriedStats(stats, 1)).toEqual({ ...stats, failed_entries: 1, translated_entries: 8 });
  expect(retriedStats(stats, 4)).toEqual(stats);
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
  expect(withheldNote('ko', null, currentCounts(rows, stats))).toBe('원문 유지 1줄');
});

test('a publication link reads as its site, not the raw address', () => {
  expect(siteHost('https://moru.gg/ko/pack/cm94ccced55953459f870012')).toBe('moru.gg');
  expect(siteHost('http://127.0.0.1:5193/ko/pack/x')).toBe('127.0.0.1:5193');
  expect(siteHost('not a url')).toBe('not a url');
});

test('mod packs read as uploading, then as counts with the answers that never came', () => {
  const receipt = { url: `${site}/ko/pack/p`, pack_id: 'p' };
  expect(modShareNote('ko', { ...receipt, sharing: true })).toBe('모드별 팩 올리는 중');
  expect(modShareNote('ko', { ...receipt, mods: { shared: 3, skipped: 1, failed: 0, unknown: 2 } }))
    .toBe('모드별 3개 · 건너뜀 1개 · 응답 없음 2개');
  expect(modShareNote('en', { ...receipt, mods: { shared: 0, skipped: 0, failed: 1 } })).toBe('Per mod 0 · skipped 0 · failed 1');
  expect(modShareNote('ko', receipt)).toBeNull();
});
