<script lang="ts">
  import { FileArchive, FolderOpen, Plus } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { errorDetail, shownPath, type PictureRegion } from './ipc';
  import { buildPictureOverlay, pictureLanguage, pictureRectsOverlap, pictureRedrawLimit, pictureRegionLimit, withinPicture } from './pictureBox';
  import { pictureCopy, type PictureWord } from './pictureCopy';
  import { localProviders, publicProviders } from './providers';
  import type { WorkbenchState } from './state.svelte';
  import Window from './Window.svelte';

  let { wb, close, inline = false }: { wb: WorkbenchState; close: () => void; inline?: boolean } = $props();
  type FileItem = { path: string; asset: string };
  type Image = { id: string; width: number; height: number; png: string; file: FileItem };
  type Preview = { token: string; png: string };
  type Row = PictureRegion & { key: number; selected: boolean };
  type Operation = 'open' | 'analyze' | 'box' | 'redraw' | 'save';
  type Approval = 'analyze' | 'redraw' | 'save';
  type Problem = { word: PictureWord; detail?: string; region?: number };

  const id = $props.id();
  const coords = ['x', 'y', 'width', 'height'] as const;
  const utf8 = new TextEncoder();
  const invalidText = (text: string) => text.length > 512 || utf8.encode(text).length > 512 || /[\x00-\x09\x0b-\x1f\x7f-\x9f]/u.test(text);
  const defaultRedrawModel = 'openai/gpt-image-1.5';
  const busyWords = { open: 'opening', analyze: 'analyzing', box: 'makingBox', redraw: 'redrawing', save: 'saving' } as const;
  const errorWords = { open: 'imageError', analyze: 'analyzeError', box: 'boxError', redraw: 'redrawError', save: 'saveError' } as const;
  let t = $derived(pictureCopy(wb.locale));
  let files = $state.raw<FileItem[] | null>(null);
  let listing = $state(false);
  let path = $state('');
  let image = $state.raw<Image | null>(null);
  let imageReady = $state(false);
  let rows = $state.raw<Row[]>([]);
  let detectedEmpty = $state(false);
  let outlines = $state(true);
  let preview = $state.raw<Preview | null>(null);
  let previewReady = $state(false);
  let saved = $state<string | null>(null);
  let busy = $state<Operation | null>(null);
  let discard = $state(false);
  let problem = $state.raw<Problem | null>(null);
  let approval = $state<Approval | null>(null);
  let hasRights = $state(false);
  let visionModel = $state('');
  let redrawModel = $state(defaultRedrawModel);
  let generation = 0;
  let nextKey = 0;

  let blocked = $derived(busy !== null || approval !== null || wb.attaching || listing);
  let canRedraw = $derived(image !== null && image.width <= pictureRedrawLimit && image.height <= pictureRedrawLimit);
  let selected = $derived(rows.flatMap((row, index) => row.selected ? [{ row, number: index + 1 }] : []));
  let draftProblem = $derived.by((): Problem | null => {
    if (!image) return null;
    let area = 0;
    const rects: PictureRegion['rect'][] = [];
    for (const { row, number } of selected) {
      const { rect, source, translation } = row;
      if (!withinPicture(rect, image.width, image.height)) return { word: 'outside', region: number };
      if (!translation.trim()) return { word: 'missingTranslation', region: number };
      if (invalidText(source) || invalidText(translation)) return { word: 'textLimit', region: number };
      if (rects.some((prior) => pictureRectsOverlap(rect, prior))) return { word: 'overlap', region: number };
      rects.push(rect);
      area += rect.width * rect.height;
    }
    return area * 2 > image.width * image.height ? { word: 'areaLimit' } : null;
  });
  let canPreview = $derived(imageReady && wb.validPair && selected.length > 0 && !draftProblem);
  let model = $derived((approval === 'redraw' ? redrawModel : visionModel).trim());
  let route = $derived(approval === 'analyze' || approval === 'redraw' ? modelRoute(model, approval) : null);

  $effect(() => {
    const folder = wb.folder;
    const connected = wb.connection === 'connected';
    const { source, target } = wb.pair;
    untrack(() => openScope(connected ? folder : null, source, target));
    return () => { generation += 1; };
  });

  function openScope(folder: string | null, source: string, target: string) {
    path = '';
    resetImage();
    files = null;
    listing = false;
    problem = null;
    if (folder) void loadFiles(folder, source, target);
  }

  function inScope(folder = wb.folder, source = wb.pair.source, target = wb.pair.target) {
    const stamp = generation;
    return () => stamp === generation && wb.connection === 'connected' &&
      folder === wb.folder && source === wb.pair.source && target === wb.pair.target;
  }

  async function loadFiles(folder: string, source: string, target: string) {
    if (listing) return;
    const current = inScope(folder, source, target);
    listing = true;
    problem = null;
    try {
      const result = await wb.client.call('picture_list', {});
      if (current()) files = result;
    } catch (error) {
      if (current()) problem = { word: 'listError', detail: errorDetail(error) };
    } finally {
      if (current()) listing = false;
    }
  }

  async function chooseFolder() {
    if (blocked) return;
    problem = null;
    const folder = wb.folder;
    const { source, target } = wb.pair;
    const current = inScope(folder, source, target);
    const attached = await wb.attach();
    if (!current()) return;
    // Re-selecting the same path also clears the backend picture session.
    if (attached) openScope(folder, source, target);
    else if (wb.notice) problem = { word: 'folderError', detail: wb.notice.detail };
  }

  async function perform<T>(kind: Operation, work: (current: () => boolean) => Promise<T>, accept: (result: T) => void) {
    if (busy) return;
    const sameScope = inScope();
    const current = () => !discard && sameScope();
    busy = kind;
    discard = false;
    problem = null;
    try {
      const result = await work(current);
      if (current()) accept(result);
    } catch (error) {
      if (current()) problem = { word: errorWords[kind], detail: errorDetail(error) };
    } finally {
      busy = null;
      discard = false;
    }
  }

  function clearPreview() {
    preview = null;
    previewReady = false;
    saved = null;
  }

  function resetImage() {
    image = null;
    imageReady = false;
    rows = [];
    detectedEmpty = false;
    cancelApproval();
    clearPreview();
  }

  async function openImage(next: string) {
    if (blocked) return;
    path = next;
    problem = null;
    resetImage();
    const file = files?.find((item) => item.path === next);
    if (!file) return;
    await perform('open', () => wb.client.call('picture_open', { path: file.path }),
      (result) => { image = { ...result, file }; });
  }

  function checkImage(original: Image, view: Image | Preview, before: boolean, node?: Element) {
    if (image !== original || (before ? image !== view : preview !== view)) return;
    const ok = node instanceof HTMLImageElement && node.naturalWidth === original.width && node.naturalHeight === original.height;
    if (before) imageReady = ok;
    else previewReady = ok;
    if (!ok) problem = { word: before ? 'imageError' : 'previewError' };
  }

  function setRows(next: Row[]) {
    rows = next;
    detectedEmpty = false;
    clearPreview();
    problem = null;
  }

  function editRow(key: number, edit: Partial<Row>) {
    if (!blocked) setRows(rows.map((row) => row.key === key ? { ...row, ...edit } : row));
  }

  async function addRow() {
    if (!imageReady || !image || blocked || rows.length >= pictureRegionLimit) return;
    const { width, height } = image;
    const w = Math.ceil(width / 2);
    const h = Math.max(1, Math.floor(height / 8));
    const row: Row = { key: ++nextKey, selected: true, source: '', translation: '',
      rect: { x: Math.floor((width - w) / 2), y: h * (rows.length % Math.floor(height / h)), width: w, height: h } };
    setRows([...rows, row]);
    await tick();
    document.getElementById(`${id}-row-${row.key}`)?.focus();
  }

  function modelRoute(value: string, stage: 'analyze' | 'redraw') {
    const provider = /^([a-z0-9_.-]+)\/[A-Za-z0-9./_:+@-]{1,200}$/.exec(value)?.[1];
    if (!provider || value.includes('://')) return null;
    if (wb.client.kind === 'bridge' && provider !== 'lm-studio') return null;
    if (wb.client.kind === 'native' && stage === 'redraw' && value !== defaultRedrawModel) return null;
    const local = localProviders.find(([key]) => key === provider);
    const name = local?.[1] ?? publicProviders.find(([key]) => key === provider)?.[1];
    return name ? { name, local: Boolean(local) } : null;
  }

  function chosenRegions(): PictureRegion[] {
    return selected.map(({ row: { rect, source, translation } }) => ({ rect, source, translation }));
  }

  async function ask(stage: Approval) {
    if (blocked || !imageReady || !wb.validPair ||
      (stage === 'redraw' && (!canRedraw || !canPreview)) || (stage === 'save' && (!previewReady || !preview || saved))) return;
    problem = null;
    approval = stage;
    hasRights = false;
    await tick();
    document.getElementById(`${id}-approval-title`)?.focus();
  }

  function cancelApproval() {
    approval = null;
    hasRights = false;
  }

  async function returnFromApproval(stage: Approval) {
    cancelApproval();
    await tick();
    document.getElementById(`${id}-${stage}`)?.focus();
  }

  async function confirmModel() {
    const stage = approval;
    const original = image;
    if ((stage !== 'analyze' && stage !== 'redraw') || !original || !imageReady || !wb.validPair || !hasRights || !route || busy) return;
    if (stage === 'redraw' && (!canRedraw || !canPreview)) return;
    const chosenModel = model;
    const { source, target } = wb.pair;
    cancelApproval();
    if (stage === 'analyze') {
      await perform('analyze', () => wb.client.call('picture_analyze', { id: original.id, model: chosenModel, source, target }), (result) => {
        setRows(result.map((region) => ({ ...region, key: ++nextKey, selected: true })));
        detectedEmpty = result.length === 0;
      });
    } else {
      const regions = chosenRegions();
      clearPreview();
      await perform('redraw', () => wb.client.call('picture_preview', {
        id: original.id, regions, mode: 'redraw', model: chosenModel, target, overlay: null,
      }), (result) => { preview = result; });
    }
  }

  async function makeBox() {
    const original = image;
    if (!original || !canPreview || blocked) return;
    const regions = chosenRegions();
    const numbers = selected.map(({ number }) => number);
    const target = wb.pair.target;
    clearPreview();
    await perform('box', async (current) => {
      const overlay = await buildPictureOverlay(original.width, original.height, regions, target);
      if (!current()) return null;
      if ('overflowAt' in overlay) return overlay;
      return wb.client.call('picture_preview', { id: original.id, regions, mode: 'box', model: '', target, overlay: overlay.png });
    }, (result) => {
      if (!result) return;
      if ('overflowAt' in result) problem = { word: 'overflow', region: numbers[result.overflowAt] };
      else preview = result;
    });
  }

  async function savePicture() {
    const original = image;
    const proposed = preview;
    if (approval !== 'save' || !original || !imageReady || !proposed || !previewReady || !hasRights || busy || saved) return;
    cancelApproval();
    await perform('save', () => wb.client.call('picture_save', { id: original.id, token: proposed.token }),
      (result) => { saved = result; });
  }
