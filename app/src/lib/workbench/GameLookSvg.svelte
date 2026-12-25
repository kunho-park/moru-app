<script lang="ts">
  import type { Locale, Look, LookLine, LookSpan } from './ipc';
  import {
    bossBarNotches,
    bossBarPalette,
    lookDisplaySize,
    lookGenerationLabel,
    lookValueLabel,
    measureLineWidth,
    signWoodPalette,
    spanTextFit,
  } from './mapLooks';

  let {
    look,
    locale,
    maxWidth = 480,
    maxHeight = 360,
    fixedZoom = null,
    fixedViewW = null,
    activeRow = null,
    onScale,
  }: {
    look: Look;
    locale: Locale;
    maxWidth?: number;
    maxHeight?: number;
    fixedZoom?: number | null;
    fixedViewW?: number | null;
    activeRow?: number | null;
    onScale?: (zoom: number) => void;
  } = $props();

  const uid = $props.id();
  const OBF_GLYPHS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789#@%&?$*+=~';
  const OUTLINE_OFFSETS = [
    [-1, -1], [0, -1], [1, -1],
    [-1, 0], [1, 0],
    [-1, 1], [0, 1], [1, 1],
  ] as const;

  let reducedMotion = $state(false);
  let scrambleTick = $state(0);

  let size = $derived.by(() => {
    const computed = lookDisplaySize(look, maxWidth, maxHeight);
    const viewW = fixedViewW != null ? Math.max(computed.viewW, fixedViewW) : computed.viewW;
    const zoom = fixedZoom ?? computed.zoom;
    if (fixedZoom == null && fixedViewW == null) return computed;
    return {
      ...computed,
      viewW,
      zoom,
      width: Math.max(1, Math.round(viewW * zoom)),
      height: Math.max(1, Math.round(computed.viewH * zoom)),
    };
  });

  $effect(() => {
    onScale?.(size.zoom);
  });

  function hasObfuscatedLook(target: Look): boolean {
    const check = (line: LookLine | null | undefined) =>
      Boolean(line?.spans.some(s => s.obfuscated) || line?.cut?.some(s => s.obfuscated));
    switch (target.kind) {
      case 'sign': return target.lines.some(check);
      case 'book': return check(target.title) || check(target.author) || target.lines.some(check) || Boolean(target.over?.some(check));
      case 'item': return check(target.name) || target.lore.some(check);
      case 'display':
      case 'chat':
      case 'tooltip':
      case 'text':
        return target.lines.some(check);
      case 'name':
      case 'action_bar':
      case 'boss_bar':
        return check(target.line);
      case 'title': return check(target.title) || check(target.subtitle);
      case 'sidebar': return check(target.title) || target.entries.some(e => check(e.name) || check(e.score));
      case 'dialog':
        return check(target.title)
          || target.body.some(b => b.lines.some(check))
          || target.inputs.some(i => check(i.label) || Boolean(i.options?.some(check)))
          || target.buttons.some(b => check(b.label) || Boolean(b.tooltip?.some(check)))
          || check(target.exit?.label);
      case 'advancement':
        return target.title.some(check) || target.description.some(check);
    }
  }

  $effect(() => {
    if (typeof window === 'undefined') return;
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)');
    reducedMotion = mq.matches;
    const onChange = () => { reducedMotion = mq.matches; };
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  });

  $effect(() => {
    if (!hasObfuscatedLook(look) || reducedMotion) return;
    const timer = setInterval(() => { scrambleTick = (scrambleTick + 1) % 997; }, 85);
    return () => clearInterval(timer);
  });

  /** Minecraft drop shadow color: each RGB channel quartered. */
  function shadowColor(hex: string): string {
    const clean = hex.replace('#', '');
    if (clean.length < 6) return '#1a1a1a';
    const r = Math.floor(parseInt(clean.slice(0, 2), 16) / 4);
    const g = Math.floor(parseInt(clean.slice(2, 4), 16) / 4);
    const b = Math.floor(parseInt(clean.slice(4, 6), 16) / 4);
    return `#${r.toString(16).padStart(2, '0')}${g.toString(16).padStart(2, '0')}${b.toString(16).padStart(2, '0')}`;
  }

  function scrambleText(text: string, seed: number): string {
    const chars = [...text];
    const offset = reducedMotion ? 13 : scrambleTick;
    return chars.map((ch, idx) => {
      if (ch === ' ' || ch === '\t') return ch;
      const pick = (offset * 5 + seed * 11 + idx * 7) % OBF_GLYPHS.length;
      return OBF_GLYPHS[pick]!;
    }).join('');
  }

  /** Split a LookLine's spans into absolute-positioned spans vs flowing fallback spans when x is null. */
  function positionSpans(spans: readonly LookSpan[]): { span: LookSpan; x: number | null; fitWidth: number | null; visible: string }[] {
    let cursor = 0;
    return spans.map((span) => {
      const fit = spanTextFit(span);
      if (fit.x !== null) {
        cursor = (span.x ?? cursor) + (span.width ?? span.text.length * 6);
        return { span, x: fit.x, fitWidth: fit.fitWidth, visible: fit.visible };
      }
      const x = cursor;
      cursor += span.width ?? span.text.length * 6;
      return { span, x, fitWidth: null, visible: fit.visible };
    });
  }

  function cutSpanStart(line: LookLine, fallbackX: number): number {
    if (line.cut?.[0]?.x != null) return line.cut[0].x;
    return fallbackX;
  }

  /** Render layout for dialog boxes matching Minecraft's Dialog screen proportions. */
  function dialogLayout(d: Extract<Look, { kind: 'dialog' }>, viewW: number) {
    const innerX = 10;
    const innerW = viewW - 20;
    let y = 12;
    const titleY = d.title ? y : null;
    if (d.title) y += 16;

    const bodies = d.body.map((b) => {
      const top = y;
      const h = Math.max(b.item ? 16 : 0, Math.max(1, b.lines.length) * 10);
      y += h + (b.item ? 8 : 6);
      return { ...b, y: top, h };
    });

    const inputs = d.inputs.map((inp) => {
      const top = y;
      const labelAbove = inp.of === 'text' && inp.label !== null;
      const labelY = labelAbove ? top : null;
      const boxY = top + (labelAbove ? 11 : 0);
      y = boxY + 20 + 6;
      return { ...inp, labelY, boxY };
    });

    const cols = Math.max(1, d.columns || 1);
    const gap = 4;
    const btnW = d.buttons.length > 0
      ? Math.min(Math.max(...d.buttons.map(b => b.width), 64), Math.floor((innerW - gap * (cols - 1)) / cols))
      : 0;
    const gridW = d.buttons.length > 0 ? cols * btnW + (cols - 1) * gap : 0;
    const gridX = Math.floor((viewW - gridW) / 2);
    const buttons = d.buttons.map((btn, idx) => {
      const col = idx % cols;
      const row = Math.floor(idx / cols);
      return {
        ...btn,
        x: gridX + col * (btnW + gap),
        y: y + row * 24,
        w: Math.min(btn.width, btnW),
      };
    });
    if (d.buttons.length > 0) {
      y += Math.ceil(d.buttons.length / cols) * 24 + 4;
    }

    const exit = d.exit
      ? { ...d.exit, w: Math.min(d.exit.width, innerW), x: Math.floor((viewW - Math.min(d.exit.width, innerW)) / 2), y }
      : null;

    return { innerX, innerW, titleY, bodies, inputs, buttons, exit };
  }
