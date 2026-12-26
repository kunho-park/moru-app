<script lang="ts">
  import { untrack } from 'svelte';
  import AppShell from './AppShell.svelte';
  import ChatDrawer from './ChatDrawer.svelte';
  import { ToolCard } from './chatTools.svelte';
  import DeleteJobModal from './DeleteJobModal.svelte';
  import type { ChatRun, Flow, JobCard } from './flow';
  import { flowSamples } from './flowSamples';
  import FlowSteps from './FlowSteps.svelte';
  import GameLookCard from './GameLookCard.svelte';
  import HistoryDrawer from './HistoryDrawer.svelte';
  import type { DesktopClient, Job, Locale, LookDraft, MapPicture, ReviewBatch, ReviewPreview, ReviewRow, ReviewTerm, RowId, Scope, Settings, SettingsPatch } from './ipc';
  import { MAP_PICTURES_FILE } from './scope';
  import ManualExportModal from './ManualExportModal.svelte';
  import Review from './Review.svelte';
  import { ReviewDesk } from './ReviewDesk.svelte';
  import { resolveSampleLook, sampleAllLookKinds, sampleMapSceneRows, sampleMapScenes } from './sampleLooks';
  import { sampleBannerPicture, sampleMenuPicture, samplePlaquePicture } from './samplePictures';
  import SettingsSurface, { type SettingsTab } from './SettingsSurface.svelte';
  import { WorkbenchState } from './state.svelte';
  import { ThemePreference } from './theme.svelte';
  import type { PageOverlay } from './TopBar.svelte';
  import { translationDefaults } from './translationDefaults';
  import WorkDetailView from './WorkDetailView.svelte';

  const params = new URLSearchParams(location.search);
  const sampleKeys = Object.keys(flowSamples) as (keyof typeof flowSamples)[];

  const extraIds = [
    '1-from-v20',
    '3-start-map-drop',
    '3-start-map-pictures-off',
    '3-start-pack-pictures-off',
    '4-working-review',
    '4-working-keep-open',
    '5-done-launcher',
    '5-done-other',
    '5-done-pack-pictures',
    '5-done-map-pack-full',
    '5-done-map-pack-partial',
    'drawer-chat',
    'drawer-chat-confirm',
    'drawer-chat-busy',
    'drawer-history',
    'modal-export',
    'modal-export-map',
    'modal-export-map-pack-full',
    'modal-export-map-pack-partial',
    'modal-delete',
    'view-settings',
    'view-review',
    'view-review-pack-pictures',
    'view-review-map',
    'view-review-focus-sign',
    'view-review-table-sign',
    'view-looks-all',
    'view-review-focus-picture',
    'view-review-map-pictures',
    'view-review-map-pictures-states',
    'view-workbench',
    'view-log',
  ] as const;

  const allIds = [...sampleKeys, ...extraIds] as const;

  const initialId = params.get('sample') || '1-home';
  const initialLang = (params.get('lang') as Locale) || 'ko';
  const initialTheme = params.get('theme') === 'light' ? 'light' : 'dark';
  const initialTab = (params.get('tab') as SettingsTab) || 'general';
  const showChrome = params.get('gallery') === '1' || params.get('chrome') === '1';
  const textScale = params.get('scale');
  const previewWin = params.get('win') === '1' ? true : params.get('win') === '0' ? false : undefined;
  const previewUpdate: import('./ipc').UpdateView | null = params.get('update') === '1'
    ? { phase: 'ready', version: '2.2.0', blocked: null, error: null }
    : params.get('update') === 'busy'
      ? { phase: 'ready', version: '2.2.0', blocked: 'translating', error: null }
      : null;

  let selectedId = $state<string>((allIds as readonly string[]).includes(initialId) ? initialId : '1-home');
  let locale = $state<Locale>(['ko', 'en', 'ja', 'zh-CN'].includes(initialLang) ? initialLang : 'ko');
  let presetChoice = $state<'quick' | 'balanced' | 'best' | null>(null);
  let slowChoice = $state<boolean | null>(null);
  let applyChoice = $state<boolean | null>(null);
  let shareChoice = $state<boolean | null>(null);
  let scopeChoice = $state<Scope | null>(null);
  let mapPackOverride = $state<import('./ipc').MapResourcePack | null | undefined>(undefined);
  let picturesModelOverride = $state<string | null>(null);
  let v20Dismissed = $state(false);
  let shell = $state<AppShell>();
  let overlayState = $state<PageOverlay | null>(null);
  let settingsTab = $state<SettingsTab>(initialTab);
  let chatState = $state<boolean | null>(null);
  let historyState = $state<boolean | null>(null);
  let deleteModal = $state<JobCard | null>(null);
  let exportModal = $state<boolean>(false);

  const theme = new ThemePreference();
  theme.set(initialTheme);

  const sampleSettings: Settings = {
    lead_model: 'anthropic/claude-sonnet-4-5',
    translate_model: 'openrouter/gemini-2.5-flash',
    review_model: 'anthropic/claude-sonnet-4-5',
    terms_model: 'anthropic/claude-sonnet-4-5',
    pictures_model: params.get('picmodel') ?? '',
    summarize_model: '',
    review_merge_model: '',
    fallbacks: { translate_model: ['openai/gpt-4.1-mini'] },
    presets: { '내 설정': { roles: { translate_model: 'openrouter/gemini-2.5-flash' }, fallbacks: {} } },
    model_efforts: { 'anthropic/claude-sonnet-4-5': 'medium' },
    approved_chat_models: ['anthropic/claude-sonnet-4-5'], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true,
    custom_server: '',
    compact_short_batches: true,
    translation: { ...translationDefaults, budget_usd: 1.5, skip_mods: ['jei', 'cloth-config'] },
    check_existing: true,
    auto_upload: true,
    share_mods: true,
    report_errors: true,
    report_untranslatable: true,
    propose_terms: true,
    ui_locale: initialLang,
  };

  // Sample review rows & terms for dev-only inspection without a backend.
  const sampleRows: ReviewRow[] = [
    {
      id: { file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quest.11.desc', source_digest: 'd11' },
      source_text: 'Find the ruined archway east of the camp.',
      translated_text: '야영지 동쪽의 무너진 석문 아치를 찾아보세요.',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quest.12.desc', source_digest: 'd12' },
      source_text: 'Bring the Ember Core to %s to awaken the Pale Blade.',
      translated_text: '잉걸불 핵을 가져가 창백한 검을 깨우세요.',
      status: 'failed', errors: ['placeholder {{ARG}} dropped (1x); it must appear exactly as in the source'], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: 'config/ftbquests/quests/chapters/pale_king.snbt', key: 'quest.13.desc', source_digest: 'd13' },
      source_text: 'The forge remembers every oath sworn beneath the ash.',
      translated_text: '대장간은 잿더미 아래에서 맺은 모든 맹세를 기억해요.',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: 'item.simplyblades.watcher_claymore', source_digest: 'd14' },
      source_text: 'Watcher Claymore',
      translated_text: 'Watcher Claymore',
      status: 'warning', errors: ["Left untranslated: 'Watcher Claymore'"], revision: 2, reviewed: false, changed: true,
    },
    {
      id: { file: 'mods/patchouli.jar!/data/hollow/patchouli_books/guide/en_us/entries/start.json', key: 'pages.0.text', source_digest: 'd15' },
      source_text: 'Glyphs can be combined on an Arcane Table to compose spells.',
      translated_text: '비전 탁자에서 문양을 조합해 주문을 만들 수 있어요.',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    ...Array.from({ length: 160 }, (_, idx): ReviewRow => ({
      id: { file: 'mods/simplyblades.jar!/assets/simplyblades/lang/en_us.json', key: `item.simplyblades.blade_${idx + 20}`, source_digest: `dx${idx}` },
      source_text: `Forged Relic Blade #${idx + 1}`,
      translated_text: `벼려낸 유물 검 #${idx + 1}`,
      status: idx % 17 === 0 ? 'warning' : 'passed',
      errors: idx % 17 === 0 ? ["Translated another way elsewhere: '유물 검'"] : [],
      revision: 1,
      reviewed: idx % 17 !== 0,
      changed: false,
    })),
  ];

  const sampleMapRows: ReviewRow[] = [
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-banner.0_text', source_digest: 'pb0' },
      source_text: 'LEVEL 1',
      translated_text: '레벨 1',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-banner.1_text', source_digest: 'pb1' },
      source_text: 'JUMP ACROSS',
      translated_text: '건너뛰세요',
      status: 'warning', errors: ["Much longer than its source: something is added"], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-plaque.0_text', source_digest: 'pp0' },
      source_text: 'NORTH GATE',
      translated_text: '북쪽 성문',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-plaque.1_text', source_digest: 'pp1' },
      source_text: 'CHECKPOINT',
      translated_text: '체크포인트',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'level.dat!/signs/overworld', key: 'sign.gate.0', source_digest: 'm1' },
      source_text: 'North Gate — Enter at your own risk',
      translated_text: '북쪽 성문 — 위험을 감수하고 들어가세요',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'level.dat!/functions/eldoria', key: 'story.gate.say.1', source_digest: 'm2' },
      source_text: '<2>Elder Guard: Bring <click:1>[Key]</click:1> to %1$s.',
      translated_text: '<2>장로 경비병: <click:1>[열쇠]</click:1>를 %1$s에게 가져오세요.',
      status: 'warning', errors: ['text is too long for a sign (4 lines of about 10 full-width or 15 Latin characters); shorten it'], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: 'level.dat!/functions/eldoria', key: 'story.gate.say.2', source_digest: 'm3' },
      source_text: 'The ancient seal trembles as the gate opens.',
      translated_text: '성문이 열리자 고대 봉인이 떨려요.',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
  ];

  // Picture rows demonstrating every required edge state (not drawn, untranslated, loading, gone, error, busy).
  const samplePictureStateRows: ReviewRow[] = [
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-left.0_text', source_digest: 'sl0' },
      source_text: 'LEVEL 1',
      translated_text: '레벨 1',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-left.1_text', source_digest: 'sl1' },
      source_text: 'JUMP ACROSS',
      translated_text: '건너뛰세요',
      status: 'passed', errors: [], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-untranslated.0_text', source_digest: 'su0' },
      source_text: 'NORTH GATE',
      translated_text: null,
      status: 'pending', errors: [], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-untranslated.1_text', source_digest: 'su1' },
      source_text: 'CHECKPOINT',
      translated_text: null,
      status: 'pending', errors: [], revision: 1, reviewed: false, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-loading.0_text', source_digest: 'sd0' },
      source_text: 'NORTH SUMMIT',
      translated_text: '북쪽 정상',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-gone.0_text', source_digest: 'sg0' },
      source_text: 'OLD POSTER',
      translated_text: '오래된 포스터',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-error.0_text', source_digest: 'se0' },
      source_text: 'CAUTION ICE',
      translated_text: '빙판 주의',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: MAP_PICTURES_FILE, key: 'pic-busy.0_text', source_digest: 'sb0' },
      source_text: 'FINISH LINE',
      translated_text: '결승선',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
  ];

  const liveMapRows = sampleMapRows.map(row => ({ ...row }));
  const liveStateRows = samplePictureStateRows.map(row => ({ ...row }));
  const liveSceneRows = sampleMapSceneRows.map(row => ({ ...row }));
  const samplePackPictureRows: ReviewRow[] = [
    {
      id: { file: 'config/fancymenu/assets/exit.png', key: 'pack-menu.0_text', source_digest: 'pm0' },
      source_text: 'HOLLOW ERA II',
      translated_text: '할로우 에라 II',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'config/fancymenu/assets/exit.png', key: 'pack-menu.1_text', source_digest: 'pm1' },
      source_text: 'START ADVENTURE',
      translated_text: '모험 시작하기',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'mods/create.jar!/assets/create/textures/gui/title.png', key: 'pack-create.0_text', source_digest: 'pc0' },
      source_text: 'LEVEL 1',
      translated_text: '레벨 1',
      status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
    },
    {
      id: { file: 'mods/create.jar!/assets/create/textures/gui/title.png', key: 'pack-create.1_text', source_digest: 'pc1' },
      source_text: 'JUMP ACROSS',
      translated_text: '건너뛰세요',
      status: 'warning', errors: ["Much longer than its source: something is added"], revision: 1, reviewed: false, changed: false,
    },
  ];
  const livePackPictureRows = samplePackPictureRows.map(row => ({ ...row }));

  const doneBannerPreview: MapPicture = sampleBannerPicture();
  const doneMenuPreview: MapPicture = sampleMenuPicture();

  const sampleTerms: ReviewTerm[] = [
    { source: 'Ember Core', target: '잔불 코어', key_scope: [] },
    { source: 'Pale Blade', target: '창백한 검', key_scope: [] },
    { source: 'Arcane Table', target: '비전 탁자', key_scope: [] },
    { source: 'Watcher Claymore', target: '감시자의 클레이모어', key_scope: [] },
  ];

  const sampleBatches: ReviewBatch[] = [
    { id: 1, rows: 14, undone: false },
    { id: 2, rows: 6, undone: false },
    { id: 3, rows: 2, undone: true },
  ];

  // Dev-only mock desktop client so Review Desk and Settings render cleanly without Tauri.
  const mockClient: DesktopClient = {
    kind: 'offline',
    async call(command, args, ..._listener) {
      if (command === 'review_rows') {
        const id = (args as { id?: string }).id;
        if (id === 'job-map' || id === 'job-map-pack-full' || id === 'job-map-pack-partial') return liveMapRows.map(r => ({ ...r })) as never;
        if (id === 'job-map-states') return liveStateRows.map(r => ({ ...r })) as never;
        if (id === 'job-map-scenes') return liveSceneRows.map(r => ({ ...r })) as never;
        if (id === 'job-hollow-pics') return [...livePackPictureRows.map(r => ({ ...r })), ...sampleRows.slice(0, 4)] as never;
        return sampleRows as never;
      }
      if (command === 'review_places') {
        const { id, files = [] } = args as { id?: string; files?: string[] };
        return {
          files: files.map(file => {
            if (file === 'config/fancymenu/assets/exit.png') return { name: null, kind: 'pictures' };
            if (file === 'mods/create.jar!/assets/create/textures/gui/title.png') return { name: 'Create', kind: 'pictures' };
            return { name: null, kind: file.startsWith('level.dat!/') ? 'world' : 'language' };
          }),
          scenes: id === 'job-map-scenes' ? sampleMapScenes : [],
        } as never;
      }
      if (command === 'review_edit') {
        const { id, edits } = args as { id: string; edits: { id: RowId; text: string }[] };
        const pool = id === 'job-map' ? liveMapRows : id === 'job-map-states' ? liveStateRows : id === 'job-map-scenes' ? liveSceneRows : id === 'job-hollow-pics' ? livePackPictureRows : sampleRows;
        return {
          job: id,
          changes: edits.map(({ id: rowId, text }) => {
            const current = pool.find(r => r.id.file === rowId.file && r.id.key === rowId.key);
            return { id: rowId, before: current?.translated_text ?? null, after: text, revision: current?.revision ?? 1, issues: [], baseline: null };
          }),
          failures: [],
        } as never;
      }
      if (command === 'review_commit') {
        const { id, preview } = args as { id: string; preview: ReviewPreview };
        const pool = id === 'job-map' ? liveMapRows : id === 'job-map-states' ? liveStateRows : id === 'job-map-scenes' ? liveSceneRows : id === 'job-hollow-pics' ? livePackPictureRows : sampleRows;
        for (const change of preview.changes) {
          const row = pool.find(r => r.id.file === change.id.file && r.id.key === change.id.key);
          if (row) {
            row.translated_text = change.after;
            row.revision += 1;
            row.reviewed = true;
            row.changed = true;
            row.status = 'passed';
            row.errors = [];
          }
        }
        return { id: sampleBatches.length + 1, rows: preview.changes.length, undone: false } as never;
      }
      if (command === 'map_look') {
        const { id, file, key, texts = [] } = args as { id: string; file: string; key: string; texts?: LookDraft[] };
        const pool = id === 'job-map-scenes' ? liveSceneRows : liveMapRows;
        return resolveSampleLook(file, key, texts, pool) as never;
      }
      if (command === 'export_map_pack') {
        return {
          directory: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\resourcepacks',
          path: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\resourcepacks\\Eldoria-ko.zip',
          translated: 871,
          of: 871,
          withheld: { rows: [], files: [] },
          open_error: null,
        } as never;
      }
      if (command === 'picture') {
        const { picture } = args as { id: string; picture: string };
        if (picture === 'pack-menu') {
          const r0 = livePackPictureRows.find(r => r.id.key === 'pack-menu.0_text')?.translated_text ?? '할로우 에라 II';
          const r1 = livePackPictureRows.find(r => r.id.key === 'pack-menu.1_text')?.translated_text ?? '모험 시작하기';
          return sampleMenuPicture(r0, r1) as never;
        }
        if (picture === 'pack-create') {
          const r0 = livePackPictureRows.find(r => r.id.key === 'pack-create.0_text')?.translated_text ?? '레벨 1';
          const r1 = livePackPictureRows.find(r => r.id.key === 'pack-create.1_text')?.translated_text ?? '건너뛰세요';
          return sampleBannerPicture(r0, r1) as never;
        }
        if (picture === 'pic-banner') {
          const r0 = liveMapRows.find(r => r.id.key === 'pic-banner.0_text')?.translated_text ?? '레벨 1';
          const r1 = liveMapRows.find(r => r.id.key === 'pic-banner.1_text')?.translated_text ?? '건너뛰세요';
          return sampleBannerPicture(r0, r1) as never;
        }
        if (picture === 'pic-plaque') {
          const r0 = liveMapRows.find(r => r.id.key === 'pic-plaque.0_text')?.translated_text ?? '북쪽 성문';
          const r1 = liveMapRows.find(r => r.id.key === 'pic-plaque.1_text')?.translated_text ?? '체크포인트';
          return samplePlaquePicture(r0, r1) as never;
        }
        if (picture === 'pic-left') {
          return sampleBannerPicture('레벨 1', '건너뛰세요', [
            ['pic-left.1_text', 'the letters of this text were not found in its picture'],
          ]) as never;
        }
        if (picture === 'pic-untranslated') return samplePlaquePicture(null, null) as never;
        if (picture === 'pic-loading') return new Promise(() => {}) as never;
        if (picture === 'pic-gone') throw new Error('picture-gone: The map has no such picture any more.');
        if (picture === 'pic-error') throw new Error('world-open: /saves/Eldoria/session.lock: permission denied');
        if (picture === 'pic-busy') throw new Error('Another operation is still using this job or session.');
        return doneBannerPreview as never;
      }
      if (command === 'review_batches') return sampleBatches as never;
      if (command === 'review_terms') return sampleTerms as never;
      if (command === 'model_connections') return { keys: ['openrouter', 'anthropic', 'openai'], chatgpt: [], codex: [], local: [['ollama', ['qwen3:8b']]] } as never;
      if (command === 'model_facts') return [
        { id: 'anthropic/claude-sonnet-4-5', name: 'Claude Sonnet 4.5', context_tokens: 200000, input_usd_per_m: 3, output_usd_per_m: 15, tool_calls: true, sees: true, efforts: ['low', 'medium', 'high'] },
        { id: 'openrouter/gemini-2.5-flash', name: 'Gemini 2.5 Flash', context_tokens: 1000000, input_usd_per_m: 0.15, output_usd_per_m: 0.6, tool_calls: true, sees: true },
        { id: 'openai/gpt-4.1-mini', name: 'GPT-4.1 Mini', context_tokens: 128000, input_usd_per_m: 0.4, output_usd_per_m: 1.6, tool_calls: true, sees: true },
        { id: 'openai-codex/gpt-6-sol', name: 'GPT-6 Sol', context_tokens: 256000, tool_calls: true, sees: true },
      ] as never;
      if (command === 'patch_settings') {
        const { patch } = args as { patch: SettingsPatch };
        const next = { ...wb.settings!, ...patch, translation: { ...wb.settings!.translation, ...patch.translation } };
        return next as never;
      }
      if (command === 'ai_connections') return [
        {
          provider: 'openrouter', kind: 'key', state: 'ready', account: null, detail: null,
          models: { fast: 'openrouter/gemini-2.5-flash', strong: 'openrouter/google/gemini-2.5-pro', pictures: 'openrouter/google/gemini-2.5-pro' },
        },
        {
          provider: 'openai-codex', kind: 'plan', state: 'ready', account: 'player@example.com', detail: 'Plus',
          models: { fast: 'openai-codex/gpt-6-luna', strong: 'openai-codex/gpt-6-sol', pictures: 'openai-codex/gpt-6-sol' },
        },
        {
          provider: 'anthropic', kind: 'key', state: 'ready', account: null, detail: null,
          models: { fast: 'anthropic/claude-haiku-5-5', strong: 'anthropic/claude-sonnet-5-5', pictures: 'anthropic/claude-sonnet-5-5' },
        },
      ] as never;
      if (command === 'chatgpt_account') return 'signed_out' as never;
      if (command === 'codex_account') return { state: 'connected', email: 'player@example.com', plan: 'Plus' } as never;
      if (command === 'model_catalog') return [
        { id: 'openrouter/gemini-2.5-flash', name: 'Gemini 2.5 Flash', context_tokens: 1000000, input_usd_per_m: 0.15, output_usd_per_m: 0.6, tool_calls: true, sees: true, recommended: ['translate_model'] },
        { id: 'openrouter/google/gemini-2.5-pro', name: 'Gemini 2.5 Pro', context_tokens: 1000000, input_usd_per_m: 1.25, output_usd_per_m: 10, tool_calls: true, sees: true, recommended: ['review_model'] },
        { id: 'openrouter/deepseek/deepseek-chat', name: 'DeepSeek Chat', context_tokens: 128000, input_usd_per_m: 0.27, output_usd_per_m: 1.1, tool_calls: true, sees: false },
        { id: 'openrouter/meta-llama/llama-3.3-70b', name: 'Llama 3.3 70B', context_tokens: 131072, input_usd_per_m: 0.12, output_usd_per_m: 0.3, tool_calls: true, sees: null },
      ] as never;
      return null as never;
    },
  };

  const wb = new WorkbenchState(mockClient);
  wb.connection = 'connected';
  wb.version = '2.1.0';
  wb.webOrigin = 'https://moru.gg';
  wb.settings = sampleSettings;
  wb.account = { name: 'player' };
  wb.launchers = {
    roots: [
      { launcher: 'curseforge', path: 'C:\\Users\\player\\curseforge', custom: false },
      { launcher: 'modrinth', path: 'C:\\Users\\player\\modrinth', custom: false },
      { launcher: 'prism', path: 'C:\\Users\\player\\prism', custom: true },
      { launcher: 'multimc', path: null, custom: false },
    ],
    instances: [],
  };

  const sampleJob: Job = {
    id: 'job-hollow',
    modpack: 'C:\\Users\\player\\curseforge\\Instances\\Hollow Era II',
    display_name: 'Hollow Era II: The Pale King',
    instance: { name: 'Hollow Era II: The Pale King', version: '4.1.5', minecraft_version: '1.20.1', loader: 'Fabric', icon: null },
    can_open_instance: true,
    export_directory: null,
    export_automatic: true,
    source: 'en_us',
    target: 'ko_kr',
    model: 'openrouter/gemini-2.5-flash',
    reasoning_effort: null,
    max_concurrent: 15,
    state: 'completed',
    pause: null,
    usage: { calls: 412, input: 1200000, output: 420000, cache_read: 0, cache_write: 0, cost: 0.27 },
    api_price_known: true,
    is_example: false,
    is_mock: false,
    auto_publish: true,
    publication: null,
    now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false,
    applied: true,
    created_ms: Date.now() - 3600_000,
    updated_ms: Date.now() - 60_000,
  };

  const sampleMapJob: Job = {
    ...sampleJob,
    id: 'job-map',
    display_name: 'The Lost Ruins of Eldoria',
    is_map: true,
    export_directory: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\saves\\The Lost Ruins of Eldoria (한국어)',
    export_automatic: false,
    after: {
      files: { state: 'off', hold: null, at_ms: null, error: null },
      place: { state: 'done', hold: null, at_ms: null, error: null },
      share: { state: 'done', hold: null, at_ms: null, error: null },
      copy: {
        directory: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\saves\\The Lost Ruins of Eldoria (한국어)',
        path: 'C:\\Users\\player\\AppData\\Roaming\\.minecraft\\saves\\The Lost Ruins of Eldoria (한국어)',
        zip: false,
        behind: false,
      },
      pictures: 8,
    },
    instance: { name: 'The Lost Ruins of Eldoria', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true },
  };
  const sampleMapPackFullJob: Job = {
    ...sampleMapJob,
    id: 'job-map-pack-full',
    quality: { rows: 871, read: 871, unread: 0, corrected: {}, redone: 0, names: 24, kept_source: 0 },
    after: { ...sampleMapJob.after!, pack_rows: 871 },
  };
  const sampleMapPackPartialJob: Job = {
    ...sampleMapJob,
    id: 'job-map-pack-partial',
    quality: { rows: 871, read: 871, unread: 0, corrected: {}, redone: 0, names: 24, kept_source: 0 },
    after: { ...sampleMapJob.after!, pack_rows: 620 },
  };
  wb.mapCopies.set(sampleMapJob.id, {
    directory: sampleMapJob.export_directory!,
    path: sampleMapJob.export_directory!,
    zip: false,
    translated: 664,
    pictures: 8,
    withheld: { rows: [], files: [] },
    left: [
      { text: 'elder_gate_key', reason: 'command', count: 3, place: 'level.dat!/functions/eldoria#story/gate' },
    ],
    open_error: null,
  });
  wb.mapCopies.set(sampleMapPackFullJob.id, { ...wb.mapCopies.get(sampleMapJob.id)!, translated: 871 });
  wb.mapCopies.set(sampleMapPackPartialJob.id, { ...wb.mapCopies.get(sampleMapJob.id)!, translated: 871 });

  const sampleMapStatesJob: Job = { ...sampleMapJob, id: 'job-map-states' };
  const sampleMapScenesJob: Job = { ...sampleMapJob, id: 'job-map-scenes' };
  const samplePackPicsJob: Job = { ...sampleJob, id: 'job-hollow-pics' };

  const packDesk = new ReviewDesk(mockClient, 'job-hollow');
  const packPicsDesk = new ReviewDesk(mockClient, 'job-hollow-pics');
  const mapDesk = new ReviewDesk(mockClient, 'job-map');
  const mapStatesDesk = new ReviewDesk(mockClient, 'job-map-states');
  const mapScenesDesk = new ReviewDesk(mockClient, 'job-map-scenes');
  void packDesk.ensureLoaded().then(() => {
    packDesk.filters.clear();
    if (sampleRows[1]) packDesk.edit(sampleRows[1]);
  });
  void packPicsDesk.ensureLoaded().then(() => {
    packPicsDesk.filters.clear();
  });
  void mapDesk.ensureLoaded().then(() => {
    mapDesk.filters.clear();
    if (liveMapRows[1]) mapDesk.edit(liveMapRows[1]);
  });
  void mapStatesDesk.ensureLoaded().then(() => {
    mapStatesDesk.filters.clear();
  });
  void mapScenesDesk.ensureLoaded().then(() => {
    mapScenesDesk.filters.clear();
    if (liveSceneRows[0]) mapScenesDesk.edit(liveSceneRows[0]);
  });

  $effect(() => {
    wb.locale = locale;
    if (textScale === '200') {
      document.documentElement.dataset.textScale = '200';
      document.documentElement.style.fontSize = '30px';
    } else {
      delete document.documentElement.dataset.textScale;
      document.documentElement.style.fontSize = '';
    }
  });

  function switchSample(id: string) {
    selectedId = id;
    presetChoice = null;
    slowChoice = null;
    applyChoice = null;
    shareChoice = null;
    scopeChoice = null;
    mapPackOverride = undefined;
    picturesModelOverride = null;
    overlayState = null;
    chatState = null;
    historyState = null;
    deleteModal = null;
    exportModal = false;
  }

  function resolveFlow(id: string): Flow {
    let base: Flow;
    if (Object.hasOwn(flowSamples, id)) {
      base = flowSamples[id as keyof typeof flowSamples];
    } else if (id === '3-start-map-drop') {
      base = { ...flowSamples['3-start-map-pack-empty'], dropping: 'over' };
    } else if (id === '3-start-map-pictures-off') {
      const m = flowSamples['3-start-map'];
      base = { ...m, start: m.start ? { ...m.start, scope: { kinds: ['pictures'] } } : null };
    } else if (id === '3-start-pack-pictures-off') {
      const p = flowSamples['3-start'];
      base = { ...p, start: p.start ? { ...p.start, scope: { kinds: ['pictures'] } } : null };
    } else if (id === '5-done-pack-pictures') {
      const d = flowSamples['5-done'];
      base = { ...d, done: d.done ? { ...d.done, pictures: 4, picture: doneMenuPreview } : null };
    } else if (id === '5-done-map-pack-full') {
      const d = flowSamples['5-done-map'];
      base = {
        ...d,
        done: d.done ? {
          ...d.done,
          quality: { lines: 871, reviewed: 871, corrected: 18, terms: 42, left: 0 },
          packOnly: { covered: 871, total: 871, full: true },
        } : null,
      };
    } else if (id === '5-done-map-pack-partial') {
      const d = flowSamples['5-done-map'];
      base = {
        ...d,
        done: d.done ? {
          ...d.done,
          quality: { lines: 871, reviewed: 871, corrected: 18, terms: 42, left: 0 },
          packOnly: { covered: 620, total: 871, full: false },
        } : null,
      };
    } else if (id === '4-working-keep-open') {
      base = { ...flowSamples['4-working'], runsWithoutWindow: false };
    } else if (id === '4-working-review') {
      const w = flowSamples['4-working'];
      base = {
        ...w,
        work: w.work ? {
          ...w.work,
          at: 'review',
          job: { ...w.work.job, progress: 0.74, lines: { done: 14431, total: 14431 }, minutesLeft: [3, 5] },
          stages: w.work.stages.map((s) => s.id === 'translate'
            ? { ...s, state: 'done', done: s.total }
            : s.id === 'review' ? { ...s, state: 'doing', done: 260, total: 480 } : s),
          crew: { terms: 0, translate: 0, review: 4, redo: 1 },
        } : null,
      };
    } else if (id === '5-done-launcher') {
      const d = flowSamples['5-done'];
      base = { ...d, done: d.done ? { ...d.done, play: 'open' } : null };
    } else if (id === '5-done-other') {
      const d = flowSamples['5-done'];
      base = { ...d, done: d.done ? { ...d.done, play: null } : null };
    } else if (id === 'view-workbench' || id === 'view-log') {
      base = flowSamples['4-working'];
    } else if (id.startsWith('view-review') || id === 'view-looks-all' || id.startsWith('modal-export')) {
      base = id.startsWith('modal-export-map') || id.startsWith('view-review-map') || id.startsWith('view-review-focus-') || id === 'view-review-table-sign' || id === 'view-looks-all'
        ? flowSamples['5-done-map']
        : flowSamples['5-done'];
    } else if (id === 'drawer-history') {
      base = { ...flowSamples['1-home'], past: flowSamples['5-done'].past };
    } else {
      base = flowSamples['1-home'];
    }

    const work = base.work && locale === 'en' ? {
      ...base.work,
      brief: base.work.brief ? {
        about: 'A dark-fantasy RPG modpack set in an ash-bound harbor and ancient forge.',
        voices: [{ who: 'Mira', how: 'Terse and direct' }, { who: 'Guidebook', how: 'Calm, helpful tone' }],
      } : null,
      live: base.work.live.map((line) => line.kind === 'fix' && line.reason
        ? {
            ...line,
            reason: line.category === 'terminology' ? 'Matched the pack glossary' : 'Fixed for mechanical context',
          }
        : line),
    } : base.work;

    const doneBase = base.done && (base.done.pictures ?? 0) > 0 && !base.done.picture
      ? { ...base.done, picture: doneBannerPreview }
      : base.done;
    const done = doneBase && locale === 'en' && doneBase.copy ? {
      ...doneBase,
      copy: {
        ...doneBase.copy,
        directory: doneBase.copy.directory.replace('(한국어 리소스팩)', '(Korean resource pack)').replace('(한국어)', '(Korean)'),
      },
    } : doneBase;

    const activeScope = scopeChoice ?? base.start?.scope;
    const selectedWay = base.start?.ways?.find((item) => item.way === (activeScope?.way === 'pack' ? 'pack' : 'copy'));
    const wayLines = selectedWay ? selectedWay.lines : base.start?.lines ?? 0;
    const baseLines = base.start?.lines || 1;
    const wayScale = selectedWay && base.start && base.start.lines > 0 ? wayLines / baseLines : 1;
    const scaledOffers = base.start?.offers && wayScale !== 1
      ? base.start.offers.map((item) => ({
          ...item,
          cost: {
            ...item.cost,
            usd: item.cost.usd ? [Math.max(0.001, item.cost.usd[0] * wayScale), Math.max(0.002, item.cost.usd[1] * wayScale)] as [number, number] : null,
            capUsd: item.cost.capUsd != null ? Math.max(0.002, item.cost.capUsd * wayScale) : null,
          },
        }))
      : base.start?.offers ?? null;

    const baseOffers = scaledOffers && picturesModelOverride
      ? scaledOffers.map((item) => ({
          ...item,
          models: { ...item.models, pictures: picturesModelOverride! },
          blind: false,
          betterReader: null,
        }))
      : scaledOffers;

    const start = base.start ? {
      ...base.start,
      map: base.start.map && mapPackOverride !== undefined ? { ...base.start.map, pack: mapPackOverride } : base.start.map,
      lines: selectedWay ? wayLines : base.start.lines,
      offers: baseOffers,
      scope: activeScope ?? base.start.scope,
      chosen: presetChoice ?? base.start.chosen,
      slow: slowChoice ?? base.start.slow,
      apply: applyChoice ?? base.start.apply,
      share: base.start.share === null ? null : (shareChoice ?? base.start.share),
    } : null;

    return {
      ...base,
      start,
      work,
      done,
      go(step) { switchSample(step === 'connect' ? '0-ready' : '1-home'); },
      chatRun: () => chatSample?.run ?? null,
      openJob(jobId) { switchSample(jobId === 'job-hollow' ? '4-working' : '5-done'); },
      async useAi() { switchSample('1-home'); },
      later() { switchSample('1-home'); },
      async pickPack(packId) {
        if (packId === 'hollow') switchSample('2-found-morugg');
        else if (packId === 'sky') switchSample('3-start-updated');
        else switchSample('3-start');
      },
      async pickFolder() { switchSample('3-start'); },
      async pickMap() { switchSample('3-start-map'); },
      async takeShared() { switchSample('5-done'); },
      translateAnyway() { switchSample('3-start'); },
      choose(preset) { presetChoice = preset; },
      setSlow(on) { slowChoice = on; },
      setApply(on) { applyChoice = on; },
      setShare(on) { shareChoice = on; },
      async setScope(scope) { scopeChoice = scope; },
      async chooseMapPack(zip) { mapPackOverride = { name: zip ? 'Custom-Map-Pack.zip' : 'Custom-Map-Pack', chosen: true, fits: true }; },
      async clearMapPack() { mapPackOverride = null; },
      async setPicturesModel(model) { picturesModelOverride = model; },
      async begin() { switchSample('4-working'); },
      async pause() { switchSample('4-paused'); },
      async resume() { switchSample('4-working'); },
      async cancel() { switchSample('1-home'); },
      async play() { shell?.showToast(base.done?.play === 'start' ? '게임 실행 요청됨' : '런처 열기 요청됨'); },
      async place() { switchSample('5-done'); },
      async takeOut() { switchSample('5-done-taken-out'); },
      async share() { switchSample('5-done'); },
      async name() { switchSample('5-done'); },
      async retryLeft() { switchSample('5-done-retrying'); },
      async sendFixes() { switchSample('5-done'); },
      async findFolder() { switchSample('5-done'); },
      async translateFresh() { switchSample('4-working'); },
      async reviewAll() { switchSample('4-working-review'); },
      async expandToCopy() { switchSample('4-working'); },
      async readPictures() { switchSample('4-pictures'); },
      async savePack() { shell?.showToast('리소스팩을 저장했어요'); return true; },
    };
  }

  let flow = $derived(resolveFlow(selectedId));
  let defaultOverlay = $derived<PageOverlay>(
    selectedId === 'view-settings' ? 'settings'
      : selectedId.startsWith('view-review') || selectedId === 'view-looks-all' ? 'review'
      : selectedId === 'view-workbench' || selectedId === 'view-log' ? 'detail'
      : 'none'
  );
  let overlay = $derived(overlayState ?? defaultOverlay);
  let chatOpen = $derived(chatState ?? selectedId.startsWith('drawer-chat'));
  let historyOpen = $derived(historyState ?? selectedId === 'drawer-history');
  let chatSample = $derived.by((): { user: string; reply: string; run: ChatRun } | null => {
    const runningJob = flowSamples['4-working'].work!.job;
    if (selectedId === 'drawer-chat') {
      return {
        user: 'Hollow Era II 번역해 줘',
        reply: '예산 상한 안이라 바로 번역을 시작했어요.',
        run: { state: 'running', job: runningJob },
      };
    }
    if (selectedId === 'drawer-chat-confirm') {
      return {
        user: 'All the Sky 10 최고 품질로 번역해 줘',
        reply: '정해 둔 예산 상한을 넘어서 먼저 비용을 확인해 주세요.',
        run: {
          state: 'price',
          pack: flowSamples['1-home'].packs.packs[1]!,
          lines: 48200,
          preset: 'best',
          minutes: [35, 50],
          cost: { payer: { kind: 'key', provider: 'openrouter', account: null }, usd: [2.8, 3.8], capUsd: 3.8, share: null, unpriced: null },
        },
      };
    }
    if (selectedId === 'drawer-chat-busy') {
      return {
        user: 'Create: Orbital도 지금 번역해 줘',
        reply: '지금 다른 번역이 돌고 있어서 동시에 시작하지 않았어요.',
        run: { state: 'refused', why: 'running', job: runningJob },
      };
    }
    return null;
  });

  // The chat draws what is in the thread, here as in the app.
  $effect(() => {
    const said = chatSample;
    untrack(() => {
      wb.thread.entries = [];
      if (!said) return;
      const card = new ToolCard('start_translation', {});
      card.run = { price: true };
      wb.thread.text('user', said.user);
      wb.thread.text('assistant', said.reply);
      wb.thread.tool(card);
    });
  });

  let activeDelete = $derived(deleteModal ?? (selectedId === 'modal-delete' ? flow.past[2] ?? flow.past[0] ?? null : null));
  let activeExport = $derived(exportModal || selectedId.startsWith('modal-export'));
  let exportModalJob = $derived(
    selectedId === 'modal-export-map-pack-full' ? sampleMapPackFullJob
      : selectedId === 'modal-export-map-pack-partial' ? sampleMapPackPartialJob
      : selectedId === 'modal-export-map' ? sampleMapJob
      : sampleJob
  );
