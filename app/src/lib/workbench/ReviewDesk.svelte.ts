import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { errorDetail, rowKey, type DesktopClient, type ReviewBatch, type ReviewChange, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
import { blocked } from './reviewText';
import { nameGroups } from './reviewNames';

export type Category = 'format' | 'terminology' | 'style' | 'translation';
export type Term = { source: string; target: string; key_scope: string[] };
export type ReviewTool = 'replace' | 'term' | 'retranslate' | 'unify';
type AIResult = { model: string; preview: ReviewPreview; findings: {id: RowId; category: Category; changed: boolean}[] };
type Filter = 'failed' | 'warning' | 'edited';
export const aiPageSize = 24;

/** One instance per settled job. An outstanding native reply can update only its original desk. */
export class ReviewDesk {
  constructor(readonly client: DesktopClient, readonly id: string) {}
  rows = $state.raw<ReviewRow[]>([]);
  batches = $state.raw<ReviewBatch[]>([]);
  receipt = $state.raw<ReviewBatch | null>(null);
  loaded = $state(false);
  busy = $state<'load' | 'preview' | 'save' | 'ai' | null>(null);
  problem = $state<string | null>(null);
  selection = new SvelteMap<string, ReviewRow>();
  filters = new SvelteSet<Filter>();
  draft = $state.raw<ReviewPreview | null>(null);
  draftRows = $derived(this.draft?.changes ?? []);
  chosen = new SvelteSet<string>();
  query = $state('');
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
  aiPage = $state(0);
  aiResult = $state.raw<AIResult | null>(null);
  aiError = $state<string | null>(null);
  aiElapsed = $state<number | null>(null);
  aiAttempted = $state(0);
  aiModel = $state('');
  aiChosen = new SvelteSet<string>();
  aiScope = $state.raw<ReviewRow[] | null>(null);
  aiEligible = $derived((this.aiScope ?? this.rows).filter(r => r.status === 'failed' || r.status === 'warning'));
  aiPages = $derived(Math.max(1, Math.ceil(this.aiEligible.length / aiPageSize)));
  aiCurrentPage = $derived(Math.min(this.aiPage, this.aiPages - 1));
  aiCandidates = $derived(this.aiEligible.slice(this.aiCurrentPage * aiPageSize, (this.aiCurrentPage + 1) * aiPageSize));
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
    catch (error) { this.problem = errorDetail(error); }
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
      this.clearDraft(); this.aiResult = null; this.aiChosen.clear(); this.selection.clear();
      await this.#read();
    });
  }
  select(row: ReviewRow, checked: boolean) {
    if (checked) this.selection.set(rowKey(row.id), row); else this.selection.delete(rowKey(row.id));
  }
  clearDraft() { this.draft = null; this.chosen.clear(); }
  stage(preview: ReviewPreview) {
    this.clearDraft(); this.draft = preview;
    for (const c of this.draftRows) if (!blocked(c)) this.chosen.add(rowKey(c.id));
  }
  requestAI() {
    if (this.busy && this.busy !== 'load') return;
    this.aiConsent = true; this.aiPage = 0; this.aiError = null;
    this.aiScope = this.selection.size ? [...this.selection.values()] : null;
    void this.ensureLoaded();
  }
  async reviewAI(model: string) {
    if (!this.aiConsent || !model || !this.loaded || !this.aiCandidates.length || this.busy) return;
    const rows = this.aiCandidates.map(r => r.id);
    this.aiConsent = false; this.aiError = null; this.aiResult = null; this.aiChosen.clear();
    this.aiScope = null;
    this.aiAttempted = rows.length; this.aiModel = model; this.aiElapsed = null;
    await this.run('ai', async () => {
      const started = performance.now();
      try {
        this.aiResult = await this.client.call('review_ai', {id: this.id, rows});
        this.aiModel = this.aiResult.model;
      } catch (error) { this.aiError = errorDetail(error); }
      finally { this.aiElapsed = Math.round(performance.now() - started); }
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
