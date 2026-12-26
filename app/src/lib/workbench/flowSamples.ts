import type {
  ConnectView, Cost, DoneView, Flow, FollowUp, JobCard, LiveLine, Looked, NeedView, Offer, PackFacts, PackRow, PacksView, Payer,
  SignInView, StageView, StartView, Step, WorkView,
} from './flow';
import type { AiConnection, JobNeed, ScopeUnit } from './ipc';

// A `Flow` for every state a person can meet, to draw and test the screens without an AI, a pack or a network. The facts
// are made up; a real one comes from `flow.svelte.ts`.

const minute = 60_000;
const day = 24 * 60 * minute;
const now = Date.now();

const facts = (name: string, over: Partial<PackFacts> = {}): PackFacts => ({
  name, icon: null, version: '4.1.5', minecraft: '1.20.1', loader: 'Fabric', launcher: 'curseforge',
  path: `C:\\Users\\player\\curseforge\\minecraft\\Instances\\${name}`, map: false, ...over,
});
const hollow = facts('Hollow Era II: The Pale King');
const ruins = facts('The Lost Ruins of Eldoria', {
  version: null, minecraft: '1.21.4', loader: null, launcher: null, map: true,
  path: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\saves\\The Lost Ruins of Eldoria',
});
const frostspire = facts('Frostspire v1.2', {
  version: null, minecraft: '1.21.4', loader: null, launcher: null, map: true,
  path: 'C:\\Users\\player\\Downloads\\frostspire-v1.2.zip',
});
const summit = facts('Parkour Summit v1.7', {
  version: null, minecraft: '1.21.4', loader: null, launcher: null, map: true,
  path: 'C:\\Users\\player\\Downloads\\parkour-summit-v1.7.zip',
});

const ai = (provider: string, over: Partial<AiConnection> = {}): AiConnection => ({
  provider, kind: 'plan', state: 'ready', account: null, detail: null,
  models: { fast: `${provider}/fast`, strong: `${provider}/strong` }, ...over,
});
const claude = ai('claude-code', { account: 'player@example.com', models: { fast: 'claude-code/haiku', strong: 'claude-code/sonnet' } });
const off = (provider: string, state: AiConnection['state'], over: Partial<AiConnection> = {}) => ai(provider, { state, models: null, ...over });

const key: Payer = { kind: 'key', provider: 'openrouter', account: null };
const plan: Payer = { kind: 'plan', provider: 'claude-code', account: 'player@example.com' };
const free: Payer = { kind: 'free', provider: 'ollama', account: null };
const paid = (low: number, high: number): Cost => ({ payer: key, usd: [low, high], capUsd: high, share: null, unpriced: null });
const included = (low: number, high: number): Cost => ({ payer: plan, usd: null, capUsd: null, share: [low, high], unpriced: null });
const nothing: Cost = { payer: free, usd: null, capUsd: null, share: null, unpriced: null };

const card = (over: Partial<JobCard> = {}): JobCard => ({
  id: 'job-hollow', pack: hollow, target: 'ko_kr', status: 'running', progress: 0.42, lines: { done: 6058, total: 14431 },
  minutesLeft: [9, 14], resumesAt: null, need: null, waits: null, unseen: false, applied: false, shared: false, left: 0,
  changedAt: now - 4 * minute, ...over,
});
const finished = card({ status: 'done', progress: 1, minutesLeft: null, lines: { done: 14431, total: 14431 }, applied: true, shared: true });

const row = (id: string, pack: PackFacts, over: Partial<PackRow> = {}): PackRow => ({
  ...pack, id, launcher: pack.launcher ?? 'curseforge', playedAt: now - 3 * day, state: 'new', applied: false,
  shared: null, job: null, ...over,
});
const site = {
  pack_id: 'hollow-era-2', version: '1.0.0', modpack_version: '4.1.5', target: 'ko_kr', url: 'https://moru.gg/ko/pack/hollow-era-2',
  exact: true, lock: 'https://moru.gg/api/packs/hollow-era-2/lock', files: 312, downloads: 1842,
};
const mapShared = (lines: number, way?: 'pack' | 'copy' | null) => ({
  id: 'ruins-1', name: 'The Lost Ruins of Eldoria', version: '1.2', url: 'https://moru.gg/ko/map/the-lost-ruins', exact: lines === 664, lines,
  of: 664, author: 'Mira', downloads: 214, ...(way !== undefined ? { way } : {}),
});
const packs = [
  row('hollow', hollow, { state: 'shared', shared: site, playedAt: now - 2 * 60 * minute }),
  row('sky', facts('All the Sky 10', { version: '2.41', minecraft: '1.21.1', loader: 'NeoForge' }), {
    state: 'updated', playedAt: now - day,
  }),
  row('cobble', facts('Cobble Trails - Creature Adventure', { version: '1.6.2', minecraft: '1.21.1', launcher: 'modrinth' })),
  row('astral', facts('Create: Orbital', { version: '2.1.4', minecraft: '1.18.2', launcher: 'prism' }), {
    state: 'translated', applied: true, playedAt: now - 5 * day,
  }),
  row('valley', facts('Society: Sunny Valley', { version: '4.1.1', loader: 'Forge' }), { playedAt: now - 7 * day }),
  row('ages', facts('Deep Ages Modern', { version: '0.13.19', loader: 'Forge', launcher: 'prism' }), {
    state: 'open', job: card({ id: 'job-ages', status: 'needs', need: 'sign_in', minutesLeft: null }), playedAt: now - 14 * day,
  }),
];
const many = Array.from({ length: 142 }, (_, index): PackRow => {
  const pack = packs[index % packs.length]!;
  return index < packs.length ? pack : { ...pack, id: `${pack.id}-${index}`, name: `${pack.name} #${index}`, playedAt: now - (index + 2) * day };
});
const folders = (['curseforge', 'modrinth', 'prism', 'multimc'] as const).map(launcher => ({
  launcher, custom: false, problem: null, packs: packs.filter(pack => pack.launcher === launcher).length,
  path: launcher === 'multimc' ? null : `C:\\Users\\player\\${launcher}`,
}));
const library: PacksView = { loading: false, pinned: [], packs, launchers: folders, opening: null, problem: null };