</script>

{#if showChrome}
  <div class="gallery-bar">
    <strong>moru 2.1 gallery</strong>
    <select aria-label="Sample state" value={selectedId} onchange={(e) => switchSample(e.currentTarget.value)}>
      {#each allIds as id (id)}
        <option value={id}>{id}</option>
      {/each}
    </select>
    <select aria-label="Language" bind:value={locale}>
      <option value="ko">한국어</option>
      <option value="en">English</option>
      <option value="ja">日本語</option>
      <option value="zh-CN">简体中文</option>
    </select>
    <button type="button" class="control" onclick={() => theme.set(theme.resolved === 'dark' ? 'light' : 'dark')}>
      {theme.resolved === 'dark' ? 'Light' : 'Dark'}
    </button>
  </div>
{/if}

<AppShell
  bind:this={shell}
  {flow}
  {wb}
  {locale}
  {theme}
  {overlay}
  {chatOpen}
  {historyOpen}
  {previewUpdate}
  {previewWin}
  onOverlayChange={(next) => (overlayState = next)}
  onChatToggle={(open) => (chatState = open)}
  onHistoryToggle={(open) => (historyState = open)}
>
  {#snippet stepContent()}
    <FlowSteps
      {flow}
      {locale}
      showV20Notice={selectedId === '1-from-v20' && !v20Dismissed}
      onDismissV20={() => (v20Dismissed = true)}
      onInspect={() => (overlayState = 'detail')}
      onOpenReview={() => (overlayState = 'review')}
      onOpenExport={() => (exportModal = true)}
      onOpenAiSettings={() => { settingsTab = 'ai'; overlayState = 'settings'; }}
      onToast={(msg) => shell?.showToast(msg)}
    />
  {/snippet}

  {#snippet overlayContent(active)}
    {#if active === 'settings'}
      <SettingsSurface
        {wb}
        {theme}
        initialTab={settingsTab}
        settingsOverride={wb.settings}
        onOpenExport={() => (exportModal = true)}
        onOpenSetup={() => switchSample('0-ready')}
      />
    {:else if active === 'review'}
      {#if selectedId === 'view-looks-all'}
        <section class="looks-wall stage-enter" aria-label="In-game looks">
          <h1 class="hero-title-sm">In-game looks</h1>
          <div class="looks-grid">
            {#each sampleAllLookKinds as item (item.id)}
              <GameLookCard look={item.look} {locale} maxHeight={460} />
            {/each}
          </div>
        </section>
      {:else if selectedId === 'view-review-pack-pictures'}
        {#key selectedId}
          <Review
            {wb}
            job={samplePackPicsJob}
            deskOverride={packPicsDesk}
            initialTab="pictures"
          />
        {/key}
      {:else if selectedId === 'view-review-map-pictures' || selectedId === 'view-review-map-pictures-states'}
        {#key selectedId}
          <Review
            {wb}
            job={selectedId === 'view-review-map-pictures-states' ? sampleMapStatesJob : sampleMapJob}
            deskOverride={selectedId === 'view-review-map-pictures-states' ? mapStatesDesk : mapDesk}
            initialTab="pictures"
          />
        {/key}
      {:else if selectedId === 'view-review-focus-picture'}
        {#key selectedId}
          <Review
            {wb}
            job={sampleMapJob}
            deskOverride={mapDesk}
            initialTab="lines"
          />
        {/key}
      {:else if selectedId === 'view-review-focus-sign' || selectedId === 'view-review-table-sign'}
        {#key selectedId}
          <Review
            {wb}
            job={sampleMapScenesJob}
            deskOverride={mapScenesDesk}
            initialTab={selectedId === 'view-review-table-sign' ? 'table' : 'lines'}
          />
        {/key}
      {:else}
        {#key selectedId}
          <Review
            {wb}
            job={selectedId === 'view-review-map' ? sampleMapScenesJob : sampleJob}
            deskOverride={selectedId === 'view-review-map' ? mapScenesDesk : packDesk}
            initialTab={selectedId === 'view-review-map' ? 'map' : 'lines'}
          />
        {/key}
      {/if}
    {:else if active === 'detail'}
      <WorkDetailView
        {flow}
        {wb}
        {locale}
        initialTab={selectedId === 'view-log' ? 'log' : 'lanes'}
        onToast={(msg) => shell?.showToast(msg)}
      />
    {/if}
  {/snippet}

  {#snippet drawerContent(which)}
    {#if which === 'chat'}
      <ChatDrawer {flow} {wb} {locale} onClose={() => (chatState = false)} onOpenJob={(id) => flow.openJob(id)} />
    {:else}
      <HistoryDrawer {flow} {locale} onClose={() => (historyState = false)} onOpenJob={(id) => flow.openJob(id)} onRequestDelete={(job) => (deleteModal = job)} />
    {/if}
  {/snippet}

  {#snippet modalContent()}
    {#if activeDelete}
      <DeleteJobModal job={activeDelete} {locale} onConfirm={() => { deleteModal = null; if (selectedId === 'modal-delete') switchSample('1-home'); shell?.showToast('작업을 삭제했어요'); }}
        onCancel={() => { deleteModal = null; if (selectedId === 'modal-delete') switchSample('1-home'); }} />
    {/if}
    {#if activeExport}
      <ManualExportModal {wb} job={exportModalJob} {locale}
        onClose={() => { exportModal = false; if (selectedId.startsWith('modal-export')) switchSample('5-done'); }} />
    {/if}
  {/snippet}
</AppShell>

<style>
  .gallery-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    padding: 8px 16px;
    background: var(--bg-deep);
    border-bottom: 1px solid var(--line);
    font-size: var(--fs-xs);
  }
  .gallery-bar select {
    min-height: 36px;
    padding: 4px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--fg);
  }
  .looks-wall { display: flex; flex-direction: column; gap: 16px; width: 100%; }
  .looks-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(430px, 1fr)); gap: 14px; align-items: start; }
</style>
