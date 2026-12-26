<script lang="ts">
  import { Check, ChevronRight, CircleAlert, Clock, LoaderCircle, Map as MapIcon, Package, Search, SlidersHorizontal, TriangleAlert, X } from '@lucide/svelte';
  import { copy as baseCopy, gameLocales } from './copy';
  import type { Flow } from './flow';
  import { flowCopy, fmt, kindLabel, problemText, withSubject } from './flowCopy';
  import { price, usd } from './flowFigures';
  import { activeOfferCost, chosenOffer, formatOfferPrice, formatOfferTime, startActionInfo } from './flowView';
  import type { Locale, MapWay, SpeechLevel, TermStyle } from './ipc';
  import { loaderLabel } from './launcherCopy';
  import LanguageSelects from './LanguageSelects.svelte';
  import { mapSources, mapStayItems, mapStayTail, unreadableChunks } from './mapCopy';
  import { modal } from './focus';
  import PackAvatar from './PackAvatar.svelte';
  import { readableModelName } from './providers';
  import RawError from './RawError.svelte';
  import ZipNote from './ZipNote.svelte';
  import { kindRows, mapWayOf, pickKind, pickPictures, pickUnit, pickWay, picturesLeftOut, unitName, unitRows } from './scope';
  import { settingsCopy } from './settingsCopy';

  let { flow, locale, onOpenAiSettings }: { flow: Flow; locale: Locale; onOpenAiSettings?: () => void } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let sc = $derived(settingsCopy[locale]);
  let start = $derived(flow.start);
  let num = $derived(new Intl.NumberFormat(locale));
  let langNames = $derived(new Intl.DisplayNames(locale, { type: 'language', fallback: 'none' }));

  let detailOpen = $state(false);
  const details = modal(() => (detailOpen = false));
  let packMenuOpen = $state(false);
  let packMenuEl = $state<HTMLElement | null>(null);
  let scopeTab = $state<'mods' | 'kinds'>('mods');
  let modQuery = $state('');
  let modPage = $state(0);
  const modPageSize = 30;

  let offer = $derived(start ? chosenOffer(start) : null);
  let active = $derived(start ? activeOfferCost(offer, start.slow) : null);
  let actionInfo = $derived(start ? startActionInfo(start, locale, t) : null);

  let packMeta = $derived.by(() => {
    if (!start) return '';
    const p = start.pack;
    return [p.version, loaderLabel(p.loader, p.minecraft), p.minecraft ? `MC ${p.minecraft}` : null].filter(Boolean).join(' · ');
  });

  let units = $derived(start ? unitRows(start.units, start.scope) : []);
  let filteredUnits = $derived.by(() => {
    const q = modQuery.trim().toLocaleLowerCase();
    if (!q) return units;
    return units.filter((row) => unitName(row.unit, locale).toLocaleLowerCase().includes(q)
      || row.unit.ids.some((id) => id.toLocaleLowerCase().includes(q)));
  });
  let shownUnits = $derived(filteredUnits.slice(modPage * modPageSize, (modPage + 1) * modPageSize));
  let kinds = $derived(start ? kindRows(start.units, start.scope) : []);
  let ways = $derived(start?.ways ?? []);
  let activeWay = $derived<MapWay>(start ? mapWayOf(start.scope) : 'copy');
  let mapPack = $derived(start?.map?.pack ?? null);
  let mapPackBusy = $derived(Boolean(start?.mapPackBusy));
  let pictureCount = $derived(start?.pictures ?? 0);
  let showPictureSwitch = $derived(pictureCount > 0 && !(start?.map && activeWay === 'pack'));
  let picturesBlind = $derived(Boolean(offer?.blind && showPictureSwitch));
  let showSwitchPlate = $derived(Boolean(start && (showPictureSwitch || offer?.slow || (start.apply !== null && ways.length === 0) || start.share !== null)));
  let picturesOn = $derived(start ? !picturesLeftOut(start.scope) : true);
  let picturesLabel = $derived(start?.map ? t.switchPicturesLabel : t.switchPackPicturesLabel);
  let picturesMeta = $derived(
    picturesBlind
      ? fmt(start?.map ? t.switchPicturesBlindMeta : t.switchPackPicturesBlindMeta, { n: num.format(pictureCount) })
      : start?.map
        ? fmt(picturesOn ? t.switchPicturesMeta : t.switchPicturesOffMeta, { n: num.format(pictureCount) })
        : fmt(picturesOn ? t.switchPackPicturesMeta : t.switchPackPicturesOffMeta, { n: num.format(pictureCount) }),
  );
  let pictureReader = $derived(!picturesBlind && picturesOn ? (offer?.models.pictures || '') : '');
  let betterReader = $derived((picturesBlind || pictureReader) && offer?.betterReader ? offer.betterReader : null);
  let readerName = $derived(pictureReader ? readableModelName(pictureReader) : '');
  let betterName = $derived(betterReader ? readableModelName(betterReader) : '');

  function langLabel(code: string): string {
    return Object.hasOwn(gameLocales, code) ? langNames.of(gameLocales[code]!) ?? code : code;
  }

  function presetTitle(preset: 'quick' | 'balanced' | 'best'): string {
    return preset === 'quick' ? t.presetQuick : preset === 'balanced' ? t.presetBalanced : t.presetBest;
  }

  function presetDesc(preset: 'quick' | 'balanced' | 'best'): string {
    return preset === 'quick' ? t.presetQuickDesc : preset === 'balanced' ? t.presetBalancedDesc : t.presetBestDesc;
  }

  function onPrimary() {
    if (!actionInfo) return;
    if (actionInfo.ctaKind === 'connect-ai') { flow.go('connect'); return; }
    if (actionInfo.ctaKind === 'restore-scope') { void flow.setScope({}); return; }
    void flow.begin();
  }

  function onWindowPointerDown(event: PointerEvent) {
    if (!packMenuOpen) return;
    if (packMenuEl && event.target instanceof Node && !packMenuEl.contains(event.target)) {
      packMenuOpen = false;
    }
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (packMenuOpen && event.key === 'Escape') {
      event.stopPropagation();
      packMenuOpen = false;
    }
  }

  function pickMapPack(zip: boolean) {
    packMenuOpen = false;
    void flow.chooseMapPack?.(zip);
  }

  const speechLevels: SpeechLevel[] = ['auto', 'polite', 'banmal', 'hage'];
  const termStyles: TermStyle[] = ['auto', 'translate', 'transliterate'];