const unit = (id: string, name: string, kind: ScopeUnit['files'][number]['kind'], path: string, lines: number, existing = 0): ScopeUnit => ({
  ids: [id], root: `mods/${id}.jar!/`, name, files: [{ path, kind, lines, existing }],
  existing: existing ? [{ from: 'shipped', lines: existing }] : [],
});
const units = [
  unit('ftbquests', 'FTB Quests', 'quests', 'config/ftbquests/quests/chapters/pale_king.snbt', 3912),
  unit('patchouli', 'Patchouli Books', 'books', 'data/hollow/patchouli_books/guide/en_us/entries/start.json', 4880, 640),
  unit('simplyblades', 'Simply Blades', 'language', 'assets/simplyblades/lang/en_us.json', 4686),
  unit('kubejs', 'KubeJS', 'scripts', 'kubejs/client_scripts/tooltips.js', 953),
  unit('library', 'Library API', 'language', 'assets/library/lang/en_us.json', 48),
];

const offer = (preset: Offer['preset'], minutes: Offer['minutes'], cost: Cost, slow: Offer['slow'] = null): Offer => ({
  preset, minutes, cost, slow,
  models: { translate: 'openrouter/fast', terms: 'openrouter/strong', review: 'openrouter/strong', merge: 'openrouter/strong' },
});
const start: StartView = {
  pack: hollow, source: 'en_us', target: 'ko_kr', lines: 14431, kept: 0, keptFrom: [], remembered: 0, existing: 688,
  kinds: [
    { kind: 'books', files: 1128, lines: 4880 }, { kind: 'language', files: 214, lines: 4686 },
    { kind: 'quests', files: 47, lines: 3912 }, { kind: 'scripts', files: 31, lines: 953 },
  ],
  unreadable: [], map: null, units, scope: { mods: ['library'] }, leftOut: { mods: 1, files: 1, lines: 48 },
  offers: [
    offer('quick', [4, 6], paid(0.09, 0.12), { minutes: [60, 180], cost: paid(0.05, 0.06) }),
    offer('balanced', [9, 14], paid(0.24, 0.31), { minutes: [60, 180], cost: paid(0.12, 0.16) }),
    offer('best', [18, 27], paid(0.82, 1.05), { minutes: [60, 180], cost: paid(0.41, 0.53) }),
  ],
  chosen: 'balanced', slow: false, apply: true, share: true, speech: 'auto', terms: 'auto', blocked: null, limitUsd: null, behind: null, problem: null,
};
const priced = (minutes: readonly Offer['minutes'][], costs: readonly Cost[]) =>
  (['quick', 'balanced', 'best'] as const).map((preset, index) => offer(preset, minutes[index]!, costs[index]!));