</script>

{#snippet renderSpans(
  spans: readonly LookSpan[],
  originX: number,
  originY: number,
  options: { shadow?: boolean; outline?: string | null; strikeCut?: boolean; lostTint?: boolean; opacity?: number; clipEnd?: number | null } = {},
)}
  {@const items = positionSpans(spans)}
  {@const shadow = options.shadow ?? false}
  {@const outline = options.outline ?? null}
  {@const strikeCut = options.strikeCut ?? false}
  {@const lostTint = options.lostTint ?? strikeCut}
  {@const opacity = options.opacity ?? 1}
  {#each items as item, idx (idx)}
    {@const { span, x, fitWidth, visible } = item}
    {@const drawX = originX + (x ?? 0)}
    {@const rawX = originX + (span.x ?? (x ?? 0))}
    {@const spanW = span.width ?? (visible.length * 6)}
    {@const text = span.obfuscated ? scrambleText(visible, idx) : visible}
    {@const isActiveRow = activeRow != null && span.row === activeRow}
    {@const skew = span.italic ? `translate(${drawX} ${originY + 7.5}) skewX(-12) translate(${-drawX} ${-(originY + 7.5)})` : undefined}
    <g opacity={opacity}>
      {#if isActiveRow && !strikeCut && spanW > 0}
        <rect
          x={rawX - 0.5}
          y={originY}
          width={spanW + 1}
          height="9"
          fill="rgba(222, 213, 189, 0.22)"
          rx="1"
        />
      {/if}

      {#if span.value && spanW > 0}
        <rect
          x={rawX - 1}
          y={originY - 0.5}
          width={spanW + 2}
          height="9.5"
          rx="1"
          fill="rgba(147, 180, 214, 0.22)"
          stroke="#93b4d6"
          stroke-width="0.6"
          stroke-dasharray="1.5 1"
        />
      {/if}

      {#if text.length > 0}
        {#if outline}
          {#each OUTLINE_OFFSETS as [ox, oy] (`${ox},${oy}`)}
            <text
              class="g-text"
              x={drawX + ox}
              y={originY + 7.5 + oy}
              fill={outline}
              textLength={fitWidth && fitWidth > 1 ? fitWidth : undefined}
              lengthAdjust={fitWidth && fitWidth > 1 ? 'spacingAndGlyphs' : undefined}
              transform={skew}
            >{text}</text>
          {/each}
        {:else if shadow}
          <text
            class="g-text"
            x={drawX + 1}
            y={originY + 8.5}
            fill={shadowColor(span.color)}
            textLength={fitWidth && fitWidth > 1 ? fitWidth : undefined}
            lengthAdjust={fitWidth && fitWidth > 1 ? 'spacingAndGlyphs' : undefined}
            transform={skew}
          >{text}</text>
          {#if span.bold}
            <text
              class="g-text"
              x={drawX + 1.75}
              y={originY + 8.5}
              fill={shadowColor(span.color)}
              textLength={fitWidth && fitWidth > 1 ? fitWidth : undefined}
              lengthAdjust={fitWidth && fitWidth > 1 ? 'spacingAndGlyphs' : undefined}
              transform={skew}
            >{text}</text>
          {/if}
        {/if}

        <text
          class="g-text"
          x={drawX}
          y={originY + 7.5}
          fill={lostTint ? '#ffd0c6' : span.color}
          textLength={fitWidth && fitWidth > 1 ? fitWidth : undefined}
          lengthAdjust={fitWidth && fitWidth > 1 ? 'spacingAndGlyphs' : undefined}
          transform={skew}
        >
          {#if span.value}<title>{lookValueLabel(span.value)}</title>{/if}{text}
        </text>

        {#if span.bold}
          <text
            class="g-text"
            x={drawX + 0.75}
            y={originY + 7.5}
            fill={lostTint ? '#ffd0c6' : span.color}
            textLength={fitWidth && fitWidth > 1 ? fitWidth : undefined}
            lengthAdjust={fitWidth && fitWidth > 1 ? 'spacingAndGlyphs' : undefined}
            transform={skew}
          >{text}</text>
        {/if}
      {/if}

      {#if span.underlined && spanW > 0}
        {#if shadow && !outline}
          <rect x={rawX + 1} y={originY + 9} width={spanW} height="1" fill={shadowColor(span.color)} />
        {/if}
        <rect x={rawX} y={originY + 8} width={spanW} height="1" fill={lostTint ? '#ffd0c6' : span.color} />
      {/if}

      {#if (span.strikethrough || strikeCut) && spanW > 0}
        {#if shadow && !outline && !strikeCut}
          <rect x={rawX + 1} y={originY + 5} width={spanW} height="1" fill={shadowColor(span.color)} />
        {/if}
        <rect
          x={rawX}
          y={originY + 4}
          width={spanW}
          height={strikeCut ? 0.85 : 1}
          fill={strikeCut ? '#ff7c68' : span.color}
        />
      {/if}

      {#if span.obfuscated && reducedMotion && spanW > 0}
        <line
          x1={rawX}
          y1={originY + 8.5}
          x2={rawX + spanW}
          y2={originY + 8.5}
          stroke={span.color}
          stroke-width="0.6"
          stroke-dasharray="1 1"
          opacity="0.7"
        />
      {/if}
    </g>
  {/each}
{/snippet}

<svg
  class="game-look-svg"
  width={size.width}
  height={size.height}
  viewBox={`0 0 ${size.viewW} ${size.viewH}`}
  shape-rendering="crispEdges"
  role="img"
  aria-label={look.kind}
>
  {#if look.kind === 'sign'}
    {@const pal = signWoodPalette(look.wood)}
    {@const padX = look.hanging ? 4 : 3}
    {@const boardW = look.width + padX * 2}
    {@const boardH = look.line_height * 4 + 8}
    {@const boardX = 4}
    {@const boardY = look.hanging ? 16 : 4}
    {@const textX = boardX + padX}
    {@const textY = boardY + 4}
    {@const hasCut = look.lines.some(line => Boolean(line.cut?.length))}

    {#if look.hanging}
      {#if look.wall}
        <!-- Wall-mounted horizontal bar + parallel hanging chains -->
        <rect x={boardX - 2} y="3" width={boardW + 4} height="4" fill={pal.post} />
        <rect x={boardX - 2} y="3" width={boardW + 4} height="1" fill={pal.bevel} />
        <rect x={boardX + 6} y="7" width="2" height="9" fill={pal.chain} />
        <rect x={boardX + boardW - 8} y="7" width="2" height="9" fill={pal.chain} />
        <rect x={boardX + 6} y="9" width="2" height="2" fill="#777e8a" />
        <rect x={boardX + boardW - 8} y="9" width="2" height="2" fill="#777e8a" />
        <rect x={boardX + 6} y="13" width="2" height="2" fill="#777e8a" />
        <rect x={boardX + boardW - 8} y="13" width="2" height="2" fill="#777e8a" />
      {:else}
        <!-- Ceiling V-chains converging to center anchor -->
        <line x1={boardX + boardW / 2} y1="2" x2={boardX + 8} y2="16" stroke={pal.chain} stroke-width="2" />
        <line x1={boardX + boardW / 2} y1="2" x2={boardX + boardW - 8} y2="16" stroke={pal.chain} stroke-width="2" />
        <rect x={boardX + boardW / 2 - 2} y="1" width="4" height="3" fill="#6f7682" />
      {/if}
    {:else if !look.wall}
      <!-- Standing wooden sign post -->
      <rect x={boardX + Math.floor(boardW / 2) - 4} y={boardY + boardH} width="8" height="12" fill={pal.post} />
      <rect x={boardX + Math.floor(boardW / 2) - 4} y={boardY + boardH} width="1" height="12" fill={pal.border} />
      <rect x={boardX + Math.floor(boardW / 2) + 3} y={boardY + boardH} width="1" height="12" fill={pal.border} />
    {/if}

    <!-- Sign wood plank body -->
    <rect x={boardX} y={boardY} width={boardW} height={boardH} fill={pal.plank} />
    <!-- Subtle horizontal plank stripes -->
    <rect x={boardX + 1} y={boardY + 12} width={boardW - 2} height="12" fill={pal.plankAlt} />
    <rect x={boardX + 1} y={boardY + 35} width={boardW - 2} height={Math.max(1, boardH - 36)} fill={pal.plankAlt} />
    <rect x={boardX + 1} y={boardY + 12} width={boardW - 2} height="1" fill={pal.grain} opacity="0.45" />
    <rect x={boardX + 1} y={boardY + 24} width={boardW - 2} height="1" fill={pal.grain} opacity="0.45" />
    <rect x={boardX + 1} y={boardY + 35} width={boardW - 2} height="1" fill={pal.grain} opacity="0.45" />
    <!-- Crisp wood bevel & outer pixel frame -->
    <rect x={boardX + 1} y={boardY + 1} width={boardW - 2} height="1" fill={pal.bevel} opacity="0.7" />
    <rect x={boardX} y={boardY} width={boardW} height={boardH} fill="none" stroke={pal.border} stroke-width="1" />

    {#if hasCut}
      <!-- Overflow lane to the right of the wooden board showing exactly what Minecraft clips -->
      {@const overX = boardX + boardW}
      {@const overW = size.viewW - overX - 2}
      {#if overW > 4}
        <rect x={overX} y={boardY} width={overW} height={boardH} fill="#3a1816" />
        <rect x={overX} y={boardY} width={overW} height={boardH} fill="none" stroke="#e3876f" stroke-width="0.75" stroke-dasharray="2 1.5" />
      {/if}
      <line
        x1={textX + look.width}
        y1={boardY - 1}
        x2={textX + look.width}
        y2={boardY + boardH + 1}
        stroke="#ff7c68"
        stroke-width="1"
        stroke-dasharray="2 1"
      />
    {/if}

    <!-- Sign 4 lines (exact x from backend, glowing outline when glowing, no shadow) -->
    {#each look.lines.slice(0, 4) as line, i (i)}
      {@const ly = textY + i * look.line_height}
      {@render renderSpans(line.spans, textX, ly, { shadow: false, outline: look.glowing ? (look.outline ?? '#f0ebcc') : null })}
      {#if line.cut?.length}
        {@const cutOrigin = Math.max(boardX + boardW + 2, textX + cutSpanStart(line, look.width))}
        {@const normalizedCut = line.cut.map(s => ({
          ...s,
          x: s.x != null ? s.x - (line.cut![0]!.x ?? look.width) : null,
        }))}
        {@render renderSpans(normalizedCut, cutOrigin, ly, { shadow: false, outline: null, strikeCut: true, opacity: 0.92 })}
      {/if}
    {/each}

  {:else if look.kind === 'book'}
    <!-- Tightly framed Minecraft book proportions (inner page 114x126 = 14 lines, no copied textures) -->
    <rect x="2" y="2" width="156" height="172" rx="2" fill="#4f3422" />
    <rect x="4" y="4" width="152" height="168" rx="1" fill="#6b472f" />
    <rect x="8" y="6" width="144" height="164" fill="#d9c69e" />
    <rect x="10" y="8" width="140" height="160" fill="#f3e8ce" />
    <!-- Spine crease on left margin -->
    <rect x="10" y="8" width="5" height="160" fill="#e5d5b3" />
    <rect x="15" y="8" width="1" height="160" fill="#cbb78e" />
    <!-- Crisp inner frame -->
    <rect x="8" y="6" width="144" height="164" fill="none" stroke="#8c6d4a" stroke-width="1" />

    {#if look.page === null}
      <!-- Book cover view -->
      <rect x="22" y="22" width="116" height="132" fill="#6e2d2c" stroke="#3e1717" stroke-width="1" />
      <rect x="25" y="25" width="110" height="126" fill="none" stroke="#c89e4e" stroke-width="1" />
      <rect x="32" y="48" width="96" height="44" fill="#2a1515" stroke="#c89e4e" stroke-width="0.75" />
      {#if look.title}
        {@const tw = measureLineWidth(look.title)}
        {@const tx = Math.max(36, Math.floor(80 - tw / 2))}
        {@render renderSpans(look.title.spans, tx, 60, { shadow: true })}
      {/if}
      {#if look.author}
        {@const aw = measureLineWidth(look.author)}
        {@const ax = Math.max(34, Math.floor(80 - (aw + 16) / 2))}
        <text class="g-text" x={ax} y="108.5" fill="#d8c8a8">by </text>
        {@render renderSpans(look.author.spans, ax + 16, 101, { shadow: false })}
      {/if}
      {#if look.signed}
        <text class="g-text" x="80" y="138" text-anchor="middle" fill="#c8b08a">{lookGenerationLabel(look.generation, locale)}</text>
      {/if}
    {:else}
      <!-- Book page view: Page X of Y top-right, text width 114, 14 lines of 9px -->
      <text class="g-text" x="137" y="19.5" text-anchor="end" fill="#685b48">
        Page {look.page} of {Math.max(1, look.pages)}
      </text>
      {#each look.lines.slice(0, 14) as line, i (i)}
        {@const ly = 26 + i * look.line_height}
        {@render renderSpans(line.spans, 23, ly, { shadow: false })}
        {#if line.cut?.length}
          {@const cutOrigin = 23 + cutSpanStart(line, look.width)}
          {@const normalizedCut = line.cut.map(s => ({
            ...s,
            x: s.x != null ? s.x - (line.cut![0]!.x ?? look.width) : null,
          }))}
          <rect x={cutOrigin - 1} y={ly} width={Math.max(8, size.viewW - cutOrigin - 1)} height={look.line_height} fill="#3a1816" />
          {@render renderSpans(normalizedCut, cutOrigin, ly, { shadow: false, strikeCut: true, opacity: 0.92 })}
        {/if}
      {/each}

      {#if look.over?.length}
        <!-- Clip indicator at bottom of line 14 + dark-crimson overflow tray below the book -->
        <line x1="20" y1="154" x2="140" y2="154" stroke="#c84b36" stroke-width="1" stroke-dasharray="2.5 1.5" />
        {@const overY = 178}
        {@const overH = look.over.length * look.line_height + 10}
        <rect x="8" y={overY} width="144" height={overH} rx="1" fill="#3a1816" stroke="#e3876f" stroke-width="0.9" stroke-dasharray="2 1.5" />
        {#each look.over as line, i (i)}
          {@const ly = overY + 5 + i * look.line_height}
          <text class="g-text g-gutter" x="20" y={ly + 7.5} text-anchor="end" fill="#ff9d8a">{15 + i}</text>
          {@render renderSpans(line.spans, 23, ly, { shadow: false, lostTint: true })}
        {/each}
      {/if}
    {/if}

  {:else if look.kind === 'item'}
    <!-- Classic Minecraft dark-violet item tooltip; +2px extra gap between name and first lore line -->
    <rect x="1" y="1" width={size.viewW - 2} height={size.viewH - 2} rx="1" fill="#100010" opacity="0.95" />
    <rect x="2" y="2" width={size.viewW - 4} height={size.viewH - 4} fill="none" stroke="#2d0a63" stroke-width="1" />
    <line x1="2" y1="2" x2={size.viewW - 2} y2="2" stroke="#5000ff" stroke-width="1" opacity="0.55" />
    {#if look.name}
      {@render renderSpans(look.name.spans, 8, 7, { shadow: true })}
    {:else if look.id}
      <text class="g-text" x="8" y="14.5" fill="#aaaaaa">{look.id}</text>
    {/if}
    {@const loreStartY = 7 + (look.name || look.id ? look.line_height + 2 : 0)}
    {#each look.lore as line, i (i)}
      {@render renderSpans(line.spans, 8, loreStartY + i * look.line_height, { shadow: true })}
    {/each}

  {:else if look.kind === 'display'}
    <!-- World text display over subtle neutral backdrop; box is longest line + 1px on all sides -->
    {@const maxLineW = Math.max(20, ...look.lines.map(l => measureLineWidth(l, true)))}
    {@const contentH = Math.max(1, look.lines.length) * look.line_height}
    {@const boxW = Math.min(size.viewW - 12, maxLineW + 2)}
    {@const boxH = contentH + 2}
    {@const boxX = Math.floor((size.viewW - boxW) / 2)}
    {@const boxY = Math.floor((size.viewH - boxH) / 2)}
    {@const alpha = Math.max(0.12, Math.min(1, look.opacity / 255))}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#252c34" />
    <rect x="0" y={Math.floor(size.viewH * 0.62)} width={size.viewW} height={size.viewH} fill="#1d2428" />
    {#if look.background}
      <rect x={boxX} y={boxY} width={boxW} height={boxH} fill={look.background} />
    {:else}
      <rect x={boxX} y={boxY} width={boxW} height={boxH} fill="none" stroke="rgba(255,255,255,0.14)" stroke-width="0.6" stroke-dasharray="2 2" />
    {/if}
    {#each look.lines as line, i (i)}
      {@const lw = measureLineWidth(line)}
      {@const alignOffset = look.align === 'right' ? Math.max(0, maxLineW - lw) : look.align === 'center' ? Math.max(0, (maxLineW - lw) / 2) : 0}
      {@const lineUsesOwnX = line.spans.some(s => (s.x ?? 0) > 0)}
      {@const originX = boxX + 1 + (lineUsesOwnX ? 0 : alignOffset)}
      {@render renderSpans(line.spans, originX, boxY + 1 + i * look.line_height, { shadow: look.shadow, opacity: alpha })}
    {/each}

  {:else if look.kind === 'name'}
    {#if look.of === 'container'}
      <!-- 176-wide container window header, title at (8, 6) in #404040, no shadow -->
      <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#c6c6c6" />
      <rect x="0" y="0" width={size.viewW} height="2" fill="#ffffff" />
      <rect x="0" y="0" width="2" height={size.viewH} fill="#ffffff" />
      <rect x="0" y={size.viewH - 2} width={size.viewW} height="2" fill="#555555" />
      <rect x={size.viewW - 2} y="0" width="2" height={size.viewH} fill="#555555" />
      <!-- Subtle 9-slot row underneath for unmistakable container affordance -->
      {#each Array.from({ length: 9 }) as _, slot (slot)}
        {@const sx = 7 + slot * 18}
        {#if sx + 16 < size.viewW - 6}
          <rect x={sx} y="18" width="16" height="16" fill="#8b8b8b" />
          <rect x={sx} y="18" width="16" height="1" fill="#373737" />
          <rect x={sx} y="18" width="1" height="16" fill="#373737" />
          <rect x={sx} y="33" width="16" height="1" fill="#ffffff" opacity="0.65" />
          <rect x={sx + 15} y="18" width="1" height="16" fill="#ffffff" opacity="0.65" />
        {/if}
      {/each}
      {@render renderSpans(look.line.spans, 8, 6, { shadow: false })}
    {:else if look.of === 'map'}
      <!-- In-game map banner marker: parchment map backdrop, banner pin above, compact dark label below -->
      {@const lw = measureLineWidth(look.line)}
      {@const pillW = Math.min(size.viewW - 12, lw + 6)}
      {@const pillX = Math.floor((size.viewW - pillW) / 2)}
      {@const cx = Math.floor(size.viewW / 2)}
      <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#d7c496" />
      <!-- Subtle crisp pixel terrain blocks (no copied textures) -->
      <rect x="2" y="2" width={Math.floor(size.viewW * 0.42)} height="14" fill="#a2b476" opacity="0.5" />
      <rect x={Math.floor(size.viewW * 0.64)} y="2" width={Math.floor(size.viewW * 0.34)} height="18" fill="#6d92ba" opacity="0.45" />
      <rect x="2" y="26" width={Math.floor(size.viewW * 0.3)} height="14" fill="#c7b27f" opacity="0.55" />
      <rect x="1" y="1" width={size.viewW - 2} height={size.viewH - 2} fill="none" stroke="#967e4f" stroke-width="1" />
      <!-- Small pixel banner marker pin centered above label -->
      <rect x={cx - 4} y="6" width="8" height="10" fill="#231c15" />
      <rect x={cx - 3} y="7" width="6" height="8" fill="#c94f44" />
      <rect x={cx - 2} y="8" width="4" height="2" fill="#e9c88b" />
      <rect x={cx - 1} y="16" width="2" height="3" fill="#59432d" />
      <!-- Compact map marker name label underneath -->
      <rect x={pillX} y="22" width={pillW} height="12" fill="rgba(20, 17, 14, 0.72)" />
      {@render renderSpans(look.line.spans, pillX + 3, 24, { shadow: false })}
    {:else}
      <!-- Entity overhead nametag: white text over #00000040 pill -->
      {@const lw = measureLineWidth(look.line)}
      {@const pillW = lw + 6}
      {@const pillX = Math.floor((size.viewW - pillW) / 2)}
      <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#28313a" />
      <rect x={pillX} y="6" width={pillW} height="12" fill="#00000040" />
      {@render renderSpans(look.line.spans, pillX + 3, 7, { shadow: false })}
    {/if}

  {:else if look.kind === 'chat'}
    <!-- Chat panel: width 320, line_height 9, continuation lines already indented x=4; cut drawn in red lane -->
    {@const hasCut = look.lines.some(line => Boolean(line.cut?.length))}
    {@const maxLineW = Math.max(150, ...look.lines.map(l => measureLineWidth(l)))}
    {@const boxW = Math.min(look.width + 8, Math.ceil(maxLineW + 14))}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#1f252b" />
    <rect x="2" y="2" width={hasCut ? boxW : size.viewW - 4} height={size.viewH - 4} fill="rgba(0, 0, 0, 0.56)" />
    {#if hasCut}
      {@const overX = 2 + boxW}
      {@const overW = size.viewW - overX - 2}
      {#if overW > 4}
        <rect x={overX} y="2" width={overW} height={size.viewH - 4} fill="#3a1816" />
        <rect x={overX} y="2" width={overW} height={size.viewH - 4} fill="none" stroke="#e3876f" stroke-width="0.75" stroke-dasharray="2 1.5" />
      {/if}
      <line x1={overX} y1="1" x2={overX} y2={size.viewH - 1} stroke="#ff7c68" stroke-width="1" stroke-dasharray="2 1" />
    {/if}
    {#each look.lines as line, i (i)}
      {@const ly = 6 + i * look.line_height}
      {@render renderSpans(line.spans, 6, ly, { shadow: true })}
      {#if line.cut?.length}
        {@const cutOrigin = Math.max(4 + boxW, 6 + cutSpanStart(line, look.width))}
        {@const normalizedCut = line.cut.map(s => ({
          ...s,
          x: s.x != null ? s.x - (line.cut![0]!.x ?? look.width) : null,
        }))}
        {@render renderSpans(normalizedCut, cutOrigin, ly, { shadow: false, strikeCut: true, opacity: 0.92 })}
      {/if}
    {/each}

  {:else if look.kind === 'title'}
    <!-- Centered screen title (4x -> 2x relative to subtitle 2x -> 1x), drop shadow -->
    {@const tw = measureLineWidth(look.title)}
    {@const sw = measureLineWidth(look.subtitle)}
    {@const titleClip = Boolean(look.title?.width && look.title.width * 4 > 427)}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#1c2228" />
    {#if titleClip}
      <line x1="3" y1="4" x2="3" y2={size.viewH - 4} stroke="#e3876f" stroke-width="1" stroke-dasharray="2 1.5" />
      <line x1={size.viewW - 3} y1="4" x2={size.viewW - 3} y2={size.viewH - 4} stroke="#e3876f" stroke-width="1" stroke-dasharray="2 1.5" />
    {/if}
    {#if look.title}
      {@const tx = (size.viewW / 2 - tw) / 2}
      <g transform="scale(2)">
        {@render renderSpans(look.title.spans, tx, 4, { shadow: true })}
      </g>
    {/if}
    {#if look.subtitle}
      {@const sy = look.title ? 30 : Math.floor((size.viewH - 10) / 2)}
      {@const sx = Math.floor((size.viewW - sw) / 2)}
      {@render renderSpans(look.subtitle.spans, sx, sy, { shadow: true })}
    {/if}

  {:else if look.kind === 'action_bar'}
    <!-- Centered single line above faint hotbar silhouette -->
    {@const lw = measureLineWidth(look.line)}
    {@const tx = Math.floor((size.viewW - lw) / 2)}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#1c2228" />
    {@render renderSpans(look.line.spans, tx, 6, { shadow: true })}
    <!-- Subtle hotbar silhouette -->
    {@const hbX = Math.floor((size.viewW - 144) / 2)}
    <rect x={hbX} y="21" width="144" height="10" fill="rgba(0,0,0,0.45)" stroke="rgba(255,255,255,0.16)" stroke-width="0.75" />
    {#each Array.from({ length: 8 }) as _, i (i)}
      <line x1={hbX + (i + 1) * 16} y1="21" x2={hbX + (i + 1) * 16} y2="31" stroke="rgba(255,255,255,0.12)" stroke-width="0.75" />
    {/each}

  {:else if look.kind === 'boss_bar'}
    <!-- Centered label above exact 182x5 game-pixel boss bar -->
    {@const lw = measureLineWidth(look.line)}
    {@const tx = Math.floor((size.viewW - lw) / 2)}
    {@const barX = Math.floor((size.viewW - 182) / 2)}
    {@const pal = bossBarPalette(look.color)}
    {@const notches = bossBarNotches(look.overlay)}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#1c2228" />
    {@render renderSpans(look.line.spans, tx, 4, { shadow: true })}
    <rect x={barX} y="17" width="182" height="5" fill={pal.track} />
    <rect x={barX} y="17" width="136" height="5" fill={pal.fill} />
    <rect x={barX} y="17" width="136" height="1" fill={pal.edge} opacity="0.6" />
    {#if notches > 1}
      {#each Array.from({ length: notches - 1 }) as _, idx (idx)}
        {@const nx = barX + Math.round(((idx + 1) * 182) / notches)}
        <rect x={nx} y="17" width="1" height="5" fill="#181818" opacity="0.75" />
      {/each}
    {/if}

  {:else if look.kind === 'sidebar'}
    <!-- Scoreboard sidebar panel: title #00000066, entries #0000004d (+1px above), box = width + 4px, max 15 entries -->
    {@const entries = look.entries.slice(0, 15)}
    {@const innerW = Math.max(48, Math.ceil(look.width ?? (size.viewW - 12)))}
    {@const boxW = Math.min(size.viewW - 8, innerW + 4)}
    {@const boxX = Math.floor((size.viewW - boxW) / 2)}
    {@const originX = boxX + 2}
    {@const titleH = look.title ? look.line_height : 0}
    {@const startY = 5 + titleH + (look.title ? 1 : 0)}
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#1c2228" />
    {#if look.title}
      {@const tw = measureLineWidth(look.title)}
      {@const titleUsesOwnX = look.title.spans.some(s => (s.x ?? 0) > 0)}
      <rect x={boxX} y="3" width={boxW} height={titleH + 2} fill="#00000066" />
      {@render renderSpans(look.title.spans, titleUsesOwnX ? originX : originX + Math.max(0, Math.floor((innerW - tw) / 2)), 5, { shadow: false })}
    {/if}
    {#if entries.length > 0}
      <rect x={boxX} y={startY - 1} width={boxW} height={entries.length * look.line_height + 2} fill="#0000004d" />
    {/if}
    {#each entries as entry, i (i)}
      {@const ey = startY + i * look.line_height}
      {@render renderSpans(entry.name.spans, originX, ey, { shadow: false })}
      {#if entry.score}
        {@const sw = measureLineWidth(entry.score)}
        {@const scoreUsesOwnX = entry.score.spans.some(s => (s.x ?? 0) > 0)}
        {@render renderSpans(entry.score.spans, scoreUsesOwnX ? originX : Math.max(originX, boxX + boxW - sw), ey, { shadow: false })}
      {/if}
    {/each}

  {:else if look.kind === 'dialog'}
    {@const dl = dialogLayout(look, size.viewW)}
    <defs>
      {#each dl.inputs as inp, ii (ii)}
        {@const iw = Math.min(inp.width, dl.innerW)}
        {@const ix = Math.floor((size.viewW - iw) / 2)}
        {#if inp.of === 'number_range' || inp.of === 'single_option'}
          <clipPath id={`${uid}-inp-${ii}`}>
            <rect x={ix + 2} y={inp.boxY} width={Math.max(4, iw - 4)} height="20" />
          </clipPath>
        {/if}
      {/each}
      {#each dl.buttons as btn, bi (bi)}
        <clipPath id={`${uid}-btn-${bi}`}>
          <rect x={btn.x + 2} y={btn.y} width={Math.max(4, btn.w - 4)} height="20" />
        </clipPath>
      {/each}
      {#if dl.exit}
        <clipPath id={`${uid}-exit`}>
          <rect x={dl.exit.x + 2} y={dl.exit.y} width={Math.max(4, dl.exit.w - 4)} height="20" />
        </clipPath>
      {/if}
    </defs>
    <rect x="0" y="0" width={size.viewW} height={size.viewH} fill="#18191d" />
    <rect x="2" y="2" width={size.viewW - 4} height={size.viewH - 4} fill="none" stroke="#454852" stroke-width="1" />
    {#if look.title && dl.titleY !== null}
      {@const tw = measureLineWidth(look.title)}
      {@render renderSpans(look.title.spans, Math.floor((size.viewW - tw) / 2), dl.titleY, { shadow: true })}
    {/if}
    {#each dl.bodies as body, bi (bi)}
      {@const maxLineW = body.lines.length > 0 ? Math.max(...body.lines.map(l => measureLineWidth(l))) : 0}
      {@const rowW = body.item
        ? Math.min(dl.innerW, 16 + (maxLineW > 0 ? 4 + Math.min(body.width, maxLineW) : 0))
        : Math.min(dl.innerW, body.width)}
      {@const bx = Math.floor((size.viewW - rowW) / 2)}
      {@const textOffsetY = body.item && body.lines.length === 1 ? Math.floor((body.h - 10) / 2) : 0}
      {#if body.item}
        <!-- 16x16 item slot icon (visually distinct from checkbox) -->
        <rect x={bx} y={body.y} width="16" height="16" fill="#2c2f36" stroke="#666b78" stroke-width="0.75" />
        <rect x={bx + 1} y={body.y + 1} width="14" height="1" fill="#181a1f" />
        <rect x={bx + 1} y={body.y + 1} width="1" height="14" fill="#181a1f" />
        <polygon points={`${bx + 8},${body.y + 3} ${bx + 13},${body.y + 8} ${bx + 8},${body.y + 13} ${bx + 3},${body.y + 8}`} fill="#d7b86a" />
        <rect x={bx + 7} y={body.y + 6} width="2" height="2" fill="#fff0be" />
      {/if}
      {#each body.lines as line, li (li)}
        {@render renderSpans(line.spans, bx + (body.item ? 20 : 0), body.y + textOffsetY + li * 10, { shadow: true })}
      {/each}
    {/each}
    {#each dl.inputs as inp, ii (ii)}
      {@const iw = Math.min(inp.width, dl.innerW)}
      {@const ix = Math.floor((size.viewW - iw) / 2)}
      {#if inp.of === 'text'}
        {#if inp.label && inp.labelY !== null}
          {@render renderSpans(inp.label.spans, ix, inp.labelY, { shadow: true })}
        {/if}
        <rect x={ix} y={inp.boxY} width={iw} height="20" fill="#0d0e11" stroke="#8a8f9c" stroke-width="1" />
      {:else if inp.of === 'boolean'}
        {@const lw = measureLineWidth(inp.label)}
        {@const pairW = Math.min(dl.innerW, 17 + (inp.label ? 5 + lw : 0))}
        {@const cx = Math.floor((size.viewW - pairW) / 2)}
        <rect x={cx} y={inp.boxY + 2} width="16" height="16" fill="#101114" stroke="#8a8f9c" stroke-width="1" />
        <path d={`M ${cx + 3.5} ${inp.boxY + 10} L ${cx + 6.5} ${inp.boxY + 13} L ${cx + 12.5} ${inp.boxY + 6.5}`} fill="none" stroke="#a6c875" stroke-width="1.6" />
        {#if inp.label}
          {@render renderSpans(inp.label.spans, cx + 21, inp.boxY + 5, { shadow: true })}
        {/if}
      {:else if inp.of === 'number_range'}
        <!-- Slider: label (already includes value like "Fare: 3") centered INSIDE the 20px bar -->
        {@const knobX = ix + Math.max(2, Math.floor(iw * 0.24))}
        <rect x={ix} y={inp.boxY} width={iw} height="20" fill="#3a3d46" stroke="#101114" stroke-width="1" />
        <rect x={ix + 1} y={inp.boxY + 1} width={iw - 2} height="1" fill="#2a2d34" />
        <rect x={knobX} y={inp.boxY + 1} width="8" height="18" fill="#585c68" stroke="#22242a" stroke-width="0.6" />
        <rect x={knobX + 1} y={inp.boxY + 1.5} width="6" height="1" fill="#858a99" />
        <rect x={knobX + 1} y={inp.boxY + 17.5} width="6" height="1" fill="#373a42" />
        {#if inp.label}
          {@const lw = measureLineWidth(inp.label)}
          <g clip-path={`url(#${uid}-inp-${ii})`}>
            {@render renderSpans(inp.label.spans, ix + Math.max(4, Math.floor((iw - lw) / 2)), inp.boxY + 5, { shadow: true })}
          </g>
        {/if}
      {:else if inp.of === 'single_option'}
        <!-- Cycle button: "Label: Option" (e.g. "Boat: With a sail") centered INSIDE the 20px button -->
        {@const opt = inp.options?.[0] ?? null}
        {@const labelW = measureLineWidth(inp.label)}
        {@const optW = measureLineWidth(opt)}
        {@const hasBoth = Boolean(inp.label && opt)}
        {@const sepW = hasBoth ? 7 : 0}
        {@const totalW = labelW + sepW + optW}
        {@const textStart = ix + Math.max(4, Math.floor((iw - totalW) / 2))}
        <rect x={ix} y={inp.boxY} width={iw} height="20" fill="#5b5f6a" stroke="#101114" stroke-width="1" />
        <rect x={ix + 1} y={inp.boxY + 1} width={iw - 2} height="1" fill="#8c909c" />
        <rect x={ix + 1} y={inp.boxY + 18} width={iw - 2} height="1" fill="#3c3f46" />
        <g clip-path={`url(#${uid}-inp-${ii})`}>
          {#if inp.label}
            {@render renderSpans(inp.label.spans, textStart, inp.boxY + 5, { shadow: true })}
          {/if}
          {#if hasBoth}
            <text class="g-text" x={textStart + labelW + 1} y={inp.boxY + 13.5} fill="#3f3f3f">: </text>
            <text class="g-text" x={textStart + labelW} y={inp.boxY + 12.5} fill="#ffffff">: </text>
          {/if}
          {#if opt}
            {@render renderSpans(opt.spans, textStart + labelW + sepW, inp.boxY + 5, { shadow: true })}
          {/if}
        </g>
      {/if}
    {/each}
    {#each dl.buttons as btn, bi (bi)}
      {@const lw = measureLineWidth(btn.label)}
      <rect x={btn.x} y={btn.y} width={btn.w} height="20" fill="#5e616a" stroke="#101114" stroke-width="1" />
      <rect x={btn.x + 1} y={btn.y + 1} width={btn.w - 2} height="1" fill="#8e929d" />
      <rect x={btn.x + 1} y={btn.y + 18} width={btn.w - 2} height="1" fill="#3c3f46" />
      <g clip-path={`url(#${uid}-btn-${bi})`}>
        {@render renderSpans(btn.label.spans, btn.x + Math.max(4, Math.floor((btn.w - lw) / 2)), btn.y + 5, { shadow: true })}
      </g>
    {/each}
    {#if dl.exit}
      {@const ew = measureLineWidth(dl.exit.label)}
      <rect x={dl.exit.x} y={dl.exit.y} width={dl.exit.w} height="20" fill="#50535b" stroke="#101114" stroke-width="1" />
      <rect x={dl.exit.x + 1} y={dl.exit.y + 1} width={dl.exit.w - 2} height="1" fill="#7d818b" />
      <rect x={dl.exit.x + 1} y={dl.exit.y + 18} width={dl.exit.w - 2} height="1" fill="#35373d" />
      <g clip-path={`url(#${uid}-exit)`}>
        {@render renderSpans(dl.exit.label.spans, dl.exit.x + Math.max(4, Math.floor((dl.exit.w - ew) / 2)), dl.exit.y + 5, { shadow: true })}
      </g>
    {/if}

  {:else if look.kind === 'advancement'}
    <!-- Advancement toast / card -->
    {@const frameColor = look.frame === 'challenge' ? '#c864e0' : look.frame === 'goal' ? '#70c2e8' : '#b8b8b8'}
    <rect x="1" y="1" width={size.viewW - 2} height={size.viewH - 2} rx="2" fill="#212121" stroke="#555555" stroke-width="1" />
    <rect x="3" y="3" width={size.viewW - 6} height={size.viewH - 6} rx="1" fill="none" stroke="#363636" stroke-width="0.75" />
    <!-- Framed icon tile -->
    <rect
      x="8"
      y="8"
      width="20"
      height="20"
      rx={look.frame === 'goal' ? 6 : 1}
      fill="#383838"
      stroke={frameColor}
      stroke-width="1.2"
    />
    <rect x="13" y="13" width="10" height="10" fill={frameColor} opacity="0.65" />
    {#each look.title as line, i (i)}
      {@render renderSpans(line.spans, 34, 7 + i * 10, { shadow: true })}
    {/each}
    {@const descY = 7 + Math.max(1, look.title.length) * 10 + 3}
    {#each look.description as line, i (i)}
      {@render renderSpans(line.spans, 34, descY + i * 10, { shadow: true })}
    {/each}

  {:else if look.kind === 'tooltip'}
    <!-- Hover tooltip dark-violet box -->
    <rect x="1" y="1" width={size.viewW - 2} height={size.viewH - 2} rx="1" fill="#100010" opacity="0.95" />
    <rect x="2" y="2" width={size.viewW - 4} height={size.viewH - 4} fill="none" stroke="#2d0a63" stroke-width="1" />
    <line x1="2" y1="2" x2={size.viewW - 2} y2="2" stroke="#5000ff" stroke-width="1" opacity="0.55" />
    {#each look.lines as line, i (i)}
      {@render renderSpans(line.spans, 8, 7 + i * look.line_height, { shadow: true })}
    {/each}

  {:else}
    <!-- Plain in-game text -->
    <rect x="1" y="1" width={size.viewW - 2} height={size.viewH - 2} rx="1" fill="#1e2228" stroke="#3b4049" stroke-width="0.75" />
    {#each look.lines as line, i (i)}
      {@render renderSpans(line.spans, 8, 7 + i * 10, { shadow: true })}
    {/each}
  {/if}
</svg>

<style>
  .game-look-svg {
    display: block;
    max-width: 100%;
    height: auto;
    user-select: none;
  }
  .g-text {
    font-family: var(--font-game);
    font-size: 9px;
    font-weight: 400;
    white-space: pre;
    text-rendering: geometricPrecision;
    -webkit-font-smoothing: none;
  }
  .g-gutter {
    font-size: 7px;
  }
</style>
