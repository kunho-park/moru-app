import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { errorDetail, rowKey, type DesktopClient, type ReviewBatch, type ReviewChange, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
import { blocked, shownText } from './reviewText';
import { nameGroups } from './reviewNames';

export type Category = 'format' | 'terminology' | 'style' | 'translation';
export type Term = { source: string; target: string; key_scope: string[] };
export type ReviewTool = 'replace' | 'term' | 'retranslate' | 'unify';
type AIResult = { model: string; preview: ReviewPreview; findings: {id: RowId; category: Category; changed: boolean}[] };
type Filter = 'failed' | 'warning' | 'edited';
/** `control` arrives once the native side can stop the run; `done` with the first progress event. */
type Retranslating = { rows: number; done: number | null; started: number; control: string | null; stopping: boolean };
/** moru-translate's AI_REVIEW_MAX_ROWS. */
export const aiPageSize = 24;
// The native limit is 32 KiB for the whole prompt: leave room for the
// instructions, the matching glossary terms and each row's JSON framing.
const aiBytes = 28 * 1024, aiRowFraming = 400;
// Each answer repeats the whole corrected row and the reply stops at 4,096 tokens.
// Two bytes a token is a generous guess for Korean and English, so long quest
// texts get a smaller batch rather than a cut-off reply.
const aiReplyTokens = 3_500, aiAnswerFraming = 24;
// review_actions.rs packs a queue with the same budgets to count and price it.
const tooLarge = 'The selected review text is too large for one request';
/** A declined native approval is the person's choice, not an error. */
const declined = 'Cancelled by the user.';
const encoder = new TextEncoder();
const flagged = (row: ReviewRow) => row.status === 'failed' || row.status === 'warning';

/** One instance per settled job. An outstanding native reply can update only its original desk. */
export class ReviewDesk {
  constructor(readonly client: DesktopClient, readonly id: string) {}
  rows = $state.raw<ReviewRow[]>([]);
  byKey = $derived(new Map(this.rows.map(r => [rowKey(r.id), r])));
  batches = $state.raw<ReviewBatch[]>([]);
  receipt = $state.raw<ReviewBatch | null>(null);
  loaded = $state(false);
  busy = $state<'load' | 'preview' | 'retranslate' | 'save' | 'ai' | null>(null);
  problem = $state<string | null>(null);
  selection = new SvelteMap<string, ReviewRow>();
  filters = new SvelteSet<Filter>();
  draft = $state.raw<ReviewPreview | null>(null);
  draftRows = $derived(this.draft?.changes ?? []);
  chosen = new SvelteSet<string>();
  query = $state('');
  /** The row whose editor is open; a result list above the table can open it too. */
  editing = $state<string | null>(null);
  editText = $state('');
  retranslating = $state.raw<Retranslating | null>(null);
  counts = $derived.by(() => {
    const n = { failed: 0, warning: 0, edited: 0, all: this.rows.length };
    for (const r of this.rows) {
      if (r.status === 'warning' || r.status === 'failed') n[r.status]++;
      if (r.changed) n.edited++;
    }
    return n;
  });
  filtered = $derived.by(() => {
    const needle = this.query.trim().toLocaleLowerCase();
    if (!needle && !this.filters.size) return this.rows;
    return this.rows.filter(r => (!this.filters.size || (r.changed && this.filters.has('edited')) ||
      ((r.status === 'failed' || r.status === 'warning') && this.filters.has(r.status))) &&
      (!needle || [r.id.key, r.id.file, r.source_text, r.translated_text].some(t => t?.toLocaleLowerCase().includes(needle))));
  });
  names = $derived(nameGroups(this.rows));
  lastBatch = $derived(this.batches.findLast(b => !b.undone));
  aiConsent = $state(false);
  aiResult = $state.raw<AIResult | null>(null);
  aiError = $state<string | null>(null);
  aiStarted = $state<number | null>(null);
  aiElapsed = $state<number | null>(null);
  aiAttempted = $state(0);
  aiModel = $state('');
  aiChosen = new SvelteSet<string>();
  /** Rows the person picked, or null for every problem row nobody has reviewed. */
  aiScope = $state.raw<string[] | null>(null);
  /** Fixed by the first request, so later rounds never resend a row. */
  aiQueue = $state.raw<string[] | null>(null);
  aiSeen = new SvelteSet<string>();
  /** The native approval of this queue: a paid model asks once per queue. */
  aiApproval: string | null = null;
  #aiCandidates = $derived.by(() => {
    if (this.aiQueue) return this.aiQueue;
    const rows = this.aiScope ? this.aiScope.flatMap(key => this.byKey.get(key) ?? []) :
      this.rows.filter(r => !r.reviewed && !this.aiSeen.has(rowKey(r.id)));
    return rows.filter(flagged).map(r => rowKey(r.id));
  });
  aiTotal = $derived(this.#aiCandidates.length);
  /** Sent, skipped, or fixed some other way meanwhile. */
  aiDone = $derived(this.#aiCandidates.filter(key => {
    const row = this.byKey.get(key);
    return this.aiSeen.has(key) || !row || !flagged(row);
  }).length);
  /** The next request: as many queued rows as one native request takes. */
  aiNext = $derived.by(() => {
    const next: ReviewRow[] = [];
    let bytes = 0, tokens = 0;
    for (const key of this.#aiCandidates) {
      const row = this.byKey.get(key);
      if (!row || !flagged(row) || this.aiSeen.has(key)) continue;
      const size = encoder.encode(row.source_text + (row.translated_text ?? '') + row.id.key + row.id.file).length + aiRowFraming;
      const reply = encoder.encode(row.translated_text ?? row.source_text).length / 2 + aiAnswerFraming;
      if (next.length && (bytes + size > aiBytes || tokens + reply > aiReplyTokens)) break;
      next.push(row);
      bytes += size;
      tokens += reply;
      if (next.length === aiPageSize) break;
    }
    return next;
  });
  aiGroups = $derived.by(() => {
    const groups = new Map<Category, ReviewChange[]>();
    if (!this.aiResult) return groups;
    const changes = new Map(this.aiResult.preview.changes.map(c => [rowKey(c.id), c]));
    for (const f of this.aiResult.findings) {
      const change = changes.get(rowKey(f.id));
      if (!f.changed || !change || change.before === change.after) continue;
      const group = groups.get(f.category);
      if (group) group.push(change); else groups.set(f.category, [change]);
    }
    return groups;
  });
  aiApplicable = $derived([...this.aiGroups.values()].flat().filter(c => !blocked(c)));

  async run(kind: NonNullable<typeof this.busy>, task: () => Promise<void>) {
    if (this.busy) return;
    this.busy = kind;
    this.problem = null;
    try { await task(); }
    catch (error) {
      const detail = errorDetail(error);
      if (detail !== declined) this.problem = detail;
    }
    finally { this.busy = null; }
  }
  async #read() {
    // The native commands share the same exclusive job lease. Never parallelize them.
    const rows = await this.client.call('review_rows', { id: this.id, filter: 'all' });
    const batches = await this.client.call('review_batches', { id: this.id });
    this.rows = rows;
    this.batches = batches;
    if (!this.loaded && rows.some(r => r.status === 'failed' || r.status === 'warning')) {
      this.filters.add('failed'); this.filters.add('warning');
    }
    this.loaded = true;
  }
  ensureLoaded() { if (!this.loaded) return this.reload(); }
  reload() {
    return this.run('load', async () => {
      this.clearDraft(); this.aiResult = null; this.aiChosen.clear(); this.selection.clear(); this.editing = null;
      await this.#read();
    });
  }
  row(id: RowId) { return this.byKey.get(rowKey(id)); }
  select(row: ReviewRow, checked: boolean) {
    if (checked) this.selection.set(rowKey(row.id), row); else this.selection.delete(rowKey(row.id));
  }
  clearDraft() { this.draft = null; this.chosen.clear(); }
  stage(preview: ReviewPreview) {
    this.clearDraft(); this.draft = preview;
    for (const c of this.draftRows) if (!blocked(c)) this.chosen.add(rowKey(c.id));
  }
  /** Fold another preview into the open draft; a row's newer change or failure replaces its older one. */
  add(preview: ReviewPreview) {
    const draft = this.draft;
    if (!draft) return this.stage(preview);
    const keys = new Set([...preview.changes, ...preview.failures].map(c => rowKey(c.id)));
    // Newest first, so the change just made is the one in view.
    this.draft = {
      ...draft,
      changes: [...preview.changes, ...draft.changes.filter(c => !keys.has(rowKey(c.id)))],
      failures: [...preview.failures, ...draft.failures.filter(f => !keys.has(rowKey(f.id)))],
    };
    for (const c of preview.changes) {
      if (blocked(c)) this.chosen.delete(rowKey(c.id)); else this.chosen.add(rowKey(c.id));
    }
  }
  edit(row: ReviewRow) {
    this.editing = rowKey(row.id);
    this.editText = shownText(row) ?? '';
  }
  /** The game shows these rows' source text, as the person decided. */
  keepSource(rows: ReviewRow[]) {
    return this.run('preview', async () => {
      this.add(await this.client.call('review_edit', { id: this.id, edits: rows.map(r => ({ id: r.id, text: r.source_text })) }));
    });
  }
  retranslate(rows: ReviewRow[]) {
    return this.run('retranslate', async () => {
      this.retranslating = { rows: rows.length, done: null, started: Date.now(), control: null, stopping: false };
      try {
        this.stage(await this.client.call('review_retranslate', { id: this.id, rows: rows.map(r => r.id) }, event => {
          const now = this.retranslating;
          if (!now) return;
          this.retranslating = event.event === 'control' ? { ...now, control: event.control_id } : { ...now, done: event.done, rows: event.total };
        }));
      } finally { this.retranslating = null; }
    });
  }
  /** Ends the run early; it still returns what it finished. */
  async stopRetranslate() {
    const now = this.retranslating;
    if (!now?.control || now.stopping) return;
    this.retranslating = { ...now, stopping: true };
    try { await this.client.call('cancel_job', { id: now.control }); }
    catch {
      // Most likely the run just ended; otherwise the person can press it again.
      if (this.retranslating?.control === now.control) this.retranslating = { ...this.retranslating, stopping: false };
    }
  }
  requestAI() {
    if (this.busy && this.busy !== 'load') return;
    this.aiConsent = true; this.aiError = null; this.aiQueue = null; this.aiApproval = null;
    const scope = this.selection.size ? [...this.selection.keys()] : null;
    // Picked rows go again, even when an earlier round saw them.
    if (scope) for (const key of scope) this.aiSeen.delete(key);
    this.aiScope = scope;
    void this.ensureLoaded();
  }
  /** The queue's rows not sent yet: what its approval covers. */
  #aiRemaining() {
    return this.#aiCandidates.flatMap(key => {
      const row = this.byKey.get(key);
      return row && flagged(row) && !this.aiSeen.has(key) ? [row.id] : [];
    });
  }
  async reviewAI(model: string) {
    let rows = this.aiNext;
    if (!model || !this.loaded || !rows.length || this.busy) return;
    this.aiQueue ??= this.#aiCandidates;
    const queue = this.#aiRemaining();
    this.aiConsent = false; this.aiError = null; this.aiResult = null; this.aiChosen.clear();
    this.aiModel = model; this.aiElapsed = null;
    const started = this.aiStarted = Date.now();
    await this.run('ai', async () => {
      try {
        for (;;) {
          this.aiAttempted = rows.length;
          try {
            this.aiResult = await this.client.call('review_ai', {id: this.id, rows: rows.map(r => r.id), queue, approval: this.aiApproval},
              event => { this.aiApproval = event.approval; });
            this.aiModel = this.aiResult.model;
            for (const r of rows) this.aiSeen.add(rowKey(r.id));
            return;
          } catch (error) {
            const detail = errorDetail(error);
            // The size check runs before the approval, so a smaller request asks nothing twice.
            if (detail.startsWith(tooLarge) && rows.length > 1) { rows = rows.slice(0, Math.ceil(rows.length / 2)); continue; }
            if (detail !== declined) this.aiError = detail;
            return;
          }
        }
      } finally { this.aiElapsed = Date.now() - started; this.aiStarted = null; }
    });
  }
  /** Leave the next rows out of this round. */
  skipAI() {
    for (const r of this.aiNext) this.aiSeen.add(rowKey(r.id));
    this.aiError = null;
  }
  applyAI(all: boolean) {
    const result = this.aiResult;
    if (!result) return;
    return this.commit(result.preview, this.aiApplicable.filter(c => all || this.aiChosen.has(rowKey(c.id))).map(c => c.id));
  }
  applyDraft() {
    if (!this.draft) return;
    return this.commit(this.draft, this.draftRows.filter(c => this.chosen.has(rowKey(c.id)) && !blocked(c)).map(c => c.id));
  }
  private commit(preview: ReviewPreview, rows: RowId[]) {
    if (!rows.length) return;
    return this.run('save', async () => {
      this.receipt = await this.client.call('review_commit', { id: this.id, preview, rows });
      this.aiConsent = false; this.aiScope = null;
      const keys = new Set(rows.map(rowKey));
      // Keep unrelated proposals and native baselines after a partial apply.
      if (this.aiResult) this.aiResult = { ...this.aiResult, findings: this.aiResult.findings.filter(f => !keys.has(rowKey(f.id))) };
      for (const key of keys) this.aiChosen.delete(key);
      this.clearDraft(); this.selection.clear();
      await this.#read();
    });
  }
  undo(batch: number) {
    return this.run('save', async () => {
      this.receipt = await this.client.call('review_undo', { id: this.id, batch });
      this.clearDraft(); this.selection.clear(); this.aiResult = null; this.aiChosen.clear();
      this.aiConsent = false; this.aiScope = null;
      await this.#read();
    });
  }
}
