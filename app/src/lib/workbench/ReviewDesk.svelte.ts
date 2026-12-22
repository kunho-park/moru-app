import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { errorDetail, rowKey, type AiReview, type DesktopClient, type ReviewBatch, type ReviewChange, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
import { blocked, shownText } from './reviewText';
import { nameGroups } from './reviewNames';

export type Category = 'format' | 'terminology' | 'style' | 'translation';
export type Term = { source: string; target: string; key_scope: string[] };
export type ReviewTool = 'replace' | 'term' | 'retranslate' | 'unify';
type AIResult = { model: string; merge_model: string | null; merge_error: string | null; rows: RowId[]; preview: ReviewPreview; findings: {id: RowId; category: Category; changed: boolean}[]; switches: AiReview['switches'] };
type Filter = 'failed' | 'warning' | 'edited' | 'withheld';
/** `control` arrives once the native side can stop the run; `done` with the first progress event; `switched`
 * is the model its chain moved to. */
type Retranslating = { rows: number; done: number | null; started: number; control: string | null; stopping: boolean; switched: string | null };
/** moru-translate's AI_REVIEW_MAX_ROWS: one run's chunks, read in parallel and merged. */
export const aiRunRows = 96;
// The native side splits a run into requests and takes as many rows as one
// run can carry; the result names them. Only the selection's first row can be
// too large for any request.
const tooLarge = 'The selected review text is too large for one request';
/** A declined native approval is the person's choice, not an error. */
const declined = 'Cancelled by the user.';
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
  /** The rows a delivery left in the source text, which the `withheld` filter shows. */
  withheld = $state.raw<ReadonlySet<string>>(new Set());
  draft = $state.raw<ReviewPreview | null>(null);
  draftRows = $derived(this.draft?.changes ?? []);
  chosen = new SvelteSet<string>();
  query = $state('');
  /** The row whose editor is open; a result list above the table can open it too. */
  editing = $state<string | null>(null);
  editText = $state('');
  retranslating = $state.raw<Retranslating | null>(null);
  /** The model the retranslation that made the draft moved to, shown with it. */
  draftSwitched = $state<string | null>(null);
  counts = $derived.by(() => {
    const n = { failed: 0, warning: 0, edited: 0, withheld: this.withheld.size, all: this.rows.length };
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
      (this.filters.has('withheld') && this.withheld.has(rowKey(r.id))) ||
      ((r.status === 'failed' || r.status === 'warning') && this.filters.has(r.status))) &&
      (!needle || [r.id.key, r.id.file, r.source_text, r.translated_text].some(t => t?.toLocaleLowerCase().includes(needle))));
  });
  names = $derived(nameGroups(this.rows));
  lastBatch = $derived(this.batches.findLast(b => !b.undone));
  aiConsent = $state(false);
  aiResult = $state.raw<AIResult | null>(null);
  aiError = $state<string | null>(null);
  /** The last round's first row fit no request and was left out; the rest go on. */
  aiTooLarge = $derived(!!this.aiError?.startsWith(tooLarge));
  aiStarted = $state<number | null>(null);
  aiElapsed = $state<number | null>(null);
  /** Rows the round sent, then the ones its run reviewed. */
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
    for (const key of this.#aiCandidates) {
      const row = this.byKey.get(key);
      if (!row || !flagged(row) || this.aiSeen.has(key)) continue;
      next.push(row);
      if (next.length === aiRunRows) break;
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
  #loading: Promise<void> | null = null;
  /** Read the rows once: asked again while they load, the same read answers. */
  ensureLoaded(): Promise<void> {
    if (this.loaded) return Promise.resolve();
    return this.#loading ??= this.reload().finally(() => { this.#loading = null; });
  }
  /** The rows a delivery left in the source text, alone in the table and picked, ready to be fixed. */
  async showWithheld(ids: readonly RowId[]) {
    await this.ensureLoaded();
    const rows = ids.flatMap(id => this.row(id) ?? []);
    this.withheld = new Set(rows.map(r => rowKey(r.id)));
    this.query = '';
    this.filters.clear();
    this.filters.add('withheld');
    this.selection.clear();
    for (const row of rows) this.select(row, true);
  }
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
  clearDraft() { this.draft = null; this.chosen.clear(); this.draftSwitched = null; }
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
      // A term rides only on a draft made of that term's replacements.
      term: draft.term && preview.term && JSON.stringify(draft.term) === JSON.stringify(preview.term) ? draft.term : undefined,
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
      this.retranslating = { rows: rows.length, done: null, started: Date.now(), control: null, stopping: false, switched: null };
      try {
        const preview = await this.client.call('review_retranslate', { id: this.id, rows: rows.map(r => r.id) }, event => {
          const now = this.retranslating;
          if (!now) return;
          this.retranslating = event.event === 'control' ? { ...now, control: event.control_id }
            : event.event === 'progress' ? { ...now, done: event.done, rows: event.total } : { ...now, switched: event.to };
        });
        const switched = this.retranslating?.switched ?? null;
        this.stage(preview);
        this.draftSwitched = switched;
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
    const rows = this.aiNext;
    if (!model || !this.loaded || !rows.length || this.busy) return;
    this.aiQueue ??= this.#aiCandidates;
    const queue = this.#aiRemaining();
    this.aiConsent = false; this.aiError = null; this.aiResult = null; this.aiChosen.clear();
    this.aiModel = model; this.aiElapsed = null; this.aiAttempted = rows.length;
    const started = this.aiStarted = Date.now();
    await this.run('ai', async () => {
      try {
        this.aiResult = await this.client.call('review_ai', {id: this.id, rows: rows.map(r => r.id), queue, approval: this.aiApproval},
          event => { this.aiApproval = event.approval; });
        this.aiModel = this.aiResult.model;
        this.aiAttempted = this.aiResult.rows.length;
        for (const id of this.aiResult.rows) this.aiSeen.add(rowKey(id));
      } catch (error) {
        const detail = errorDetail(error);
        // That row fits no request; the size check comes before the approval, so leaving it out asks nothing twice.
        if (detail.startsWith(tooLarge)) this.aiSeen.add(rowKey(rows[0]!.id));
        if (detail !== declined) this.aiError = detail;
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