</script>

<svelte:window onpointerdown={onWindowPointerDown} onkeydown={onWindowKeydown} />

{#if start && actionInfo}
  <main class="stage-wrap is-centered">
    <div class="split-stage stage-enter">
      <!-- Left column: pack identity (once), quiet map pack line, headline with fact, scan facts, single sage CTA, exact USD cap -->
      <section class="split-left">
        <div class="pack-head-group">
          <div class="pack-anchor">
            <PackAvatar name={start.pack.name} icon={start.pack.icon} map={start.pack.map} size="lg" />
            <div class="pack-anchor-text">
              <span class="pack-anchor-name name-original" title={start.pack.name}>{start.pack.name}</span>
              <span class="fact-line">
                {#if packMeta}<span>{packMeta}</span><span class="fact-dot" aria-hidden="true"></span>{/if}
                <span>{langLabel(start.source)} → {langLabel(start.target)}</span>
              </span>
            </div>
          </div>

          {#if start.map}
            <div class="map-pack-line" bind:this={packMenuEl}>
              <span class="map-pack-info">
                {#if mapPackBusy}
                  <LoaderCircle size={13} class="spin" aria-hidden="true" />
                  <span>{t.mapPackChecking}</span>
                {:else if mapPack}
                  <Package size={13} aria-hidden="true" />
                  <span class="map-pack-kind">{mapPack.chosen ? t.mapPackChosen : t.mapPackIncluded}</span>
                  <span class="fact-dot" aria-hidden="true"></span>
                  <span class="map-pack-name name-original" title={mapPack.name}>{mapPack.name}</span>
                  {#if !mapPack.fits}
                    <span class="map-pack-mismatch">{t.mapPackOtherVersion}</span>
                  {/if}
                {:else}
                  <Package size={13} aria-hidden="true" />
                  <span>{t.mapPackNone}</span>
                {/if}
              </span>

              {#if !mapPackBusy}
                <span class="map-pack-actions">
                  <button
                    type="button"
                    class="quiet-link"
                    aria-expanded={packMenuOpen}
                    aria-haspopup="dialog"
                    disabled={start.blocked === 'starting'}
                    onclick={() => (packMenuOpen = !packMenuOpen)}
                  >
                    {mapPack ? t.mapPackReplace : t.mapPackAdd}
                  </button>
                  {#if mapPack?.chosen}
                    <span class="fact-dot" aria-hidden="true"></span>
                    <button
                      type="button"
                      class="quiet-link"
                      disabled={start.blocked === 'starting'}
                      onclick={() => { packMenuOpen = false; void flow.clearMapPack?.(); }}
                    >
                      {t.mapPackClear}
                    </button>
                  {/if}
                </span>
              {/if}

              {#if packMenuOpen}
                <div class="map-pack-popover" role="dialog" aria-label={t.mapPackPickTitle}>
                  <button type="button" class="map-pack-option" onclick={() => pickMapPack(true)}>
                    <strong>ZIP</strong>
                    <span>{t.mapPackZipDesc}</span>
                  </button>
                  <button type="button" class="map-pack-option" onclick={() => pickMapPack(false)}>
                    <strong>{t.mapPackFolder}</strong>
                    <span>{t.mapPackFolderDesc}</span>
                  </button>
                </div>
              {/if}
            </div>
          {/if}
        </div>

        <h1 class="hero-title">{actionInfo.headline}</h1>

        <!-- Scan facts directly on Start (zero interstitial pages) -->
        <ul class="fact-stack">
          {#if start.kept > 0}
            <li><Check size={15} class="ok-text" aria-hidden="true" /><span>{fmt(t.factKept, { n: num.format(start.kept) })}</span></li>
          {/if}
          {#if start.remembered > 0}
            <li><Check size={15} class="ok-text" aria-hidden="true" /><span>{fmt(t.factRemembered, { n: num.format(start.remembered) })}</span></li>
          {/if}
          {#if start.existing > 0}
            <li><Check size={15} class="ok-text" aria-hidden="true" /><span>{fmt(t.factExisting, { n: num.format(start.existing) })}</span></li>
          {/if}
          {#if start.leftOut.lines > 0}
            <li>
              <SlidersHorizontal size={15} class="subtle" aria-hidden="true" />
              <span>
                {start.leftOut.mods > 0
                  ? fmt(t.factLeftOutMods, { mods: num.format(start.leftOut.mods), lines: num.format(start.leftOut.lines) })
                  : fmt(t.factLeftOutLines, { lines: num.format(start.leftOut.lines) })}
              </span>
            </li>
          {/if}
          {#if start.kinds.length > 0 && !start.map}
            <li class="kind-summary">
              {#each start.kinds.slice(0, 4) as item, idx (item.kind)}
                {#if idx > 0}<span class="fact-dot" aria-hidden="true"></span>{/if}
                <span>{kindLabel(item.kind, base)} {num.format(item.lines)}</span>
              {/each}
            </li>
          {/if}
          {#if start.map}
            {@const srcList = mapSources(start.map, locale)}
            {@const badChunks = unreadableChunks(start.map)}
            {#if srcList.length > 0}
              <li class="kind-summary">
                {#each srcList.slice(0, 4) as item, idx (item.label)}
                  {#if idx > 0}<span class="fact-dot" aria-hidden="true"></span>{/if}
                  <span>{item.label} {num.format(item.count)}</span>
                {/each}
              </li>
            {/if}
            {#if start.map.left.length > 0}
              <li><TriangleAlert size={15} class="warning-text" aria-hidden="true" /><span>{fmt(t.factMapProtected, { n: num.format(start.map.left.length) })}</span></li>
            {/if}
            {#if badChunks > 0}
              <li><TriangleAlert size={15} class="warning-text" aria-hidden="true" /><span>{fmt(t.factMapChunks, { n: num.format(badChunks) })}</span></li>
            {/if}
          {/if}
        </ul>

        {#if start.pack.zip?.missingMods}<ZipNote missing={start.pack.zip.missingMods} {locale} />{/if}

        {#if start.unreadable.length > 0}
          <details class="unreadable-box">
            <summary><TriangleAlert size={15} class="warning-text" aria-hidden="true" />{fmt(t.factUnreadable, { n: num.format(start.unreadable.length) })}</summary>
            <ul class="mono">
              {#each start.unreadable.slice(0, 30) as path (path)}<li>{path}</li>{/each}
            </ul>
          </details>
        {/if}

        {#if start.behind}
          <div class="notice-box is-info">
            <Clock size={18} class="info-ic" aria-hidden="true" />
            <div class="notice-box-body">
              <span class="notice-box-sub">{fmt(t.factBehind, { pack: start.behind.pack.name })}</span>
            </div>
          </div>
        {/if}

        {#if start.problem}
          <div class="notice-box is-danger" role="alert">
            <CircleAlert size={18} class="danger-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{problemText(start.problem.code, t)}</strong>
              <RawError detail={start.problem.detail} label={t.rawDetails} />
            </div>
          </div>
        {/if}

        <div class="commit-block">
          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-primary" disabled={actionInfo.disabled} onclick={onPrimary}>
              {#if start.blocked === 'counting' || start.blocked === 'starting'}
                <LoaderCircle size={17} class="spin" aria-hidden="true" />
              {/if}
              {actionInfo.ctaLabel}
            </button>
            {#if start.blocked === 'limit_unpriced'}
              <button type="button" class="btn btn-secondary" onclick={() => flow.go('connect')}>{t.fix_choose_ai}</button>
            {/if}
            <button type="button" class="btn btn-ghost" onclick={() => (detailOpen = true)}>
              <SlidersHorizontal size={16} aria-hidden="true" />{t.detailsBtn}
            </button>
          </div>
          {#if actionInfo.note}
            <p class={['action-note', { 'warning-text': start.blocked === 'limit_unpriced' }]}>{actionInfo.note}</p>
          {/if}
        </div>
      </section>

      <!-- Right column: map output ways (if map) + presets (carrying local price & duration once) + switches -->
      <section class="split-right">
        {#if ways.length > 0}
          <div class="way-grid" role="radiogroup" aria-label={t.wayGroupLabel}>
            {#each ways as item (item.way)}
              {@const isPack = item.way === 'pack'}
              {@const blocked = item.blocked !== null}
              {@const selected = !blocked && activeWay === item.way}
              {@const stayItems = mapStayItems(item.stays, locale)}
              {@const shownStays = stayItems.slice(0, 4)}
              {@const stayTail = mapStayTail(stayItems, locale, 4)}
              {@const stayFull = stayItems.map((entry) => entry.text).join(' · ')}
              {@const coversAll = isPack && !blocked && stayItems.length === 0}
              <button
                type="button"
                role="radio"
                aria-checked={selected}
                aria-disabled={blocked}
                disabled={blocked || start.blocked === 'starting'}
                class={['way-card', { 'is-selected': selected, 'is-blocked': blocked }]}
                onclick={() => { if (!blocked && activeWay !== item.way) void flow.setScope(pickWay(start.scope, item.way)); }}
              >
                <div class="way-head">
                  <span class={['way-icon', { 'is-selected': selected }]} aria-hidden="true">
                    {#if isPack}<Package size={16} strokeWidth={1.9} />{:else}<MapIcon size={16} strokeWidth={1.9} />{/if}
                  </span>
                  <div class="way-head-end">
                    {#if coversAll}
                      <span class="pill pill-sage">{t.wayCoversAll}</span>
                    {/if}
                    {#if !blocked}
                      <span class="way-radio" aria-hidden="true"></span>
                    {/if}
                  </div>
                </div>

                <div class="way-identity">
                  <strong class="way-title">{isPack ? t.wayPackTitle : t.wayCopyTitle}</strong>
                  <span class="way-outcome">{isPack ? t.wayPackOutcome : t.wayCopyOutcome}</span>
                </div>

                <div class="way-lines">
                  {fmt(t.wayTranslateLines, { n: num.format(item.lines) })}
                </div>

                {#if blocked}
                  <div class="way-foot is-muted">{t.wayPackEmpty}</div>
                {:else if stayItems.length > 0}
                  <div class="way-stays" title={stayFull}>
                    <span class="way-stays-head">{t.wayStaysLabel}</span>
                    <span class="way-stays-list">
                      {#each shownStays as entry, sIdx (entry.key)}
                        {#if sIdx > 0}<span class="stay-sep" aria-hidden="true">·</span>{/if}
                        <span class="stay-token">{entry.text}</span>
                      {/each}
                      {#if stayTail}
                        <span class="stay-token stay-tail">{stayTail}</span>
                      {/if}
                    </span>
                  </div>
                {:else if isPack}
                  <div class="way-foot is-ok">
                    <Check size={13} strokeWidth={2.4} aria-hidden="true" />
                    <span>{t.wayNoStays}</span>
                  </div>
                {:else}
                  <div class="way-foot is-muted">{t.wayAllMap}</div>
                {/if}
              </button>
            {/each}
          </div>
        {/if}

        {#if start.offers === null}
          <div class="plate plate-pad loading-offers" role="status">
            <LoaderCircle size={18} class="spin" aria-hidden="true" />
            <span>{t.detailLoadingOffers}</span>
          </div>
        {:else if start.offers.length > 0}
          <div class={['choice-stack', { 'is-recounting': start.blocked === 'counting' }]} role="radiogroup" aria-label={t.startCtaFresh}>
            {#each start.offers as item (item.preset)}
              {@const selected = start.chosen === item.preset}
              {@const activeItem = activeOfferCost(item, start.slow && selected)}
              {@const priced = activeItem ? formatOfferPrice(activeItem.cost, locale, t) : null}
              {@const timeStr = activeItem ? formatOfferTime(activeItem.minutes, locale, t) : ''}
              <button
                type="button"
                role="radio"
                aria-checked={selected}
                class={['choice-card', { 'is-selected': selected }]}
                onclick={() => flow.choose(item.preset)}
              >
                <div class="choice-main">
                  <span class="choice-radio" aria-hidden="true"></span>
                  <div class="choice-text">
                    <div class="choice-title-row">
                      <span class="choice-title">{presetTitle(item.preset)}</span>
                      {#if item.preset === 'balanced'}
                        <span class="pill pill-sage">{t.recommendedTag}</span>
                      {/if}
                    </div>
                    <span class="choice-sub">{presetDesc(item.preset)}</span>
                  </div>
                </div>
                {#if priced}
                  <div class="choice-right">
                    <span class="choice-price">{priced.primary}</span>
                    <span class="choice-time">
                      {priced.secondary && activeItem?.cost.payer.kind === 'plan'
                        ? `${priced.secondary} · ${timeStr}`
                        : timeStr}
                    </span>
                  </div>
                {/if}
              </button>
            {/each}
          </div>
        {/if}

        {#if showSwitchPlate}
          <div class="plate-list">
            {#if showPictureSwitch}
              <div class={['switch-row', { 'is-blind': picturesBlind }]}>
                <div class="switch-info">
                  <span class="switch-label">{picturesLabel}</span>
                  <span class="switch-meta">{picturesMeta}</span>
                  {#if picturesBlind}
                    <span class="blind-hint">
                      {#if betterName && betterReader && flow.setPicturesModel}
                        <span>{fmt(t.picturesBlindSuggest, { better: betterName })}</span>
                        <span aria-hidden="true">·</span>
                        <button
                          type="button"
                          class="quiet-link blind-ai-link"
                          disabled={start.blocked === 'counting' || start.blocked === 'starting'}
                          onclick={() => void flow.setPicturesModel?.(betterReader)}
                        >
                          {t.picturesReaderSwitch}
                        </button>
                      {:else}
                        <span>{t.picturesVisionHint}</span>
                        {#if onOpenAiSettings}
                          <button type="button" class="quiet-link blind-ai-link" onclick={() => onOpenAiSettings()}>
                            {t.ctaChangeAi}
                          </button>
                        {/if}
                      {/if}
                    </span>
                  {:else if readerName}
                    <span class="reader-hint">
                      <span>
                        {betterName
                          ? fmt(t.picturesReaderSuggest, { reader: withSubject(readerName, locale), better: betterName })
                          : fmt(t.picturesReaderLine, { reader: withSubject(readerName, locale) })}
                      </span>
                      {#if betterReader && flow.setPicturesModel}
                        <button
                          type="button"
                          class="quiet-link blind-ai-link"
                          disabled={start.blocked === 'counting' || start.blocked === 'starting'}
                          onclick={() => void flow.setPicturesModel?.(betterReader)}
                        >
                          {t.picturesReaderSwitch}
                        </button>
                      {/if}
                    </span>
                  {/if}
                </div>
                <button type="button" class="switch-btn" role="switch" aria-label={picturesLabel}
                  aria-checked={picturesBlind ? false : picturesOn}
                  disabled={picturesBlind || start.blocked === 'counting' || start.blocked === 'starting'}
                  onclick={() => void flow.setScope(pickPictures(start.scope, picturesOn))}></button>
              </div>
            {/if}

            {#if offer?.slow}
              {@const slowPrice = formatOfferPrice(offer.slow.cost, locale, t).primary}
              {@const slowTime = formatOfferTime(offer.slow.minutes, locale, t)}
              <div class="switch-row">
                <div class="switch-info">
                  <span class="switch-label">{t.slowToggle}</span>
                  <span class="switch-meta">{fmt(t.slowMeta, { price: slowPrice, time: slowTime })}</span>
                </div>
                <button type="button" class="switch-btn" role="switch" aria-label={t.slowToggle}
                  aria-checked={start.slow} onclick={() => flow.setSlow(!start.slow)}></button>
              </div>
            {/if}

            {#if start.apply !== null && ways.length === 0}
              <div class="switch-row">
                <div class="switch-info">
                  <span class="switch-label">{start.map ? t.switchApplyMapLabel : t.switchApply}</span>
                  <span class="switch-meta">{start.map ? t.switchApplyMapMeta : t.switchApplyMeta}</span>
                </div>
                <button type="button" class="switch-btn" role="switch" aria-label={start.map ? t.switchApplyMapLabel : t.switchApply}
                  aria-checked={start.map ? true : start.apply} disabled={Boolean(start.map)}
                  onclick={() => flow.setApply(!start.apply)}></button>
              </div>
            {/if}

            {#if start.share !== null}
              <div class="switch-row">
                <div class="switch-info">
                  <span class="switch-label">{t.switchShare}</span>
                  <span class="switch-meta">{t.switchShareMeta}</span>
                </div>
                <button type="button" class="switch-btn" role="switch" aria-label={t.switchShare}
                  aria-checked={start.share} onclick={() => flow.setShare(!start.share)}></button>
              </div>
            {/if}
          </div>
        {/if}
      </section>
    </div>
  </main>

  {#if detailOpen}
    <dialog class="scrim" aria-label={t.detailSheetTitle} {@attach details}
      onpointerdown={(event) => { if (event.target === event.currentTarget) detailOpen = false; }}>
      <div class="drawer is-wide">
        <header class="drawer-head">
          <h2 class="drawer-title">{t.detailSheetTitle}</h2>
          <button type="button" class="icon-control quiet" aria-label={base.close} onclick={() => (detailOpen = false)}>
            <X size={18} />
          </button>
        </header>

        <div class="drawer-body">
          <!-- Cost section showing BOTH local currency estimate and exact US dollars -->
          {#if active}
            {@const c = active.cost}
            <section class="detail-group">
              <h3 class="detail-heading">{t.detailCostSection}</h3>
              <div class="plate-list">
                <div class="kv-row">
                  <span class="kv-key">{base.estimate}</span>
                  <span class="kv-val">
                    {#if c.unpriced}
                      {t.priceUnknown} ({c.unpriced})
                    {:else if c.usd}
                      {@const p = price(c.usd, locale)}
                      {fmt(t.detailCostBoth, { about: p.about, usd: p.usd })}
                    {:else}
                      {formatOfferPrice(c, locale, t).primary}
                    {/if}
                  </span>
                </div>
                {#if c.capUsd != null}
                  <div class="kv-row">
                    <span class="kv-key">{sc.budget}</span>
                    <span class="kv-val">{fmt(t.detailCapExact, { cap: usd(c.capUsd) })}</span>
                  </div>
                {/if}
                <div class="kv-row">
                  <span class="kv-key">{t.detailAiSection}</span>
                  <span class="kv-val mono">{offer?.models.translate ?? '—'}</span>
                </div>
              </div>
            </section>
          {/if}

          <!-- Language & Tone -->
          <section class="detail-group">
            <h3 class="detail-heading">{t.detailLangSection}</h3>
            <div class="plate-list">
              <LanguageSelects {flow} source={start.source} target={start.target} {locale} />
              <div class="kv-row">
                <label class="kv-key" for="start-speech">{sc.speech}</label>
                <select id="start-speech" class="select-input" value={start.speech}
                  onchange={(event) => void flow.setTone(event.currentTarget.value as SpeechLevel, start.terms)}>
                  {#each speechLevels as level (level)}
                    <option value={level}>{sc[level]}</option>
                  {/each}
                </select>
              </div>
              <div class="kv-row">
                <label class="kv-key" for="start-terms">{sc.termStyle}</label>
                <select id="start-terms" class="select-input" value={start.terms}
                  onchange={(event) => void flow.setTone(start.speech, event.currentTarget.value as TermStyle)}>
                  {#each termStyles as style (style)}
                    <option value={style}>{sc[style]}</option>
                  {/each}
                </select>
              </div>
            </div>
          </section>

          <!-- Scope picker -->
          {#if start.units.length > 0}
            <section class="detail-group">
              <div class="scope-head">
                <h3 class="detail-heading">{t.detailScopeSection}</h3>
                <div class="chip-row">
                  <button type="button" class={['chip-btn', { 'is-active': scopeTab === 'mods' }]} onclick={() => (scopeTab = 'mods')}>
                    {base.byMod} ({num.format(units.length)})
                  </button>
                  <button type="button" class={['chip-btn', { 'is-active': scopeTab === 'kinds' }]} onclick={() => (scopeTab = 'kinds')}>
                    {base.byKind} ({num.format(kinds.length)})
                  </button>
                </div>
              </div>

              {#if scopeTab === 'mods'}
                <div class="scope-search">
                  <Search size={15} aria-hidden="true" />
                  <input type="search" class="text-input" bind:value={modQuery} oninput={() => (modPage = 0)} placeholder={base.findMod} aria-label={base.findMod} />
                </div>
                <div class="plate-list">
                  {#each shownUnits as row (row.unit.root + row.unit.ids.join(','))}
                    {@const included = row.out !== 'all'}
                    <label class="scope-row">
                      <input type="checkbox" checked={included} disabled={row.held}
                        onchange={(event) => void flow.setScope(pickUnit(start.units, start.scope, row.unit, !event.currentTarget.checked))} />
                      <span class="scope-name name-original">{unitName(row.unit, locale)}</span>
                      <span class="fact-line">{num.format(row.lines)}</span>
                    </label>
                  {/each}
                </div>
                {#if filteredUnits.length > modPageSize}
                  <div class="scope-pager">
                    <button type="button" class="btn btn-sm btn-secondary" disabled={modPage === 0} onclick={() => (modPage -= 1)}>{base.previous}</button>
                    <span class="fact-line">{modPage + 1} / {Math.ceil(filteredUnits.length / modPageSize)}</span>
                    <button type="button" class="btn btn-sm btn-secondary" disabled={(modPage + 1) * modPageSize >= filteredUnits.length} onclick={() => (modPage += 1)}>{base.next}</button>
                  </div>
                {/if}
              {:else}
                <div class="plate-list">
                  {#each kinds as row (row.kind)}
                    <label class="scope-row">
                      <input type="checkbox" checked={row.out !== 'all'}
                        onchange={(event) => void flow.setScope(pickKind(start.scope, row.kind, !event.currentTarget.checked))} />
                      <span class="scope-name">{kindLabel(row.kind, base)}</span>
                      <span class="fact-line">{num.format(row.lines)}</span>
                    </label>
                  {/each}
                </div>
              {/if}
            </section>
          {/if}
        </div>

        <footer class="drawer-foot">
          <span class="fact-line">{fmt(t.detailFooterLines, { lines: num.format(start.lines) })}</span>
          <button type="button" class="btn btn-primary" onclick={() => (detailOpen = false)}>{base.close}</button>
        </footer>
      </div>
    </dialog>
  {/if}
{/if}

<style>
  .pack-head-group { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .pack-anchor { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .pack-anchor-text { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .pack-anchor-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .map-pack-line {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    min-width: 0;
  }
  .map-pack-info {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 6px;
    min-width: 0;
    max-width: 100%;
  }
  .map-pack-info :global(svg) { flex: none; color: var(--fg-subtle); }
  .map-pack-kind { color: var(--fg-muted); white-space: nowrap; }
  .map-pack-name {
    color: var(--fg-2);
    font-weight: 560;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 24ch;
  }
  .map-pack-mismatch {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: var(--radius-control);
    background: var(--warn-soft);
    color: var(--warn);
    font-weight: 600;
    white-space: nowrap;
  }
  .map-pack-actions { display: inline-flex; align-items: center; gap: 6px; flex: none; }
  .quiet-link {
    display: inline-flex;
    align-items: center;
    min-height: 28px;
    padding: 0 4px;
    border-radius: var(--radius-control);
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--fg-2);
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    text-underline-offset: 3px;
    transition: color 140ms ease, background-color 140ms ease;
  }
  .quiet-link:hover:not(:disabled) { color: var(--fg); background: var(--surface); }
  .map-pack-popover {
    position: absolute;
    inset: calc(100% + 6px) auto auto 0;
    z-index: 20;
    width: 240px;
    padding: 6px;
    border-radius: var(--radius-pop);
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: var(--shadow-pop);
    display: flex;
    flex-direction: column;
    gap: 4px;
    transform-origin: top left;
    animation: popIn 160ms var(--ease-ui) both;
  }
  @keyframes popIn {
    from { opacity: 0; transform: scale(0.96) translateY(-2px); }
    to { opacity: 1; transform: scale(1) translateY(0); }
  }
  .map-pack-option {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 10px 12px;
    border-radius: var(--radius-control);
    min-height: 44px;
    transition: background-color 140ms ease;
  }
  .map-pack-option:hover { background: var(--surface-2); }
  .map-pack-option strong { font-size: var(--fs-sm); color: var(--fg); }
  .map-pack-option span { font-size: var(--fs-xs); color: var(--fg-muted); }
  .fact-stack { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .fact-stack li { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: var(--fs-sm); color: var(--fg-2); font-variant-numeric: tabular-nums; }
  .kind-summary { color: var(--fg-muted); font-size: var(--fs-xs); gap: 6px 8px; }
  .unreadable-box { font-size: var(--fs-xs); color: var(--fg-muted); }
  .unreadable-box summary { display: inline-flex; align-items: center; gap: 6px; min-height: 36px; cursor: pointer; color: var(--warn); }
  .unreadable-box ul { margin: 4px 0 0; padding-inline-start: 20px; max-height: 140px; overflow: auto; }
  .commit-block { display: flex; flex-direction: column; gap: 8px; }
  .loading-offers { display: flex; align-items: center; gap: 12px; color: var(--fg-2); }
  .notice-box :global(.info-ic) { color: var(--info); flex: none; margin-top: 2px; }
  .detail-group { display: flex; flex-direction: column; gap: 10px; }
  .detail-heading { margin: 0; font-size: var(--fs-sm); font-weight: 650; color: var(--fg-2); }
  .scope-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
  .scope-search { position: relative; display: flex; align-items: center; }
  .scope-search :global(svg) { position: absolute; inset-inline-start: 12px; color: var(--fg-subtle); pointer-events: none; }
  .scope-search .text-input { padding-inline-start: 36px; min-height: 40px; }
  .scope-row { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 12px; padding: 10px 14px; min-height: 48px; cursor: pointer; }
  .scope-row:hover { background: var(--surface-2); }
  .scope-name { font-size: var(--fs-sm); color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .scope-pager { display: flex; align-items: center; justify-content: space-between; gap: 8px; }

  /* Map output way cards — distinct outcome picker above presets, ready for 2 or 3 ways */
  .way-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 10px;
  }
  .way-card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 14px 15px;
    border-radius: var(--radius-stage);
    background: var(--surface);
    border: 1px solid var(--line);
    text-align: start;
    transition: background-color 160ms ease, border-color 160ms ease, transform 160ms var(--ease-ui);
  }
  .way-card:hover:not(:disabled) {
    background: var(--surface-2);
    border-color: var(--line-strong);
  }
  .way-card:active:not(:disabled) { transform: scale(0.985); }
  .way-card.is-selected {
    background: var(--sage-soft);
    border-color: var(--sage);
  }
  .way-card.is-selected :global(.pill-sage) {
    background: var(--surface);
    border: 1px solid color-mix(in srgb, var(--ok) 36%, transparent);
  }
  .way-card.is-blocked {
    border-style: dashed;
    border-color: var(--line);
    background: var(--bg-deep);
    cursor: not-allowed;
  }
  .way-card.is-blocked .way-icon { opacity: 0.65; }
  .way-card.is-blocked .way-title { color: var(--fg-2); }
  .way-card.is-blocked .way-outcome { color: var(--fg-muted); }
  .way-card.is-blocked .way-foot { color: var(--fg-2); }
  .way-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .way-icon {
    width: 30px;
    height: 30px;
    border-radius: var(--radius-control);
    display: grid;
    place-items: center;
    background: var(--surface-2);
    color: var(--fg-2);
    flex: none;
  }
  .way-icon.is-selected {
    background: var(--sage);
    color: var(--on-sage);
  }
  .way-head-end { display: inline-flex; align-items: center; gap: 8px; }
  .way-radio {
    width: 18px;
    height: 18px;
    border-radius: var(--radius-full);
    border: 2px solid var(--line-strong);
    display: grid;
    place-items: center;
    flex: none;
    transition: border-color 160ms ease, background-color 160ms ease;
  }
  .way-card.is-selected .way-radio { border-color: var(--sage); background: var(--sage); }
  .way-card.is-selected .way-radio::after {
    content: '';
    width: 7px;
    height: 7px;
    border-radius: var(--radius-full);
    background: var(--on-sage);
  }
  .way-identity { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .way-title { font-size: var(--fs-md); font-weight: 700; color: var(--fg); line-height: 1.25; }
  .way-outcome { font-size: var(--fs-xs); color: var(--fg-2); line-height: 1.35; }
  .way-lines {
    font-size: var(--fs-base);
    font-weight: 700;
    color: var(--fg);
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.01em;
  }
  .way-card.is-blocked .way-lines { color: var(--fg-muted); font-weight: 600; }
  .way-stays {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-top: auto;
    padding: 7px 9px;
    border-radius: var(--radius-control);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
    font-variant-numeric: tabular-nums;
  }
  .way-card.is-selected .way-stays {
    background: color-mix(in srgb, var(--bg-deep) 82%, var(--surface));
    border-color: color-mix(in srgb, var(--sage) 28%, var(--line));
  }
  .way-stays-head { font-weight: 650; color: var(--warn); line-height: 1.25; }
  .way-stays-list { display: flex; flex-wrap: wrap; align-items: baseline; column-gap: 5px; row-gap: 2px; color: var(--fg-2); line-height: 1.35; }
  .stay-token { white-space: nowrap; }
  .stay-sep { color: var(--fg-faint); }
  .stay-tail { color: var(--fg-muted); }
  .way-foot {
    margin-top: auto;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--fs-xs);
    line-height: 1.35;
  }
  .way-foot.is-ok { color: var(--ok); font-weight: 600; }
  .way-foot.is-muted { color: var(--fg-muted); }
  .choice-stack.is-recounting { opacity: 0.65; transition: opacity 150ms ease; }
  .switch-row.is-blind .switch-label { color: var(--fg-muted); }
  .switch-row.is-blind .switch-meta { color: var(--warn); }
  .switch-row.is-blind .switch-btn:disabled { opacity: 0.45; cursor: not-allowed; }
  .blind-hint,
  .reader-hint {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 6px;
    margin-top: 2px;
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    line-height: 1.4;
  }
  .blind-ai-link {
    min-height: 22px;
    padding: 0 3px;
    margin-inline-start: -3px;
  }
  .blind-ai-link:hover:not(:disabled) { background: var(--surface-2); }
  @media (prefers-reduced-motion: reduce) {
    .way-card:active:not(:disabled) { transform: none; }
    .map-pack-popover { animation: none; }
  }
</style>
