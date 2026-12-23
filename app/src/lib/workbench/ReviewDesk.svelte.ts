import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { errorDetail, rowKey, type AiReview, type AiReviewEnd, type AiReviewEvent, type DesktopClient, type Usage, type ReviewBatch, type ReviewChange, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
import { blocked, shownText } from './reviewText';
import { nameGroups } from './reviewNames';

export type Category = 'format' | 'terminology' | 'style' | 'translation';
export type Term = { source: string; target: string; key_scope: string[] };
export type ReviewTool = 'replace' | 'term' | 'retranslate' | 'unify';
type Filter = 'failed' | 'warning' | 'edited' | 'withheld';
/** `control` arrives once the native side can stop the run; `done` with the first progress event; `switched`
 * is the model its chain moved to. */
type Retranslating = { rows: number; done: number | null; started: number; control: string | null; stopping: boolean; switched: string | null };
/** AI review on its way through the flagged rows. `control` arrives once it is approved. `stopping`: `pause` lets the
 * requests already sent come back, `cancel` drops them. */
export type AiRun = {
  done: number; total: number; failed: number; usage: Usage | null; control: string | null; stopping: 'pause' | 'cancel' | null;
  throttle: { until: number | null; atOnce: number } | null;
};
/** A declined native approval is the person's choice, not an error. */
const declined = 'Cancelled by the user.';
const flagged = (row: ReviewRow) => row.status === 'failed' || row.status === 'warning';

/** One instance per settled job. An outstanding native reply can update only its original desk. */
export class ReviewDesk {
  /** `reviewing`: the jobs whose AI review runs, for whoever holds the desks. */
  constructor(readonly client: DesktopClient, readonly id: string, readonly reviewing?: Set<string>) {}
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
  /** Every suggestion the app kept for this job, from earlier reviews too. */
  aiResult = $state.raw<AiReview | null>(null);
  aiError = $state<string | null>(null);
  aiRun = $state.raw<AiRun | null>(null);
  /** How the last review ended. */
  aiEnd = $state.raw<AiReviewEnd | null>(null);
  aiStarted = $state<number | null>(null);
  aiElapsed = $state<number | null>(null);
  aiModel = $state('');
  aiChosen = new SvelteSet<string>();
  /** Rows the person picked, or null for every problem row nobody has reviewed. */
  aiScope = $state.raw<string[] | null>(null);
  #aiSeen = $derived(new Set(this.aiResult?.rows.map(rowKey)));
  /** The rows a review started now takes. Picked ones go again, even when an earlier review read them. Saving a row in
   * review settles its warnings, never what keeps it out of the pack. */
  aiNext = $derived.by(() => this.aiScope
    ? this.aiScope.flatMap(key => this.byKey.get(key) ?? []).filter(flagged)
    : this.rows.filter(row => flagged(row) && (!row.reviewed || row.status === 'failed') && !this.#aiSeen.has(rowKey(row.id))));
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
    const found = await this.client.call('review_ai_saved', { id: this.id });
    this.rows = rows;
    this.batches = batches;
    this.aiResult = found;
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
    this.aiConsent = true; this.aiError = null;
    this.aiScope = this.selection.size ? [...this.selection.keys()] : null;
    void this.ensureLoaded();
  }
  /** Review `aiNext` to the last row under one approval. Suggestions add up as they come and are kept as they come. */
  async reviewAI(model: string) {
    const rows = this.aiNext;
    if (!model || !this.loaded || !rows.length || this.busy) return;
    this.aiConsent = false; this.aiError = null; this.aiEnd = null; this.aiChosen.clear();
    this.aiModel = model; this.aiElapsed = null;
    // What failed before goes again or is still flagged.
    if (this.aiResult) this.aiResult = { ...this.aiResult, merge_error: null, switches: [], preview: { ...this.aiResult.preview, failures: [] } };
    this.aiRun = { done: 0, total: rows.length, failed: 0, usage: null, control: null, stopping: null, throttle: null };
    const started = this.aiStarted = Date.now();
    this.reviewing?.add(this.id);
    await this.run('ai', async () => {
      try {
        const end = await this.client.call('review_ai', { id: this.id, rows: this.aiScope && rows.map(r => r.id) }, event => this.#heard(event));
        this.aiEnd = end;
        this.aiScope = null;
        if (!end.reviewed && !end.stopped && end.failed) this.aiError = this.aiResult?.preview.failures[0]?.errors[0] ?? null;
      } catch (error) {
        const detail = errorDetail(error);
        if (detail !== declined) this.aiError = detail;
      } finally {
        this.aiElapsed = Date.now() - started; this.aiStarted = null; this.aiRun = null;
        this.reviewing?.delete(this.id);
      }
    });
  }
  #heard(event: AiReviewEvent) {
    if (event.event === 'found') { this.#found(event.review); return; }
    const run = this.aiRun;
    if (!run) return;
    if (event.event === 'control') this.aiRun = { ...run, control: event.control_id };
    else if (event.event === 'throttled') this.aiRun = { ...run, throttle: { until: event.until_ms, atOnce: event.at_once } };
    else this.aiRun = { ...run, done: event.done, total: event.total, failed: event.failed, usage: event.usage };
  }
  /** A row's newer answer replaces its older one. */
  #found(review: AiReview) {
    const before = this.aiResult;
    if (!before) { this.aiResult = review; return; }
    const read = new Set(review.rows.map(rowKey));
    const older = <T extends { id: RowId }>(items: T[]) => items.filter(item => !read.has(rowKey(item.id)));
    this.aiResult = {
      ...review,
      merge_model: review.merge_model ?? before.merge_model, merge_error: review.merge_error ?? before.merge_error,
      rows: [...before.rows.filter(id => !read.has(rowKey(id))), ...review.rows],
      findings: [...older(before.findings), ...review.findings],
      preview: {
        ...review.preview,
        changes: [...older(before.preview.changes), ...review.preview.changes],
        failures: [...before.preview.failures, ...review.preview.failures],
      },
      switches: [...before.switches, ...review.switches],
    };
  }
  /** Ends the review and keeps what it found. The first press waits for the requests already sent, a second drops them. */
  async stopAI() {
    const run = this.aiRun;
    if (!run?.control || run.stopping === 'cancel') return;
    const stopping = run.stopping ? 'cancel' : 'pause';
    this.aiRun = { ...run, stopping };
    try { await this.client.call(stopping === 'pause' ? 'pause_job' : 'cancel_job', { id: run.control }); }
    catch {
      // Most likely it just ended; otherwise the person can press it again.
      if (this.aiRun?.control === run.control) this.aiRun = { ...this.aiRun, stopping: run.stopping };
    }
  }
  /** Drop suggestions nobody wants, all of them or `rows`; the rows are not sent again by themselves. */
  dismissAI(rows = this.aiResult?.preview.changes.map(c => c.id) ?? []) {
    if (!rows.length) return;
    return this.run('save', async () => {
      this.aiResult = await this.client.call('review_ai_dismiss', { id: this.id, rows });
      for (const id of rows) this.aiChosen.delete(rowKey(id));
    });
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
      for (const id of rows) this.aiChosen.delete(rowKey(id));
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
