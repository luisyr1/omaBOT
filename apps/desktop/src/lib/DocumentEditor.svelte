<!--
  Editor del borrador con formato (#1248): barra breve, documento y un menú junto a lo seleccionado.
  Escribe siempre Markdown (document-editor.ts); aquí solo se decide qué orden se aplica y dónde.
-->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { findAll, formatAt, linkAt, LINK_URL, setHeading, setLink, toggleEmphasis, toggleList } from './document-format';
  import { createDocumentEditor, readingNodes, type DocumentEditorElement } from './document-editor';
  import './document-editor.css';
  import { focusSuggestion, suggestionView, type Suggestion } from './document-suggestion';
  import type { MarkRange } from './draft-margin';

  let { value, ranges = [], suggestions = [], label, reading = false, element = $bindable(), onchange, oncomment, onask, ondecide }: {
    value: string;
    ranges?: MarkRange[];
    /** Cambios del bot por decidir, que se ven en su sitio. */
    suggestions?: Suggestion[];
    label: string;
    reading?: boolean;
    element?: DocumentEditorElement;
    onchange: (text: string, change?: { from: number; to: number; insert: string }) => void;
    oncomment: (start: number, end: number, note: string) => boolean;
    /** Deja la petición en el chat; devuelve por qué no ha podido, si no ha podido. */
    onask: (start: number, end: number, request: string) => string | null;
    ondecide: (id: number, accept: boolean) => void;
  } = $props();

  let editor: ReturnType<typeof createDocumentEditor> | undefined;
  let selection = $state({ start: 0, end: 0 });
  let focused = $state(false);
  let wrap: HTMLElement | undefined = $state();
  let field: HTMLInputElement | undefined = $state();
  let popWidth = $state(0);

  /** Menú junto a la selección, o el campo de una de sus órdenes. */
  type Panel = 'menu' | 'comment' | 'ask' | 'link';
  let panel = $state<Panel | null>(null);
  let spot = $state({ x: 0, y: 0, below: false });
  let typed = $state('');
  let problem = $state('');

  let finding = $state(false);
  let query = $state('');
  let current = $state(0);
  const matches = $derived(finding && query ? findAll(value, query) : []);

  const format = $derived(formatAt(value, Math.min(selection.start, value.length), Math.min(selection.end, value.length)));
  const style = $derived(/^h[1-6]$/.test(format.block) ? format.block[1] : '0');

  // Lo elegido sigue a la vista aunque el foco esté en una nota, en el menú o en el buscador.
  const proposed = $derived(suggestionView(value, suggestions, { decide, step: stepSuggestion, leave: () => element?.focus() }));
  const marks = $derived<MarkRange[]>([
    ...ranges,
    ...proposed.ranges,
    ...matches.map((match, i): MarkRange => ({ ...match, kind: i === current ? 'now' : 'found' })),
    ...(!focused && !finding && selection.end > selection.start ? [{ ...selection, kind: 'held' } as MarkRange] : []),
  ]);

  const inOrder = () => [...suggestions].sort((a, b) => a.start - b.start || a.id - b.id);
  /** El foco va al cambio; desde ahí, Tab lleva a «Aceptar» y a «Rechazar». */
  export function showSuggestion(id?: number): boolean {
    const first = id ?? inOrder()[0]?.id;
    return first !== undefined && focusSuggestion(element, first);
  }
  function stepSuggestion(id: number, by: 1 | -1) {
    const list = inOrder();
    const at = list.findIndex((item) => item.id === id);
    if (list.length) showSuggestion(list[(at + by + list.length) % list.length].id);
  }
  /** Decidido uno, el siguiente queda a mano; tras el último, se sigue escribiendo donde estaba. */
  async function decide(id: number, accept: boolean) {
    const list = inOrder();
    const at = list.findIndex((item) => item.id === id);
    const here = list[at];
    ondecide(id, accept);
    await tick();
    const next = [...list.slice(at + 1), ...list.slice(0, at)].find((item) => suggestions.some((other) => other.id === item.id));
    if (next && showSuggestion(next.id)) return;
    element?.focus();
    const place = Math.min(value.length, (here?.start ?? 0) + (accept ? here?.inserted.trimEnd().length ?? 0 : 0));
    element?.setSelectionRange(place, place);
  }

  function mountEditor(node: HTMLElement) {
    editor = createDocumentEditor(node, untrack(() => value), {
      onchange,
      onselect: ({ start, end, settled }) => {
        selection = { start, end };
        // Hasta soltar el ratón no se repinta nada: cambiaría el texto que hay bajo el puntero.
        if (!settled) return;
        focused = document.activeElement === node;
        // Con un campo abierto (un enlace, una nota) el texto puede moverse por fuera: el campo sigue.
        if (panel === null || panel === 'menu') place();
      },
      onkey,
    });
    element = node as DocumentEditorElement;
    return { destroy() { editor?.destroy(); editor = undefined; element = undefined; } };
  }
  $effect(() => {
    const [text, now, extras] = [value, marks, proposed.widgets];
    untrack(() => editor?.update(text, now, extras));
  });

  /** Coloca el menú sobre la selección, o debajo si arriba lo taparía la barra. */
  function place() {
    if (!editor || !wrap) return;
    const box = focused && value.slice(selection.start, selection.end).trim() ? editor.selectionBox() : null;
    if (!box) { panel = null; return; }
    const area = wrap.getBoundingClientRect();
    const below = box.top < 170;
    spot = { x: box.left - area.left, y: (below ? box.bottom + 8 : box.top - 8) - area.top, below };
    panel = 'menu';
    problem = '';
  }
  const left = $derived(Math.max(6, Math.min(spot.x, (wrap?.clientWidth ?? 0) - popWidth - 6)));

  let opening = false;
  async function openField(next: Panel) {
    // El botón pulsado desaparece con el foco: no es que la persona se haya ido.
    opening = true;
    if (next === 'link' && panel === null) {
      const area = wrap?.getBoundingClientRect();
      spot = { x: 0, y: area ? Math.max(8, 150 - area.top) : 8, below: true };
    }
    typed = next === 'link' ? linkAt(value, selection.start, selection.end)?.url ?? '' : '';
    problem = '';
    panel = next;
    await tick();
    field?.focus();
    opening = false;
  }
  function back() {
    panel = null;
    typed = '';
    element?.focus();
  }
  function submit() {
    const { start, end } = selection;
    if (panel === 'link') {
      const url = typed.trim();
      if (url && !LINK_URL.test(url)) { problem = 'Escribe una dirección que empiece por https:// o http://, sin espacios.'; return; }
      element?.focus();
      editor?.edit((text) => setLink(text, start, end, url));
      panel = null;
      return;
    }
    if (!typed.trim()) { problem = panel === 'ask' ? 'Escribe qué quieres cambiar.' : 'Escribe el comentario.'; return; }
    if (panel === 'comment') {
      if (!oncomment(start, end, typed)) { problem = 'Selecciona un texto del borrador para comentarlo.'; return; }
    } else {
      const reason = onask(start, end, typed);
      if (reason) { problem = reason; return; }
    }
    element?.setSelectionRange(end, end);
    back();
  }

  const bold = (text: string, start: number, end: number) => toggleEmphasis(text, start, end, 'strong');
  const italic = (text: string, start: number, end: number) => toggleEmphasis(text, start, end, 'em');
  function run(command: Parameters<NonNullable<typeof editor>['edit']>[0]) {
    element?.focus();
    editor?.edit(command);
  }
  function setStyle(level: number) { run((text, start, end) => setHeading(text, start, end, level)); }

  function onkey(event: KeyboardEvent): boolean {
    const ctrl = event.ctrlKey || event.metaKey;
    const key = event.key.toLowerCase();
    const digit = /^Digit(\d)$/.exec(event.code)?.[1];
    if (event.key === 'Escape' && panel) { panel = null; return true; }
    if (event.key === 'F8') {
      const list = event.shiftKey ? inOrder().reverse() : inOrder();
      const near = list.find((item) => event.shiftKey ? item.start < selection.start : item.start + item.removed.length >= selection.start) ?? list[0];
      return !!near && showSuggestion(near.id);
    }
    if (!ctrl) return false;
    if (event.altKey) {
      if (digit && Number(digit) <= 3) { setStyle(Number(digit)); return true; }
      if (key === 'm' && selection.end > selection.start) { void openField('comment'); return true; }
      if (key === 'p' && selection.end > selection.start) { void openField('ask'); return true; }
      return false;
    }
    if (event.shiftKey) {
      if (digit === '8') { run(toggleList); return true; }
      if (key === 'k') { void openField('link'); return true; }
      return false;
    }
    if (key === 'b') { run(bold); return true; }
    if (key === 'i') { run(italic); return true; }
    if (key === 'f') { void openFind(); return true; }
    return false;
  }

  async function openFind() {
    const picked = value.slice(selection.start, selection.end);
    if (picked && !picked.includes('\n') && picked.length < 80) query = picked;
    panel = null;
    finding = true;
    current = Math.max(0, findAll(value, query).findIndex((match) => match.start >= selection.start));
    await tick();
    field?.focus();
    field?.select();
  }
  function go(step: number) {
    if (matches.length) current = (current + step + matches.length) % matches.length;
  }
  function closeFind() {
    const match = matches[current];
    finding = false;
    element?.focus();
    if (match) element?.setSelectionRange(match.start, match.end);
  }
  $effect(() => {
    if (!matches[current]) { if (current) current = 0; return; }
    void tick().then(() => wrap?.querySelector('mark.now')?.scrollIntoView?.({ block: 'center' }));
  });

  function leave(event: FocusEvent) {
    // Del documento al menú se conserva; al salir a otro sitio, el menú se cierra.
    const to = event.relatedTarget as Node | null;
    focused = false;
    if (!to || !wrap?.contains(to) || (to as Element).closest?.('.tools')) panel = null;
  }
  function showReading(node: HTMLElement, text: string) {
    const paint = (source: string) => node.replaceChildren(...readingNodes(source));
    paint(text);
    return { update: paint };
  }
  const keepFocus = (event: MouseEvent) => event.preventDefault();
</script>

{#if reading}
  <div class="doc read" role="region" aria-label="Documento" use:showReading={value}></div>
{/if}
<div class="shell" hidden={reading} bind:this={wrap}>
  <div class="tools" role="toolbar" aria-label="Formato" aria-controls="document-draft-text">
    <select class="bare" aria-label="Estilo del párrafo" title="Estilo del párrafo (Ctrl+Alt+0 a 3)" value={style}
      onchange={(event) => setStyle(Number(event.currentTarget.value))}>
      <option value="0">Texto</option>
      <option value="1">Título 1</option><option value="2">Título 2</option><option value="3">Título 3</option>
      {#if Number(style) > 3}<option value={style}>Título {style}</option>{/if}
    </select>
    <button type="button" aria-label="Negrita" title="Negrita (Ctrl+B)" aria-pressed={format.strong} onmousedown={keepFocus} onclick={() => run(bold)}><b>N</b></button>
    <button type="button" aria-label="Cursiva" title="Cursiva (Ctrl+I)" aria-pressed={format.em} onmousedown={keepFocus} onclick={() => run(italic)}><i>C</i></button>
    <button type="button" aria-label="Lista" title="Lista (Ctrl+Mayús+8)" aria-pressed={format.block === 'ul'} onmousedown={keepFocus} onclick={() => run(toggleList)}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6h11M9 12h11M9 18h11M4.5 6v.01M4.5 12v.01M4.5 18v.01" /></svg></button>
    <button type="button" aria-label="Enlace" title="Enlace (Ctrl+Mayús+K)" aria-pressed={format.link} onmousedown={keepFocus} onclick={() => openField('link')}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4.5 4.5 0 0 0 6.4 0l3-3A4.5 4.5 0 0 0 13 4.6l-1 1M14 10a4.5 4.5 0 0 0-6.4 0l-3 3A4.5 4.5 0 0 0 11 19.4l1-1" /></svg></button>
    <button type="button" class="find" aria-label="Buscar en el documento" title="Buscar (Ctrl+F)" aria-pressed={finding} onmousedown={keepFocus} onclick={() => (finding ? closeFind() : openFind())}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M16 16l4.5 4.5M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z" /></svg></button>
    {#if finding}
      <form class="finder" role="search" onsubmit={(event) => { event.preventDefault(); go(1); }}>
        <input bind:this={field} bind:value={query} type="text" aria-label="Buscar en el documento" placeholder="Buscar…"
          onkeydown={(event) => {
            if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeFind(); }
            else if (event.key === 'Enter' && event.shiftKey) { event.preventDefault(); go(-1); }
          }} />
        <span class="count" role="status">{query ? (matches.length ? `${current + 1} de ${matches.length}` : 'Nada') : ''}</span>
        <button type="button" aria-label="Anterior" disabled={!matches.length} onclick={() => go(-1)}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 15l6-6 6 6" /></svg></button>
        <button type="submit" aria-label="Siguiente" disabled={!matches.length}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6" /></svg></button>
      </form>
    {/if}
  </div>

  {#if panel}
    <div class="pop" class:below={spot.below} class:form={panel !== 'menu'} role="group" aria-label={panel === 'menu' ? 'Acciones sobre la selección' : undefined}
      style:left="{left}px" style:top="{spot.y}px" bind:offsetWidth={popWidth}
      onfocusout={(event) => { if (!opening && !event.currentTarget.contains(event.relatedTarget as Node | null) && event.relatedTarget !== element) panel = null; }}>
      {#if panel === 'menu'}
        <button type="button" onmousedown={keepFocus} onclick={() => openField('comment')} title="Ctrl+Alt+M">Comentar</button>
        <button type="button" onmousedown={keepFocus} onclick={() => openField('ask')} title="Ctrl+Alt+P">Pedir un cambio al bot</button>
      {:else}
        <form onsubmit={(event) => { event.preventDefault(); submit(); }}>
          <label for="document-pop-field">{panel === 'comment' ? 'Comentario' : panel === 'ask' ? 'Qué quieres cambiar' : 'Dirección del enlace'}</label>
          <input id="document-pop-field" bind:this={field} bind:value={typed} type="text" inputmode={panel === 'link' ? 'url' : 'text'}
            placeholder={panel === 'link' ? 'https://…' : panel === 'ask' ? 'Hazlo más breve y cercano…' : 'Escribe una nota…'}
            aria-invalid={problem ? 'true' : undefined} aria-describedby={problem ? 'document-pop-problem' : undefined}
            onkeydown={(event) => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); back(); } }} />
          <button class="btn primary" type="submit">{panel === 'comment' ? 'Guardar' : panel === 'ask' ? 'Dejar en el chat' : typed.trim() || !format.link ? 'Enlazar' : 'Quitar'}</button>
          {#if problem}<p id="document-pop-problem" role="alert">{problem}</p>{/if}
        </form>
      {/if}
    </div>
  {/if}

  <!-- El contenido lo pinta document-editor.ts; Svelte no toca lo de dentro. -->
  <div id="document-draft-text" class="doc write" role="textbox" tabindex="0" aria-multiline="true" aria-labelledby={label} aria-describedby="document-editor-help"
    data-placeholder="Escribe aquí…" spellcheck="true" use:mountEditor onblur={leave}></div>
  <p class="sr-only" id="document-editor-help">Con un texto seleccionado, Mayús+Tab lleva a «Comentar» y «Pedir un cambio al bot».{#if suggestions.length} F8 lleva al siguiente cambio propuesto.{/if}</p>
</div>

<style>
  .shell { position: relative; min-width: 0; min-height: inherit; padding: 0 var(--pad-x) var(--pad-y); }
  .shell[hidden] { display: none; }
  .doc.read { padding: var(--pad-y) var(--pad-x); box-sizing: content-box; }
  .tools {
    position: sticky;
    top: 42px;
    z-index: 4;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 2px;
    margin: 0 calc(-1 * var(--pad-x) + 8px) calc(var(--pad-y) - 48px);
    padding: 8px 0 6px;
    background: var(--surface);
  }
  .tools button, .tools select { min-width: 34px; height: 34px; padding: 0 8px; border: 0; border-radius: 9px; background: none; color: var(--soft); font-size: 15px; cursor: pointer; transition: background-color var(--t-1), color var(--t-1); }
  .tools select { appearance: none; -webkit-appearance: none; padding-right: 26px; font: 600 13.5px var(--sans); background: var(--select-arrow) no-repeat right 8px center / 11px; }
  .tools select option { background: var(--bg-dark); color: var(--text); }
  .tools :is(button, select):hover:not(:disabled) { background-color: var(--neutral-tint); color: var(--text-strong); }
  .tools button[aria-pressed='true'] { background: var(--neutral-tint); color: var(--blue); }
  .tools button:disabled { opacity: 0.45; cursor: default; }
  svg { display: block; width: 18px; height: 18px; margin: auto; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
  .find { margin-inline-start: auto; }
  .finder { display: flex; align-items: center; gap: 2px; }
  .finder input { width: 170px; }
  .count { min-width: 58px; padding-inline: 6px; font-size: 12.5px; color: var(--muted); }
  .pop {
    position: absolute;
    z-index: 6;
    display: flex;
    max-width: calc(100% - 12px);
    padding: 4px;
    border-radius: 12px;
    background: var(--bg-dark);
    box-shadow: 0 0 0 1px var(--line), var(--lift-3);
    transform: translateY(-100%);
  }
  .pop.below { transform: none; }
  .pop > button { min-height: 34px; padding: 5px 12px; border: 0; border-radius: 9px; background: none; color: var(--text-strong); font-size: 13.5px; font-weight: 600; cursor: pointer; }
  .pop > button:hover { background: var(--neutral-tint); }
  .pop.form { width: min(400px, calc(100% - 12px)); padding: 12px; }
  .pop form { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 7px 8px; width: 100%; }
  .pop label, .pop p { grid-column: 1 / -1; margin: 0; font-size: 13px; color: var(--soft); }
  .pop p { color: var(--red); }
  .sr-only { position: absolute; width: 1px; height: 1px; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; }
  @media (max-width: 600px) {
    .finder { flex-basis: 100%; }
    .finder input { flex: 1; width: auto; }
    .tools { top: 78px; }
  }
</style>
