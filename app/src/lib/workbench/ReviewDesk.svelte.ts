import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { errorDetail, errorText, rowKey, type DesktopClient, type FindingCategory, type MapScene, type Quote, type ReviewBatch, type ReviewPlaces, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
import { groupPictureRows } from './mapPictures';
import { MapLookShelf } from './mapLookShelf.svelte';
import { MapPictureShelf } from './mapPictureShelf.svelte';
import { blocked, changeMessages, shownText } from './reviewText';
import { nameGroups } from './reviewNames';

export type Category = FindingCategory;
export type Term = { source: string; target: string; key_scope: string[] };
export type ReviewTool = 'replace' | 'term' | 'retranslate' | 'unify';
type Filter = 'failed' | 'warning' | 'edited' | 'withheld';
/** `control` arrives once the native side can stop the run; `done` with the first progress event; `switched`
 * is the model its chain moved to. */
type Retranslating = { rows: number; done: number | null; started: number; control: string | null; stopping: boolean; switched: string | null };
/** A declined native approval is the person's choice, not an error. */
const declined = 'Cancelled by the user.';
/** The rows a price is about, whatever order they were picked in. */
const rowsKey = (rows: readonly ReviewRow[]) => rows.map(row => rowKey(row.id)).toSorted().join('\n');

/** One instance per settled job. An outstanding native reply can update only its original desk. */
export class ReviewDesk {
  readonly pictures: MapPictureShelf;
  readonly looks: MapLookShelf;
  constructor(readonly client: DesktopClient, readonly id: string) {
    this.pictures = new MapPictureShelf(client, id);
    this.looks = new MapLookShelf(client, id);
  }
  rows = $state.raw<ReviewRow[]>([]);
  byKey = $derived(new Map(this.rows.map(r => [rowKey(r.id), r])));
  /** Which mod a file is of and what its text is for; empty until the app looked it up. */
  places = $state.raw<ReadonlyMap<string, ReviewPlaces['files'][number]>>(new Map());
  pictureGroups = $derived(groupPictureRows(this.rows, this.places));
  pictureGroupById = $derived(new Map(this.pictureGroups.map(group => [group.picture, group])));
  batches = $state.raw<ReviewBatch[]>([]);
  receipt = $state.raw<ReviewBatch | null>(null);
  loaded = $state(false);
  busy = $state<'load' | 'preview' | 'retranslate' | 'save' | null>(null);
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
  /** What translating these rows again comes to, or why nobody can say. */
  priced = $state.raw<{ rows: string; quote: Quote | null; problem: string | null } | null>(null);
  #pricing = 0;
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
  /** A map's scenes, and the one each row is in. */
  scenes = $state.raw<readonly MapScene[]>([]);
  sceneOf = $derived(new Map(this.scenes.flatMap((scene, at) => scene.rows.map(row => [`${row.file}\n${row.key}`, at] as const))));
  names = $derived(nameGroups(this.rows));
  lastBatch = $derived(this.batches.findLast(b => !b.undone));
  /** What the job's own reviewers corrected, by what was wrong. */
  corrected = $derived.by(() => {
    const groups = new Map<Category, ReviewRow[]>();
    for (const row of this.rows) {
      if (!row.corrected) continue;
      const group = groups.get(row.corrected.category);
      if (group) group.push(row); else groups.set(row.corrected.category, [row]);
    }
    return groups;
  });

  async run(kind: NonNullable<typeof this.busy>, task: () => Promise<void>) {
    if (this.busy) return;
    this.busy = kind;
    this.problem = null;
    try { await task(); }
    catch (error) {
      const detail = errorText(error);
      if (detail !== declined) this.problem = detail;
    }
    finally { this.busy = null; }
  }
  async #read() {
    // The native commands share the same exclusive job lease. Never parallelize them. The batches are few and quick:
    // what was changed before shows while a big pack's rows are still read.
    this.batches = await this.client.call('review_batches', { id: this.id });
    const rows = await this.client.call('review_rows', { id: this.id, filter: 'all' });
    this.rows = rows;
    if (!this.loaded && rows.some(r => r.status === 'failed' || r.status === 'warning')) {
      this.filters.add('failed'); this.filters.add('warning');
    }
    this.loaded = true;
    void this.#place([...new Set(rows.map(row => row.id.file))]);
  }
  async #place(files: string[]) {
    if (this.places.size) return;
    const found = await this.client.call('review_places', { id: this.id, files }).catch(() => null);
    if (!found) return;
    this.places = new Map(files.flatMap((file, at) => found.files[at] ? [[file, found.files[at]] as const] : []));
    this.scenes = found.scenes;
  }
  /** The scene a map shows the row in, by its number. */
  sceneAt(row: ReviewRow): number | undefined { return this.sceneOf.get(`${row.id.file}\n${row.id.key}`); }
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
      this.clearDraft(); this.selection.clear(); this.editing = null;
      if (this.loaded) {
        this.pictures.entries.clear();
        this.looks.clear();
      }
      await this.#read();
    });
  }
  row(id: RowId) { return this.byKey.get(rowKey(id)); }
  select(row: ReviewRow, checked: boolean) {
    if (checked) this.selection.set(rowKey(row.id), row); else this.selection.delete(rowKey(row.id));
  }
  clearDraft() { this.draft = null; this.chosen.clear(); this.draftSwitched = null; this.priced = null; }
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
  /** What is known of the price of exactly these rows. */
  priceOf(rows: readonly ReviewRow[]): { quote: Quote | null; problem: string | null } | null {
    return this.priced?.rows === rowsKey(rows) ? this.priced : null;
  }
  /** Work out what translating `rows` again comes to, for beside the button that does it. */
  async price(rows: readonly ReviewRow[]): Promise<Quote | null> {
    const asked = ++this.#pricing;
    const key = rowsKey(rows);
    let priced: { quote: Quote | null; problem: string | null };
    try { priced = { quote: await this.client.call('retranslate_quote', { id: this.id, rows: rows.map(row => row.id) }), problem: null }; }
    catch (error) { priced = { quote: null, problem: errorDetail(error) }; }
    if (asked === this.#pricing) this.priced = { rows: key, ...priced };
    return priced.quote;
  }
  /** Translate rows again. What somebody gets a bill for shows its price first, and the next press sends them. `unseen`: what
   * may be sent without that. */
  retranslate(rows: ReviewRow[], unseen = (quote: Quote) => quote.pays !== 'money') {
    return this.run('retranslate', async () => {
      const ids = rows.map(r => r.id);
      const seen = this.priceOf(rows)?.quote;
      const quote = seen ?? await this.price(rows);
      if (!quote) throw new Error(this.priceOf(rows)?.problem ?? '');
      if (!seen && !unseen(quote)) return;
      this.retranslating = { rows: rows.length, done: null, started: Date.now(), control: null, stopping: false, switched: null };
      try {
        const price = { capUsd: quote.cap_usd, unpriced: quote.unpriced !== null };
        const preview = await this.client.call('review_retranslate', { id: this.id, rows: ids, price }, event => {
          const now = this.retranslating;
          if (!now) return;
          this.retranslating = event.event === 'control' ? { ...now, control: event.control_id }
            : event.event === 'progress' ? { ...now, done: event.done, rows: event.total } : { ...now, switched: event.to };
        });
        const switched = this.retranslating?.switched ?? null;
        this.stage(preview);
        this.draftSwitched = switched;
      } finally { this.retranslating = null; this.priced = null; }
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
  applyDraft() {
    const { draft } = this;
    const rows = this.draftRows.filter(c => this.chosen.has(rowKey(c.id)) && !blocked(c)).map(c => c.id);
    if (!draft || !rows.length) return;
    return this.run('save', async () => {
      this.receipt = await this.client.call('review_commit', { id: this.id, preview: draft, rows });
      this.clearDraft(); this.selection.clear();
      await this.#read();
    });
  }
  /** Preview and commit inline edits in one step; returns blocking error messages if refused. */
  async commitEdits(edits: { id: RowId; text: string }[]): Promise<string[]> {
    if (!edits.length || this.busy) return [];
    let issues: string[] = [];
    let ready = false;
    await this.run('preview', async () => {
      const preview = await this.client.call('review_edit', { id: this.id, edits });
      if (preview.failures.length > 0) {
        issues = preview.failures.flatMap(item => item.errors);
        return;
      }
      const refused = preview.changes.filter(blocked);
      if (refused.length > 0) {
        issues = refused.flatMap(changeMessages);
        return;
      }
      if (!preview.changes.length) return;
      this.stage(preview);
      ready = true;
    });
    if (ready) await this.applyDraft();
    return issues;
  }
  undo(batch: number) {
    return this.run('save', async () => {
      this.receipt = await this.client.call('review_undo', { id: this.id, batch });
      this.clearDraft(); this.selection.clear();
      await this.#read();
    });
  }
}