const stages = (done: number): StageView[] => {
  const all: Omit<StageView, 'state'>[] = [
    { id: 'brief', done: 1, total: 1 }, { id: 'terms', done: 428, total: 428 }, { id: 'translate', done: 6058, total: 14431 },
    { id: 'review', done: 61, total: 480 }, { id: 'redo', done: 0, total: 0 }, { id: 'place', done: 0, total: 1 }, { id: 'share', done: 0, total: 1 },
  ];
  return all.map((stage, index) => index < done ? { ...stage, done: stage.total, state: 'done' }
    : { ...stage, done: index === done ? stage.done : 0, state: index === done ? 'doing' : 'todo' });
};
const live: LiveLine[] = [
  { kind: 'fix', id: 6, file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quest.12.desc', category: 'terminology',
    source: 'Bring the Ember Core to the forge to awaken the ancient blade.', before: '잉걸불 핵을 대장간으로 가져와 고대 검을 깨우세요.',
    text: '잔불 코어를 대장간에 가져가 고대의 검을 깨우세요.', reason: '다른 곳에서 정한 이름과 맞췄어요' },
  { kind: 'fix', id: 5, file: 'mods/create.jar!/assets/create/lang/en_us.json', key: 'item.create.spring_mechanism', category: 'translation',
    source: 'Spring Mechanism', before: '봄 장치', text: '스프링 장치', reason: '기계 부품 문맥에 맞게 고쳤어요' },
  { kind: 'line', id: 4, file: 'mods/patchouli.jar!/data/hollow/patchouli_books/guide/en_us/entries/start.json', key: 'pages.0.text',
    source: 'Combine glyphs on an Arcane Table to craft new spells.', text: '비전 탁자에서 문양을 조합해 새 주문을 만들 수 있어요.' },
  { kind: 'line', id: 3, file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: 'item.watcher',
    source: 'Watcher Claymore', text: '감시자의 클레이모어' },
];
const work: WorkView = {
  job: card(), starting: false, stopping: null, stages: stages(2), at: 'translate',
  crew: { terms: 0, translate: 6, review: 2, redo: 0 }, atOnce: 15, slowed: null, linesPerMinute: 520,
  files: [
    { path: 'config/ftbquests/quests/chapters/pale_king.snbt', done: 214, total: 391 },
    { path: 'mods/patchouli.jar!/data/hollow/patchouli_books/guide/en_us/entries/start.json', done: 12, total: 88 },
    { path: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', done: 1844, total: 2510 },
  ],
  live, fixes: 48,
  brief: {
    about: '잿빛 항구와 고대 대장간을 배경으로 잃어버린 유물을 되찾는 다크 판타지 RPG 모드팩이에요.',
    voices: [{ who: '미라', how: '짧고 단호한 반말' }, { who: '안내서', how: '차분한 해요체' }],
  },
  terms: [
    { source: 'Ember Core', target: '잔불 코어', rows: 14 },
    { source: 'Pale King', target: '창백한 왕', rows: 9 },
    { source: 'Watcher Claymore', target: '감시자의 클레이모어', rows: 4 },
    { source: 'Arcane Table', target: '비전 탁자', rows: 11 },
  ],
  decided: 428, phase: null, finishing: null,
  reading: [
    { stage: 'brief', file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quests[0].subtitle', source: 'Mira waits under the broken crane before the tide comes in.' },
    { stage: 'brief', file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: 'item.watcher', source: 'Watcher Claymore' },
    { stage: 'brief', file: 'mods/patchouli.jar!/data/hollow/patchouli_books/guide/en_us/entries/start.json', key: 'pages.0.text', source: 'Glyphs can be combined on an Arcane Table to compose spells.' },
  ],
  cost: { ...paid(0.24, 0.31), spentUsd: 0.1 }, switched: {}, waiting: null, pausedBy: null, goesOn: true, need: null,
  rest: null, others: [], signIn: null, problem: null,
};
const idle = { crew: { terms: 0, translate: 0, review: 0, redo: 0 }, linesPerMinute: null, files: [] } as const;
const waiting = (why: 'limit' | 'network' | 'retry', at: number, sure: boolean, detail: string): Partial<WorkView> => ({
  ...idle, files: [], others, job: card({ status: 'waiting', waits: why, minutesLeft: null, resumesAt: at }),
  waiting: { why, at, sure, problem: { code: why, detail } },
});
const needs = (what: JobNeed, fix: NeedView['fix'], detail: string, cost: Cost | null = null): Partial<WorkView> => ({
  ...idle, files: [], job: card({ status: 'needs', need: what, minutesLeft: null }),
  need: { what, fix, problem: { code: what, detail } }, rest: cost && { lines: 8373, cost },
});
const others: WorkView['others'] = [
  { ai: claude, cost: { ...included(0.05, 0.06), share: null }, minutes: [6, 9] },
  { ai: ai('openrouter', { kind: 'key' }), cost: paid(0.14, 0.19), minutes: [5, 8] },
];

const followed = (over: Partial<FollowUp> = {}): FollowUp => ({ state: 'done', hold: null, at: null, problem: null, ...over });
const done: DoneView = {
  job: finished, place: followed(), takenOut: false, share: { ...followed(), url: site.url, anonymous: true },
  applied: { language: 'ko_kr', resourcePack: 'moru-ko_kr.zip', manualDatapack: false }, copy: null, files: [], behind: { place: false, share: false }, takenFrom: null, planUse: [],
  samples: [
    { file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quest.12.desc', kind: 'quests',
      source: 'Bring the Ember Core to the forge to awaken the ancient blade.', text: '잔불 코어를 대장간에 가져가 고대의 검을 깨우세요.', corrected: true },
    { file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: 'item.watcher', kind: 'language',
      source: 'Watcher Claymore', text: '감시자의 클레이모어', corrected: false },
    { file: 'mods/patchouli.jar!/data/hollow/patchouli_books/guide/en_us/entries/start.json', key: 'pages.0.text', kind: 'books',
      source: 'Combine glyphs on an Arcane Table to craft new spells.', text: '비전 탁자에서 문양을 조합해 새 주문을 만들 수 있어요.', corrected: false },
  ],
  quality: { lines: 14431, reviewed: 14431, corrected: 312, terms: 428, left: 0 }, left: [], older: false, unread: 0, review: null,
  retry: { cost: null, running: null, fixed: null, problem: null }, play: 'start', spentUsd: 0.27, payer: key, problem: null,
};
const leftOver = {
  quality: { lines: 14431, reviewed: 14389, corrected: 312, terms: 428, left: 42 },
  left: [
    { file: 'config/ftbquests/quests/chapters/bosses.snbt', lines: 28, reason: 'placeholder', kind: 'marks' as const,
      first: { file: 'config/ftbquests/quests/chapters/bosses.snbt', key: 'quest.4A.description.0', source_digest: 'a1' } },
    { file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', lines: 14, reason: 'length', kind: 'length' as const,
      first: { file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: 'item.simplyblades.moon_edge.tooltip', source_digest: 'b2' } },
  ],
  retry: { cost: paid(0.001, 0.01), running: null, fixed: null, problem: null },
};

type Views = Partial<Pick<Flow, 'connect' | 'packs' | 'check' | 'start' | 'work' | 'done' | 'past' | 'runsWithoutWindow' | 'dropping'>>;
const connected: ConnectView = { found: [claude], using: 'claude-code', signIn: null, trying: null };
const past = [card(), card({ id: 'job-sky', pack: packs[1]!, status: 'waiting', waits: 'limit', progress: 0.68, resumesAt: now + 40 * minute }),
  { ...finished, id: 'job-astral', pack: packs[3]!, changedAt: now - day },
  { ...finished, id: 'job-frostspire', pack: frostspire, way: 'pack' as const, applied: false, changedAt: now - 2 * day },
  { ...finished, id: 'job-ruins', pack: ruins, way: 'copy' as const, applied: false, changedAt: now - 3 * day },
  card({ id: 'job-ages', pack: packs[5]!, status: 'paused', progress: 0.24, changedAt: now - 5 * day })];

function sample(step: Step, views: Views): Flow {
  const quiet = () => {};
  const wait = async () => {};
  return {
    step, runsWithoutWindow: true, takesDrops: true, dropping: null, calls: 0, connect: connected, packs: library, check: null, start: null, work: null, done: null, past, ...views,
    chatRun: () => null, deleteJob: wait, translateRest: wait, translateFresh: wait, openPage: wait, findFolder: wait, sendFixes: wait,
    go: quiet, openJob: quiet, findAi: wait, useAi: wait, signIn: wait, cancelSignIn: quiet, saveKey: wait, later: quiet,
    pickPack: wait, pickFolder: wait, pickMap: wait, findPacks: wait, setLauncherFolder: wait,
    cancelCheck: quiet, checkAgain: wait, takeShared: wait, translateAnyway: quiet,
    setLanguages: quiet, choose: quiet, setSlow: quiet, setApply: quiet, setShare: quiet, setScope: wait, chooseMapPack: wait, clearMapPack: wait, setPicturesModel: wait, setTone: wait, begin: wait,
    pause: wait, resume: wait, cancel: wait, setGoesOn: wait, setAtOnce: wait, fix: wait, resumeWith: wait,
    place: wait, takeOut: wait, share: wait, name: wait, play: wait, openSite: wait, openFolder: wait, saveZip: async () => true, savePack: async () => true, expandToCopy: wait, readPictures: wait, retryLeft: wait, reviewAll: wait,
  };
}
const choosing = (found: ConnectView['found'], signIn: SignInView | null = null, over: Partial<ConnectView> = {}) =>
  sample('connect', { connect: { found, using: null, signIn, trying: null, ...over }, past: [] });
const none = [off('claude-code', 'not_installed'), off('openai-codex', 'signed_out'), off('ollama', 'offline', { kind: 'local' })];
const checked = (view: Looked & { pack: PackFacts }) => sample('check', { check: { ...view, source: 'en_us', target: 'ko_kr' } });
const started = (over: Partial<StartView>) => sample('start', { start: { ...start, ...over } });
const working = (over: Partial<WorkView>) => sample('work', { work: { ...work, ...over } });
const ended = (over: Partial<DoneView>) => sample('done', { done: { ...done, ...over } });

export const flowSamples = {
  '0-looking': choosing(null),
  '0-ready': choosing([claude, off('openai-codex', 'signed_out'), ai('ollama', { kind: 'local' })]),
  '0-organization': choosing([ai('claude-code', { kind: 'key', account: 'Example Studio' }), ...none.slice(1)]),
  '0-none': choosing(none),
  '0-local': choosing([ai('ollama', { kind: 'local' }), ...none.slice(0, 2)]),
  '0-browser': choosing(none, { provider: 'openai-codex', step: 'browser' }),
  '0-code': choosing(none, { provider: 'openai-codex', step: 'device', url: 'https://auth.openai.com/codex/device', code: 'KQ7M-4ZDP' }),
  '0-failed': choosing(none, { provider: 'openai-codex', step: 'failed', cause: 'timed-out', detail: 'No answer came back from the browser.' }),
  '0-plan-small': choosing(none, { provider: 'chatgpt', step: 'failed', cause: 'not-eligible', detail: 'This plan does not include it.' }),
  '0-cancelled': choosing(none, { provider: 'openai-codex', step: 'cancelled' }),
  '0-key-trying': choosing(none, null, { trying: { provider: 'openrouter', how: 'key', problem: null } }),
  '0-key-refused': choosing(none, null, { trying: { provider: 'openrouter', how: 'key', problem: { code: 'key-refused', detail: 'HTTP 401: No auth credentials found' } } }),

  '0-ai-stopped': choosing([ai('ollama', { kind: 'local' }), ...none.slice(0, 2)], null, {
    trying: { provider: 'ollama', how: 'pick', problem: { code: 'ai-unknown', detail: 'This AI lists no model for a translation.' } },
  }),

  '1-loading': sample('packs', { packs: { ...library, loading: true, packs: [] }, past: [] }),
  '1-home': sample('packs', { past: past.filter(job => job.id !== 'job-ruins') }),
  '1-manual': sample('packs', {
    packs: { ...library, packs: [], launchers: folders.map(f => ({ ...f, packs: 0, path: null })) },
    past: [
      { ...finished, id: 'job-manual-1', pack: facts('Ashfall Harbor', { launcher: null, version: '1.4.2' }), applied: true, shared: false, hold: 'name', changedAt: now - 12 * minute },
      { ...finished, id: 'job-ruins', pack: ruins, applied: false, shared: true, changedAt: now - 3 * day },
    ],
  }),
  '1-active-job': sample('packs', { packs: { ...library, pinned: [card(), { ...finished, id: 'job-sky', pack: packs[1]!, unseen: true }] } }),
  '1-drop': sample('packs', { dropping: 'over' }),
  '1-drop-opening': sample('packs', { dropping: 'opening', packs: { ...library, opening: 'drop' } }),
  '1-empty': sample('packs', { packs: { ...library, packs: [] }, past: [] }),
  '1-unreadable': sample('packs', { packs: {
    ...library, packs: packs.filter(pack => pack.launcher !== 'curseforge'),
    launchers: folders.map(folder => folder.launcher === 'curseforge'
      ? { ...folder, packs: 0, problem: { code: 'unreadable', detail: `Permission denied (os error 13): ${folder.path}` } } : folder),
  } }),
  '1-many': sample('packs', { packs: { ...library, packs: many } }),
  '1-edge': sample('packs', { packs: { ...library, packs: [
    row('long', facts('The Ultimate Industrial Automation & Magic Adventure Pack — Extended Community Edition v4.12.99-hotfix3',
      { version: '4.12.99-hotfix3', launcher: 'prism' })),
    ...packs,
  ] } }),

  '2-scanning': checked({ pack: hollow, state: 'checking', done: 264, total: 412, found: { language: 214, quests: 47, books: 1128, scripts: 31 } }),
  '2-found-morugg': checked({ pack: hollow, state: 'shared', shared: site, lines: 14431, taking: null, problem: null }),
  '2-found-on-site': checked({ pack: hollow, state: 'shared', shared: { ...site, lock: null }, lines: 14431, taking: null, problem: null }),
  '2-taking': checked({ pack: hollow, state: 'shared', shared: site, lines: 14431, taking: 'downloading', problem: null }),
  '2-languages': checked({ pack: hollow, state: 'languages' }),
  '2-fresh': checked({ pack: hollow, state: 'nothing', why: 'translated', lines: 14431, files: 412, job: finished, taken: false, problem: null,
    fresh: { lines: 40, cost: paid(0.004, 0.006) } }),
  '2-map-shared': checked({ pack: ruins, state: 'shared_map', shared: mapShared(664, 'copy'), taking: false, problem: null }),
  '2-map-shared-pack': checked({ pack: frostspire, state: 'shared_map', shared: { ...mapShared(871, 'pack'), name: 'Frostspire', of: 871, exact: true }, taking: false, problem: null }),
  '2-map-shared-part': checked({ pack: ruins, state: 'shared_map', shared: mapShared(580), taking: false, problem: null }),
  '2-map-taking': checked({ pack: ruins, state: 'shared_map', shared: mapShared(664, 'copy'), taking: true, problem: null }),
  '2-already-done': checked({ pack: hollow, state: 'nothing', why: 'translated', lines: 14431, files: 412, job: { ...finished, applied: false }, fresh: null, taken: false, problem: null }),
  '2-nothing': checked({ pack: hollow, state: 'nothing', why: 'empty', lines: 0, files: 412, job: null, fresh: null, taken: false, problem: null }),
  '2-failed': checked({ pack: hollow, state: 'failed', problem: { code: 'folder-gone', detail: 'No such file or directory (os error 2)' } }),

  '3-start': started({ pictures: 299 }),
  '3-start-remembered': started({ remembered: 3051, pictures: 299 }),
  '3-start-sub': started({ offers: priced([[4, 6], [9, 14], [18, 27]], [included(0.03, 0.04), included(0.08, 0.1), included(0.22, 0.28)]) }),
  '3-start-local': started({ offers: priced([[30, 45], [60, 90], [120, 180]], [nothing, nothing, nothing]) }),
  '3-start-unpriced': started({ offers: [offer('balanced', null, { ...paid(0, 0), usd: null, capUsd: null, unpriced: 'custom/my-model' })] }),
  '3-start-over-limit': started({ blocked: 'limit_unpriced', limitUsd: 5,
    offers: [offer('balanced', null, { ...paid(0, 0), usd: null, capUsd: null, unpriced: 'custom/my-model' })] }),
  '3-start-updated': started({ lines: 1840, kept: 92280, keptFrom: [{ kind: 'job', version: '2.40', rows: 92280 }] }),
  '3-start-zip': started({ pack: { ...packs[0]!, launcher: null, zip: { missingMods: 212 } }, apply: null, share: null }),
  '3-start-unreadable': started({ unreadable: ['mods/broken-lib-1.2.jar', 'kubejs/client_scripts/hud.js'] }),
  '3-start-map': started({
    pack: ruins, lines: 664, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 5, lines: 664 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.005, 0.008), paid(0.015, 0.02), paid(0.05, 0.07)]),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { functions: 312, signs: 184, item_names: 96, advancements: 48, book_pages: 24 },
      unreadable: { compressions: {}, damaged_chunks: 2, files: [] },
      left: [
        { text: 'elder_gate_key', reason: 'command', count: 3, place: 'world/functions#story/gate' },
        { text: 'boss_phase_2', reason: 'stored', count: 1, place: 'world/functions#story/boss' },
      ],
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-reader-suggest': started({
    pack: ruins, lines: 664, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 19, lines: 664 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.005, 0.008), paid(0.015, 0.02), paid(0.05, 0.07)])
      .map(item => item.preset === 'best'
        ? { ...item, models: { ...item.models, pictures: 'openai-codex/gpt-6-sol' }, betterReader: null }
        : { ...item, models: { ...item.models, pictures: 'openai-codex/gpt-6-luna' }, betterReader: 'openai-codex/gpt-6-sol' }),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { functions: 312, signs: 184, item_names: 96, advancements: 48, book_pages: 24 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-reader-best': started({
    pack: ruins, lines: 664, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 19, lines: 664 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.005, 0.008), paid(0.015, 0.02), paid(0.05, 0.07)])
      .map(item => ({ ...item, models: { ...item.models, pictures: 'openai-codex/gpt-6-sol' }, betterReader: null })),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { functions: 312, signs: 184, item_names: 96, advancements: 48, book_pages: 24 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-blind-suggest': started({
    pack: ruins, lines: 664, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 19, lines: 664 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    chosen: 'quick',
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.005, 0.008), paid(0.015, 0.02), paid(0.05, 0.07)])
      .map(item => item.preset === 'quick'
        ? { ...item, blind: true, betterReader: 'anthropic/claude-sonnet-5-5' }
        : { ...item, models: { ...item.models, pictures: 'anthropic/claude-sonnet-5-5' }, betterReader: null }),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { functions: 312, signs: 184, item_names: 96, advancements: 48, book_pages: 24 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-blind': started({
    pack: ruins, lines: 664, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 19, lines: 664 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    chosen: 'quick',
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.005, 0.008), paid(0.015, 0.02), paid(0.05, 0.07)])
      .map(offer => offer.preset === 'quick' ? { ...offer, blind: true } : offer),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { functions: 312, signs: 184, item_names: 96, advancements: 48, book_pages: 24 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-all-covered': started({
    pack: frostspire, lines: 871, existing: 0, pictures: 0, kinds: [{ kind: 'language', files: 1, lines: 871 }], units: [], scope: { way: 'pack' }, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 871, stays: {}, blocked: null },
      { way: 'copy', lines: 871, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [2, 3], [4, 6]], [paid(0.007, 0.01), paid(0.02, 0.03), paid(0.06, 0.09)]),
    map: {
      name: frostspire.name, release: '1.21.4', regions: 6, chunks: 2410,
      sources: { resources: 871 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack_rows: 871,
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-mixed': started({
    pack: frostspire, lines: 871, existing: 0, pictures: 0, kinds: [{ kind: 'language', files: 1, lines: 871 }, { kind: 'world', files: 3, lines: 37 }], units: [], scope: { way: 'pack' }, leftOut: { mods: 0, files: 3, lines: 37 },
    ways: [
      { way: 'pack', lines: 871, stays: { functions: 32, signs: 3, level: 1, resources: 1 }, blocked: null },
      { way: 'copy', lines: 908, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [2, 3], [4, 6]], [paid(0.007, 0.01), paid(0.02, 0.03), paid(0.06, 0.09)]),
    map: {
      name: frostspire.name, release: '1.21.4', regions: 6, chunks: 2410,
      sources: { resources: 872, functions: 32, signs: 3, level: 1 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack_rows: 871,
      pack: { name: 'resources.zip', chosen: false, fits: true },
    },
  }),
  '3-start-map-chosen-pack': started({
    pack: frostspire, lines: 871, existing: 0, pictures: 0, kinds: [{ kind: 'language', files: 1, lines: 871 }, { kind: 'world', files: 3, lines: 37 }], units: [], scope: { way: 'pack' }, leftOut: { mods: 0, files: 3, lines: 37 },
    ways: [
      { way: 'pack', lines: 871, stays: { functions: 32, signs: 3, level: 1, resources: 1 }, blocked: null },
      { way: 'copy', lines: 908, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [2, 3], [4, 6]], [paid(0.007, 0.01), paid(0.02, 0.03), paid(0.06, 0.09)]),
    map: {
      name: frostspire.name, release: '1.21.4', regions: 6, chunks: 2410,
      sources: { resources: 872, functions: 32, signs: 3, level: 1 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack_rows: 871,
      pack: { name: 'Frostspire-RP-1.2.zip', chosen: true, fits: true },
    },
  }),
  '3-start-map-pack-mismatch': started({
    pack: ruins, lines: 480, existing: 0, pictures: 11, kinds: [{ kind: 'language', files: 1, lines: 480 }, { kind: 'world', files: 4, lines: 184 }], units: [], scope: { way: 'pack' }, leftOut: { mods: 0, files: 4, lines: 184 },
    ways: [
      { way: 'pack', lines: 480, stays: { commands: 87, signs: 41, books: 12, pictures: 11 }, blocked: null },
      { way: 'copy', lines: 664, stays: {}, blocked: null },
    ],
    offers: priced([[1, 2], [1, 3], [3, 5]], [paid(0.004, 0.006), paid(0.011, 0.015), paid(0.036, 0.05)]),
    map: {
      name: ruins.name, release: '1.21.4', regions: 12, chunks: 8840,
      sources: { resources: 480, functions: 87, signs: 41, book_pages: 12 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [],
      pack_rows: 480,
      pack: { name: 'Eldoria-Pack-1.20.4.zip', chosen: true, fits: false },
    },
  }),
  '3-start-map-pack-empty': started({
    pack: summit, lines: 324, existing: 0, pictures: 11, kinds: [{ kind: 'world', files: 7, lines: 324 }], units: [], scope: {}, leftOut: { mods: 0, files: 0, lines: 0 },
    ways: [
      { way: 'pack', lines: 0, stays: { functions: 233, signs: 55, pictures: 31, names: 17, displays: 16, books: 3, commands: 2, level: 1 }, blocked: 'pack-empty' },
      { way: 'copy', lines: 324, stays: {}, blocked: null },
    ],
    offers: priced([[1, 1], [1, 2], [2, 4]], [paid(0.003, 0.005), paid(0.009, 0.013), paid(0.03, 0.04)]),
    map: {
      name: summit.name, release: '1.21.4', regions: 8, chunks: 3200,
      sources: { functions: 233, signs: 55, pictures: 31, entity_names: 17, text_displays: 16, book_pages: 3, command_blocks: 2, level: 1 },
      unreadable: { compressions: {}, damaged_chunks: 0, files: [] },
      left: [{ text: 'checkpoint_2', reason: 'command', count: 4, place: 'level.dat!/functions/level2#12' }],
      pack: null,
    },
  }),
  '3-all-left-out': started({ lines: 0, blocked: 'nothing', scope: { kinds: ['language', 'quests', 'books', 'scripts'] }, leftOut: { mods: 5, files: 1420, lines: 14479 } }),
  '3-no-ai': started({ offers: [], blocked: 'no_ai' }),
  '3-behind': started({ behind: card() }),

  '4-starting': working({ ...idle, files: [], starting: true, stages: stages(0), at: 'brief', live: [], fixes: 0, terms: [], job: card({ progress: null, lines: null, minutesLeft: null }) }),
  '4-pictures': working({
    ...idle, files: [], starting: false,
    stages: [{ id: 'pictures', state: 'doing', done: 4, total: 11 }, ...stages(0).map(s => ({ ...s, state: 'todo' as const, done: 0 }))],
    at: 'pictures', crew: { pictures: 3, terms: 0, translate: 0, review: 0, redo: 0 }, live: [], fixes: 0, brief: null, terms: [], reading: [],
    job: card({ id: 'job-ruins', pack: ruins, progress: 0.015, lines: null, minutesLeft: [2, 4] }),
  }),
  '4-pictures-unread': working({
    ...idle, files: [], starting: false,
    stages: [{ id: 'pictures', state: 'doing', done: 8, total: 11, unread: 2 }, ...stages(0).map(s => ({ ...s, state: 'todo' as const, done: 0 }))],
    at: 'pictures', crew: { pictures: 2, terms: 0, translate: 0, review: 0, redo: 0 }, live: [], fixes: 0, brief: null, terms: [], reading: [],
    job: card({ id: 'job-ruins', pack: ruins, progress: 0.03, lines: null, minutesLeft: [1, 3] }),
  }),
  '4-terms': working({
    ...idle, files: [], starting: false,
    stages: stages(1).map((s) => s.id === 'terms' ? { ...s, done: 214, total: 428 } : s),
    at: 'terms', crew: { terms: 2, translate: 0, review: 0, redo: 0 }, live: [], fixes: 0, job: card({ progress: 0.08, lines: null, minutesLeft: [8, 12] }),
  }),
  '4-working': working({}),
  '4-wait-slow': working({ slowed: { until: now + 45_000, atOnce: 2 }, crew: { terms: 0, translate: 2, review: 0, redo: 0 } }),
  '4-queued': working({ ...idle, files: [], live: [], fixes: 0, stages: stages(0), at: null, job: card({ status: 'queued', progress: null, lines: null, minutesLeft: null }) }),
  '4-wait-limit': working(waiting('limit', now + 3 * 60 * minute, true, 'The usage limit has been reached')),
  '4-wait-limit-unsure': working(waiting('limit', now + 15 * minute, false, 'The usage limit has been reached')),
  '4-wait-network': working(waiting('network', now + minute, false, 'error sending request: dns error')),
  '4-need-signin': working(needs('sign_in', 'sign_in', 'signin-expired: The sign-in is no longer renewed.')),
  '4-need-signin-waiting': working({ ...needs('sign_in', 'sign_in', 'signin-expired: The sign-in is no longer renewed.'),
    signIn: { provider: 'openai-codex', step: 'browser' } }),
  '4-need-signin-failed': working({ ...needs('sign_in', 'sign_in', 'signin-expired: The sign-in is no longer renewed.'),
    signIn: { provider: 'openai-codex', step: 'failed', cause: 'timed-out', detail: 'No answer came back from the browser.' } }),
  '4-need-credit': working({ ...needs('credit', 'top_up', 'HTTP 402: insufficient credits'), others }),
  '4-need-price': working(needs('approval', 'see_price', '', paid(0.12, 0.18))),
  '4-need-budget': working(needs('budget', 'resume', '', paid(0.12, 0.18))),
  '4-need-folder': working(needs('folder', 'find_folder', 'The pack folder is no longer there.')),
  '4-need-map-pack': working({
    ...needs('map_pack', 'find_pack', 'map-pack-gone: Frostspire-RP-1.2.zip is no longer there.'),
    job: card({ id: 'job-frostspire', pack: frostspire, way: 'pack', status: 'needs', need: 'map_pack', progress: 0.42, lines: { done: 366, total: 871 }, minutesLeft: null }),
    stages: stages(2).map(s => s.id === 'terms' ? { ...s, done: 38, total: 38 } : s.id === 'translate' ? { ...s, done: 366, total: 871 } : s.id === 'review' ? { ...s, total: 64 } : s),
    fixes: 6,
    live: [
      { kind: 'fix', id: 2, file: 'resources.zip!/assets/minecraft/lang/en_us.json', key: 'frostspire.i18n.map.30_attack_speed', category: 'terminology',
        source: '+30% Attack Speed', before: '+30% 공격 속도', text: '공격 속도 +30%', reason: '다른 능력치 표기와 맞췄어요' },
      { kind: 'line', id: 1, file: 'resources.zip!/assets/minecraft/lang/en_us.json', key: 'frostspire.i18n.mob.blue_ice_creeper',
        source: 'Blue Ice Creeper', text: '푸른얼음 크리퍼' },
    ],
    cost: { ...paid(0.02, 0.03), spentUsd: 0.01 },
  }),
  '4-need-disk': working(needs('disk', 'resume', 'No space left on device (os error 28)')),
  '4-need-version': working(needs('version', 'check_again', '')),
  '4-need-trouble': working(needs('trouble', 'resume', 'HTTP 500: internal error')),
  '4-paused': working({ ...idle, files: [], job: card({ status: 'paused', minutesLeft: null }) }),
  '4-paused-limit': working({ ...idle, files: [], pausedBy: 'limit', goesOn: false, job: card({ status: 'paused', minutesLeft: null }) }),
  '4-stopped': working({ ...idle, files: [], others, job: card({ status: 'stopped', minutesLeft: null }) }),
  '4-finishing': working({
    ...idle, files: [], stages: stages(5), at: 'place',
    finishing: { place: followed({ state: 'doing' }), share: { ...followed({ state: 'waiting' }), url: null }, copy: null,
      files: ['resourcepacks/moru-ko_kr.zip', 'config/ftbquests/quests/lang/ko_kr.snbt', 'kubejs/assets/kubejs/lang/ko_kr.json'] },
    job: card({ status: 'finishing', progress: 0.97, minutesLeft: [1, 1], lines: { done: 14431, total: 14431 } }),
  }),

  '5-done': ended({}),
  '5-done-running': ended({ place: followed({ state: 'waiting', hold: 'game' }), applied: null, job: { ...finished, applied: false } }),
  '5-done-unsure': ended({ place: followed({ state: 'waiting', hold: 'game_unsure' }), applied: null, job: { ...finished, applied: false } }),
  '5-done-folder': ended({ place: followed({ state: 'waiting', hold: 'folder' }), applied: null, job: { ...finished, applied: false } }),
  '5-done-corrected': ended({ behind: { place: true, share: true } }),
  '5-done-quick': ended({ quality: { lines: 14431, reviewed: 1204, corrected: 96, terms: 428, left: 0 }, unread: 13227, review: { rest: false, cost: paid(0.14, 0.2), problem: null } }),
  '5-done-cut-short': ended({ quality: { lines: 14431, reviewed: 12031, corrected: 296, terms: 428, left: 0 }, unread: 2400,
    review: { rest: true, cost: paid(0.03, 0.05), problem: null } }),
  '5-done-map': ended({
    job: { ...finished, pack: ruins, way: 'copy', applied: false }, applied: null, play: null,
    copy: { directory: `${ruins.name} (한국어)`, path: `${ruins.path} (한국어)`, zip: false, way: 'copy' },
    pictures: 8,
    share: { ...followed(), url: 'https://moru.gg/ko/map/the-lost-ruins', anonymous: true },
    quality: { lines: 664, reviewed: 664, corrected: 29, terms: 64, left: 0 },
    samples: [
      { file: 'level.dat!/signs/overworld', key: 'sign.gate.0', kind: 'world', source: 'North Gate — Enter at your own risk', text: '북쪽 성문 — 위험을 감수하고 들어가세요', corrected: false },
      { file: 'level.dat!/functions/eldoria', key: 'story.gate.say.2', kind: 'world', source: 'The ancient seal trembles as the gate opens.', text: '성문이 열리자 고대의 봉인이 떨리기 시작해요.', corrected: false },
    ],
  }),
  '5-done-pictures-unread': ended({
    job: { ...finished, pack: ruins, way: 'copy', applied: false }, applied: null, play: null,
    copy: { directory: `${ruins.name} (한국어)`, path: `${ruins.path} (한국어)`, zip: false, way: 'copy' },
    pictures: 8,
    picturesUnread: { count: 3, sees: true, cost: paid(0.08, 0.12), problem: null },
    share: { ...followed(), url: 'https://moru.gg/ko/map/the-lost-ruins', anonymous: true },
    quality: { lines: 664, reviewed: 664, corrected: 29, terms: 64, left: 0 },
    samples: [
      { file: 'level.dat!/signs/overworld', key: 'sign.gate.0', kind: 'world', source: 'North Gate — Enter at your own risk', text: '북쪽 성문 — 위험을 감수하고 들어가세요', corrected: false },
      { file: 'level.dat!/functions/eldoria', key: 'story.gate.say.2', kind: 'world', source: 'The ancient seal trembles as the gate opens.', text: '성문이 열리자 고대의 봉인이 떨리기 시작해요.', corrected: false },
    ],
  }),
  '5-done-pictures-blind': ended({
    job: { ...finished, pack: ruins, way: 'copy', applied: false }, applied: null, play: null,
    copy: { directory: `${ruins.name} (한국어)`, path: `${ruins.path} (한국어)`, zip: false, way: 'copy' },
    pictures: 0,
    picturesUnread: { count: 11, sees: false, cost: null, problem: null },
    share: { ...followed(), url: 'https://moru.gg/ko/map/the-lost-ruins', anonymous: true },
    quality: { lines: 664, reviewed: 664, corrected: 29, terms: 64, left: 0 },
    samples: [
      { file: 'level.dat!/signs/overworld', key: 'sign.gate.0', kind: 'world', source: 'North Gate — Enter at your own risk', text: '북쪽 성문 — 위험을 감수하고 들어가세요', corrected: false },
      { file: 'level.dat!/functions/eldoria', key: 'story.gate.say.2', kind: 'world', source: 'The ancient seal trembles as the gate opens.', text: '성문이 열리자 고대의 봉인이 떨리기 시작해요.', corrected: false },
    ],
  }),
  '5-done-map-way-pack': ended({
    job: { ...finished, id: 'job-frostspire', pack: frostspire, way: 'pack', applied: false }, applied: null, play: null,
    copy: { directory: 'Frostspire v1.2 (한국어 리소스팩).zip', path: 'C:\\Users\\player\\Downloads\\Frostspire v1.2 (한국어 리소스팩).zip', zip: true, way: 'pack' },
    share: { ...followed(), url: 'https://moru.gg/ko/map/frostspire', anonymous: true },
    quality: { lines: 871, reviewed: 871, corrected: 14, terms: 38, left: 0 },
    expandMap: {
      lines: 37,
      stays: { functions: 32, signs: 3, level: 1, resources: 1 },
      cost: paid(0.004, 0.006),
      problem: null,
    },
    samples: [
      { file: 'resources.zip!/assets/minecraft/lang/en_us.json', key: 'frostspire.i18n.map.30_attack_speed', kind: 'language', source: '+30% Attack Speed', text: '공격 속도 +30%', corrected: true },
      { file: 'resources.zip!/assets/minecraft/lang/en_us.json', key: 'frostspire.i18n.mob.blue_ice_creeper', kind: 'language', source: 'Blue Ice Creeper', text: '푸른얼음 크리퍼', corrected: false },
    ],
  }),
  '5-done-taken': ended({
    share: { ...followed({ state: 'off' }), url: site.url, anonymous: true }, takenFrom: site.url, quality: null, spentUsd: 0, payer: free,
  }),
  '5-done-partial': ended({ ...leftOver, job: { ...finished, left: 42 } }),
  '5-done-retrying': ended({ ...leftOver, retry: { ...leftOver.retry, running: { done: 12, total: 42 } } }),
  '5-done-offline': ended({ share: { ...followed({ state: 'waiting', hold: 'network', at: now + 4 * minute }), url: null, anonymous: true }, job: { ...finished, shared: false } }),
  '5-done-unnamed': ended({ share: { ...followed({ state: 'waiting', hold: 'name' }), url: null, anonymous: true }, job: { ...finished, shared: false } }),
  '5-done-not-in-game': ended({
    place: followed({ state: 'failed', problem: { code: 'apply', detail: 'options.txt could not be written' } }), applied: null, job: { ...finished, applied: false },
  }),
  '5-done-zip': ended({ place: followed({ state: 'off' }), applied: null, play: null,
    files: [{ name: 'Hollow Era II 한글패치 4.1.5.zip', to: 'resourcepacks' }, { name: 'Hollow Era II 한글패치 4.1.5 덮어쓰기.zip', to: 'pack' }],
    job: { ...finished, applied: false, pack: { ...finished.pack, launcher: null, zip: { missingMods: 0 } } } }),
  '5-done-taken-out': ended({ place: followed({ state: 'off' }), takenOut: true, applied: null, job: { ...finished, applied: false } }),
  '5-done-2.0': ended({ quality: null, older: true, review: { rest: false, cost: paid(0.14, 0.2), problem: null } }),
} satisfies Record<string, Flow>;