</script>

{#snippet body()}
  <div class="picture-inspector stack">
    <div class="picture-toolbar">
      {#if wb.connection === 'connected' && wb.folder && !listing && files?.length}
        <label class="file-picker">
          <span>{t('image')} <b>{wb.number(files.length)}</b></span>
          <select class="field mono" aria-label={t('image')} value={path} disabled={blocked} onchange={(event) => openImage(event.currentTarget.value)}>
            <option value="">{t('selectImage')}</option>
            {#each files as file (file.path)}<option value={file.path}>{file.asset} · {shownPath(file.path)}</option>{/each}
          </select>
        </label>
      {/if}
      <span class="factline">{wb.languagePair(wb.pair)}</span>
      {#if wb.connection === 'connected'}
        <button type="button" class="control" class:primary={!wb.folder} disabled={blocked || wb.scanning} onclick={chooseFolder}>
          <FolderOpen size={16} strokeWidth={1.5} />{wb.folder ? t('changeFolder') : wb.text.chooseFolder}
        </button>
      {/if}
    </div>

    {#if wb.connection !== 'connected'}
      <p class="subtle" role="status">{wb.connection === 'loading' ? wb.text.loading : wb.text.offline}</p>
    {:else if !wb.folder}
      <p class="subtle">{wb.text.noFolder}</p>
    {:else if listing}
      <p class="factline" role="status">{t('listing')}</p>
    {:else if files && !files.length}
      <p class="subtle">{t('noImages')}</p>
    {/if}

    {#if busy}
      <div class="status-row">
        <span role="status">{t(discard ? 'discarding' : busyWords[busy])}</span>
        {#if busy === 'analyze' || busy === 'redraw'}
          <span class="subtle">{t('requestContinues')}</span>
          <button class="control" type="button" disabled={discard} onclick={() => (discard = true)}>{t('dismissResult')}</button>
        {/if}
      </div>
    {/if}

    {#if problem}
      <div class="error-card">
        <p class="danger-text" role="alert">{@render report(problem)}</p>
        {#if problem.detail}
          <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{problem.detail}</pre></details>
        {/if}
        {#if problem.word === 'listError' && wb.folder}
          <button type="button" class="control" disabled={blocked}
            onclick={() => wb.folder && loadFiles(wb.folder, wb.pair.source, wb.pair.target)}>{wb.text.refresh}</button>
        {:else if problem.word === 'imageError' && path}
          <button type="button" class="control" disabled={blocked} onclick={() => openImage(path)}>{wb.text.refresh}</button>
        {/if}
      </div>
    {/if}

    {#if image}
      <div class="picture-workspace">
        <section class="image-inspector stack min-w-0" aria-label={t('image')}>
          <div class="asset-header">
            <strong class="asset-name mono">{image.file.asset}</strong>
            <span class="factline mono">{image.file.path}</span>
          </div>
          <div class="factline justify-between">
            <span>{wb.number(image.width)} × {wb.number(image.height)} px · {t('localZip')}</span>
            {#if rows.length}
              <label class="inline-check"><input type="checkbox" bind:checked={outlines} />{t('outlines')}</label>
            {/if}
          </div>
          <div class="images">
            {@render imageCard(image, image, t('original'), true)}
            {#if preview}{@render imageCard(image, preview, t('translated'), false)}{/if}
          </div>
          {#if !wb.validPair}<p class="warning-text">{wb.text.invalidPair}</p>{/if}
          {#if approval}
            {@render approvalCard(approval, image)}
          {:else}
            <div class="actions">
              <button id={`${id}-analyze`} type="button" class="control" disabled={blocked || !imageReady || !wb.validPair}
                onclick={() => ask('analyze')}>{t('analyze')}</button>
              {#if selected.length}
                <button type="button" class="control" class:primary={canPreview && !previewReady}
                  disabled={blocked || !canPreview} onclick={makeBox}>{t('previewBox')}</button>
                <button id={`${id}-redraw`} type="button" class="control" disabled={blocked || !canPreview || !canRedraw}
                  onclick={() => ask('redraw')}>{t('redraw')}</button>
              {/if}
              {#if previewReady && !saved}
                <button id={`${id}-save`} type="button" class="control primary" disabled={blocked} onclick={() => ask('save')}>
                  <FileArchive size={16} strokeWidth={1.5} />{t('save')}
                </button>
              {/if}
            </div>
            {#if selected.length && !canRedraw}<p class="factline">{t('redrawLimit')}</p>{/if}
          {/if}
          {#if saved}
            <div class="saved-file" role="status"><strong class="ok-text">{t('saved')}</strong><p class="mono" dir="auto">{saved}</p></div>
          {/if}
        </section>

        <section class="regions stack min-w-0" aria-labelledby={`${id}-regions`}>
          <div class="actions justify-between">
            <h3 id={`${id}-regions`} class="region-heading">
              {t('regions')} <span class="subtle tabular">{wb.number(selected.length)} / {wb.number(rows.length)}</span>
            </h3>
            <button type="button" class="control" class:primary={!selected.length && imageReady && !approval}
              disabled={blocked || !imageReady || rows.length >= pictureRegionLimit} onclick={addRow}>
              <Plus size={15} strokeWidth={1.5} />{t('add')}
            </button>
          </div>
          {#if draftProblem}<p class="warning-text" role="status">{@render report(draftProblem)}</p>{/if}
          {#if rows.length === pictureRegionLimit}<p class="factline">{t('regionLimit')}</p>{/if}
          {#if !rows.length}<p class="subtle" role="status">{t(detectedEmpty ? 'noDetected' : 'noRegions')}</p>{/if}
          <div class="region-list">
            {#each rows as row, index (row.key)}
              {@const name = `${t('region')} ${wb.number(index + 1)}`}
              <fieldset class={['region-card', { included: row.selected }]} disabled={blocked}>
                <legend>{name}</legend>
                <div class="actions justify-between">
                  <label class="inline-check">
                    <input type="checkbox" checked={row.selected} onchange={(event) => editRow(row.key, { selected: event.currentTarget.checked })} />{t('include')}
                  </label>
                  <button type="button" class="control quiet" aria-label={`${t('remove')} · ${name}`}
                    onclick={() => setRows(rows.filter(({ key }) => key !== row.key))}>{t('remove')}</button>
                </div>
                <div class="coordinates">
                  {#each coords as coord (coord)}
                    <label class="field-label">
                      <span>{t(coord)}</span>
                      <input class="field mono" type="number" step="1" min={coord === 'x' || coord === 'y' ? 0 : 1}
                        max={coord === 'x' || coord === 'width' ? image.width : image.height}
                        value={Number.isFinite(row.rect[coord]) ? row.rect[coord] : ''}
                        oninput={(event) => editRow(row.key, { rect: { ...row.rect, [coord]: event.currentTarget.valueAsNumber } })} />
                    </label>
                  {/each}
                </div>
                <div class="translations">
                  <label class="field-label">
                    <span>{t('optionalSource')}</span>
                    <textarea class="field" rows="2" dir="auto" lang={pictureLanguage(wb.pair.source)} value={row.source}
                      oninput={(event) => editRow(row.key, { source: event.currentTarget.value })}></textarea>
                  </label>
                  <label class="field-label">
                    <span>{wb.text.target}</span>
                    <textarea id={`${id}-row-${row.key}`} class="field" rows="2" dir="auto" lang={pictureLanguage(wb.pair.target)} value={row.translation}
                      oninput={(event) => editRow(row.key, { translation: event.currentTarget.value })}></textarea>
                  </label>
                </div>
              </fieldset>
            {/each}
          </div>
        </section>
      </div>
    {/if}
  </div>
{/snippet}

{#if inline}
  <div class="plate plate-pad">{@render body()}</div>
{:else}
  <Window title={`${t('title')} · ${t('beta')}`} subtitle={wb.folder ? shownPath(wb.folder) : undefined} closeLabel={wb.text.close}
    {close} width={1120} locked={busy === 'save' || wb.attaching}>
    {@render body()}
  </Window>
{/if}

{#snippet report(issue: Problem)}
  {#if issue.region !== undefined}<strong>{t('region')} {wb.number(issue.region)} · </strong>{/if}{t(issue.word)}
{/snippet}

{#snippet imageCard(original: Image, view: Image | Preview, label: string, before: boolean)}
  <figure class="image-card">
    <figcaption><strong>{label}</strong><span>{before ? t('readOnly') : wb.pair.target}</span></figcaption>
    <div class="image-tray">
      <div class="image-frame" style:aspect-ratio={`${original.width} / ${original.height}`}
        style:width={`min(100%, ${original.width * 4}px, ${36 * original.width / original.height}vh, ${340 * original.width / original.height}px)`}>
        <img class:pixelated={original.width <= 128 && original.height <= 128}
          src={`data:image/png;base64,${view.png}`} alt={`${label} · ${original.file.asset}`} draggable="false"
          onload={(event) => checkImage(original, view, before, event.currentTarget)} onerror={() => checkImage(original, view, before)} />
        {#if outlines && (before ? imageReady : previewReady)}
          <div class="outlines" aria-hidden="true">
            {#each rows as row, index (row.key)}
              {@const rect = row.rect}
              {#if withinPicture(rect, original.width, original.height)}
                <span class="outline-box" class:excluded={!row.selected}
                  style:left={`${rect.x * 100 / original.width}%`} style:top={`${rect.y * 100 / original.height}%`}
                  style:width={`${rect.width * 100 / original.width}%`} style:height={`${rect.height * 100 / original.height}%`}>
                  <span class="outline-index">{wb.number(index + 1)}</span>
                </span>
              {/if}
            {/each}
          </div>
        {/if}
      </div>
    </div>
  </figure>
{/snippet}

{#snippet approvalCard(stage: Approval, original: Image)}
  <section class="approval-card stack" aria-labelledby={`${id}-approval-title`}>
    <h3 id={`${id}-approval-title`} tabindex="-1">{t(stage === 'save' ? 'saveApproval' : stage === 'analyze' ? 'analyzeApproval' : 'redrawApproval')}</h3>
    {#if stage === 'save'}
      <p>{t('saveLocal')}</p>
      <p class="mono" dir="auto">{original.file.asset}</p>
    {:else}
      <label class="field-label" for={`${id}-model`}>{t(stage === 'analyze' ? 'visionModel' : 'model')}</label>
      <div class="model-row">
        <input id={`${id}-model`} class="field mono" type="text" spellcheck="false" autocapitalize="off"
          value={stage === 'analyze' ? visionModel : redrawModel} readonly={stage === 'redraw' && wb.client.kind === 'native'}
          oninput={(event) => {
            if (stage === 'analyze') visionModel = event.currentTarget.value;
            else redrawModel = event.currentTarget.value;
            hasRights = false;
          }} />
        {#if stage === 'analyze' && wb.settings?.lead_model && modelRoute(wb.settings.lead_model, 'analyze')}
          {@const lead = wb.settings.lead_model}
          <button type="button" class="control" title={lead} onclick={() => { visionModel = lead; hasRights = false; }}>{t('useLead')}</button>
        {/if}
      </div>
      {#if !route}
        <p class="factline">{t(wb.client.kind === 'bridge' ? 'bridgeFormat' : 'modelFormat')}</p>
      {:else}
        <dl class="approval-facts">
          <dt>{t('providerAccount')}</dt><dd>{route.name} · {t(route.local ? 'loopback' : 'keychain')}</dd>
          <dt>{wb.text.calls}</dt><dd class="tabular">{wb.number(1)}</dd>
          <dt>{t('image')}</dt><dd class="mono" dir="auto">{original.file.asset} · {wb.number(original.width)} × {wb.number(original.height)} px</dd>
          <dt>{t('transfer')}</dt><dd>{t(stage === 'analyze' ? 'analyzeData' : 'redrawData')}</dd>
          {#if stage === 'redraw'}<dt>{t('regions')}</dt><dd class="tabular">{wb.number(selected.length)}</dd>{/if}
        </dl>
      {/if}
      <p class="warning-text">{t('costVaries')}</p>
      {#if stage === 'analyze' && rows.length}<p>{t('replaceNotice')}</p>{/if}
    {/if}
    <label class="check-label"><input type="checkbox" bind:checked={hasRights} />{t(stage === 'save' ? 'saveRights' : 'transferRights')}</label>
    <div class="actions justify-end">
      <button type="button" class="control" onclick={() => returnFromApproval(stage)}>{wb.text.cancel}</button>
      {#if stage === 'save'}
        <button type="button" class="control primary" disabled={!hasRights} onclick={savePicture}>{t('save')}</button>
      {:else}
        <button type="button" class="control primary" disabled={!hasRights || !route}
          onclick={confirmModel}>{t(stage === 'analyze' ? 'sendAnalyze' : 'sendRedraw')}</button>
      {/if}
    </div>
  </section>
{/snippet}

<style>
  .picture-inspector { min-width: 0; }
  .picture-inspector :is(button, select, input, textarea, summary, [tabindex='-1']):focus-visible { outline: 2px solid var(--cream); outline-offset: 1px; }
  .picture-toolbar { display: flex; flex-wrap: wrap; gap: 8px 12px; align-items: center; padding-bottom: 12px; border-bottom: 1px solid var(--line); }
  .picture-toolbar > button { margin-inline-start: auto; }
  .file-picker { display: flex; align-items: center; gap: 8px; flex: 1 1 300px; min-width: 0; }
  .file-picker > span { flex: none; color: var(--fg-muted); font-size: var(--text-xs); }
  .file-picker b { font-variant-numeric: tabular-nums; color: var(--fg-2); }
  .file-picker select { width: 100%; min-width: 0; }
  .picture-workspace { display: grid; grid-template-columns: minmax(0, 1.35fr) minmax(0, 1fr); gap: 20px; align-items: start; }
  .image-inspector, .regions { gap: 8px; }
  .asset-header { display: grid; gap: 2px; }
  .asset-name { color: var(--fg); font-size: var(--text-sm); font-weight: 600; }
  .images { display: grid; grid-auto-columns: minmax(0, 1fr); grid-auto-flow: column; gap: 1px; border: 1px solid var(--line); background: var(--line); }
  .image-card { display: grid; grid-template-rows: auto 1fr; min-width: 0; margin: 0; background: var(--bg-deep); }
  figcaption { display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap; gap: 4px; padding: 6px 10px; border-bottom: 1px solid var(--line); color: var(--fg-2); font-size: var(--text-xs); }
  figcaption span { color: var(--fg-muted); }
  .image-tray { min-height: 100px; display: grid; place-items: center; padding: 8px; }
  .image-frame { position: relative; overflow: hidden; background: var(--bg); }
  .image-frame img, .outlines { position: absolute; inset: 0; width: 100%; height: 100%; }
  .pixelated { image-rendering: pixelated; }
  .outlines { pointer-events: none; }
  .outline-box { position: absolute; border: 1px solid var(--sage); box-shadow: inset 0 0 0 1px var(--bg-deep), 0 0 0 1px var(--bg-deep); }
  .outline-box.excluded { border-color: var(--cream); border-style: dashed; }
  .outline-index { position: absolute; top: 0; left: 0; padding: 1px 4px; background: var(--sage); color: var(--on-sage); font: 600 var(--fs-xs)/1.2 var(--font-mono); }
  .excluded .outline-index { background: var(--cream); color: var(--on-cream); }
  .inline-check { display: inline-flex; gap: 6px; align-items: center; color: var(--fg-2); }
  .status-row { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; color: var(--fg-2); }
  .error-card, .saved-file { display: grid; justify-items: start; gap: 6px; padding: 10px 12px; border-inline-start: 2px solid var(--danger); background: var(--danger-soft); }
  .saved-file { border-color: var(--ok); background: var(--sage-soft); }
  .region-heading, .approval-card h3 { font-size: var(--text-sm); font-weight: 650; }
  .region-heading span { margin-inline-start: 4px; font-weight: 500; }
  .region-list { display: grid; gap: 12px; }
  .region-card { display: grid; gap: 8px; min-width: 0; padding: 4px 10px 12px; border-inline-start: 2px solid var(--line); }
  .region-card.included { border-color: var(--cream); }
  legend { padding: 0 8px 0 0; font-size: var(--text-sm); font-weight: 650; color: var(--fg-2); }
  .region-card input[type='checkbox'] { accent-color: var(--cream); }
  .coordinates, .translations { display: grid; gap: 8px; grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .coordinates { grid-template-columns: repeat(4, minmax(0, 1fr)); }
  .coordinates label, .translations label { min-width: 0; }
  .translations textarea { resize: vertical; line-height: var(--leading-body); font-size: var(--text-sm); }
  .approval-card { gap: 8px; padding: 12px; border-inline-start: 2px solid var(--warn); background: var(--bg); }
  .model-row { display: flex; flex-wrap: wrap; gap: 8px; }
  .model-row input { flex: 1 0 min(100%, 180px); }
  .approval-facts { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: 4px 12px; font-size: var(--text-xs); }
  .approval-facts dt { color: var(--fg-muted); }
  .approval-facts dd { overflow-wrap: anywhere; }
  @media (min-width: 961px) and (min-height: 700px) { .image-inspector:not(:has(.approval-card)) { position: sticky; top: 0; } }
  @media (max-width: 960px) {
    .picture-workspace { grid-template-columns: minmax(0, 1fr); gap: 16px; }
    .regions { border-top: 1px solid var(--line); padding-top: 12px; }
  }
  @media (max-width: 400px) {
    .coordinates { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .translations { grid-template-columns: minmax(0, 1fr); }
  }
</style>
