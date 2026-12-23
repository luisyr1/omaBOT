<script lang="ts">
  // Cuadrícula de la hoja con los cambios del bot en su sitio (#1248). Una hoja larga solo pinta las filas que se
  // ven, más la que tiene el foco: 5.000 filas de campos serían decenas de miles de elementos.
  import { tick } from 'svelte';
  import ChangeBox from './ChangeBox.svelte';
  import SeenText from './SeenText.svelte';
  import { hasHidden } from './hidden-text';
  import { formulaResult, looksLikeFormula, shownResult, type CellReader } from './sheet-formula';
  import { decideSheetChanges, sheetChangeName, sheetChangeState, type SheetChange } from './sheet-proposal';
  import { createSpreadsheetDraft, spreadsheetCellName } from './spreadsheet-draft';
  import { canMove, settle } from './work-motion';

  interface Area { top: number; bottom: number; left: number; right: number }
  let { rows, open, columnsTouched, batch, current, commented, chosen, notesOf, onedit, onfocuscell, oncurrent, ondecide }: {
    rows: string[][];
    /** Cambios por decidir, en orden. */
    open: readonly SheetChange[];
    /** Columnas con alguna propuesta: conservan su ancho mientras se decide. */
    columnsTouched: ReadonlySet<number>;
    batch: number; current?: number;
    commented: (Area | undefined)[]; chosen?: Area;
    /** Lo que un cambio trae y no salta a la vista. */
    notesOf: (change: SheetChange) => string[];
    onedit: (row: number, column: number, value: string) => void;
    onfocuscell: (row: number, column: number) => void;
    oncurrent: (id: number) => void;
    ondecide: (id: number, accept: boolean) => void;
  } = $props();

  let host: HTMLElement | undefined = $state();
  let table: HTMLTableElement | undefined = $state();
  let view = $state(0);
  let viewWidth = $state(0);
  let active = $state<{ row: number; column: number } | null>(null);

  const isNumber = (value: string) => /^\s*[-+]?[\d.,]+\s*[€$%]?\s*$/.test(value) || value.startsWith('=');
  const covers = (box: Area | undefined, row: number, column: number) => !!box && row >= box.top && row <= box.bottom && column >= box.left && column <= box.right;

  const width = $derived.by(() => {
    let most = 0;
    for (const row of rows) if (row.length > most) most = row.length;
    for (const change of open) most = Math.max(most, change.kind === 'cell' ? (change.lost ? 0 : change.column + 1) : change.cells.length);
    return most;
  });
  const letters = $derived(Array.from({ length: width }, (_, i) => spreadsheetCellName(0, i).replace(/\d+$/, '')));

  // Lo que se pinta, línea a línea: las filas de la hoja, las que se añadirían y la barra de cada fila propuesta.
  interface Line { key: string; kind: 'row' | 'added' | 'bar'; row: number; change?: SheetChange; cells?: Map<number, SheetChange>; tall: boolean }
  const lines = $derived.by(() => {
    const inserts = new Map<number, SheetChange[]>();
    const removes = new Map<number, SheetChange>();
    const cells = new Map<number, Map<number, SheetChange>>();
    const lost: SheetChange[] = [];
    for (const change of open) {
      if (change.lost) lost.push(change);
      else if (change.kind === 'insert') { const row = Math.min(change.row, rows.length); const here = inserts.get(row); if (here) here.push(change); else inserts.set(row, [change]); }
      else if (change.kind === 'remove') removes.set(change.row, change);
      else { const row = cells.get(change.row) ?? new Map<number, SheetChange>(); row.set(change.column, change); cells.set(change.row, row); }
    }
    const found: Line[] = [];
    const bar = (change: SheetChange) => found.push({ key: `b${batch}.${change.id}`, kind: 'bar', row: change.row, change, tall: true });
    for (let row = 0; row <= rows.length; row += 1) {
      for (const change of inserts.get(row) ?? []) {
        found.push({ key: `a${batch}.${change.id}`, kind: 'added', row, change, tall: true });
        bar(change);
      }
      if (row === rows.length) break;
      const change = removes.get(row);
      found.push({ key: `r${row}`, kind: 'row', row, change, cells: cells.get(row), tall: cells.has(row) });
      if (change) bar(change);
    }
    for (const change of lost) bar(change);
    return found;
  });

  const ROW = 35;
  /** Por debajo de esto se pinta entera, y el buscador del navegador la encuentra toda. */
  const WHOLE = 150;
  const AROUND = 20 * ROW;
  const windowed = $derived(rows.length > WHOLE);
  const sizes = new Map<string, number>();
  let measured = $state(0);
  let top = $state(0);
  const offsets = $derived.by(() => {
    void measured;
    if (!windowed) return undefined;
    const found = new Float64Array(lines.length + 1);
    lines.forEach((line, i) => { found[i + 1] = found[i] + (line.tall ? sizes.get(line.key) ?? (line.kind === 'row' ? 78 : 44) : ROW); });
    return found;
  });
  function lineAt(y: number): number {
    let [low, high] = [0, lines.length];
    while (low < high) { const mid = (low + high) >> 1; if (offsets![mid + 1] <= y) low = mid + 1; else high = mid; }
    return low;
  }
  type Piece = { key: string; line: Line; height?: undefined } | { key: string; line?: undefined; height: number };
  const pieces = $derived.by((): Piece[] => {
    if (!offsets) return lines.map((line) => ({ key: line.key, line }));
    const [from, to] = [lineAt(top - AROUND), Math.min(lines.length - 1, lineAt(top + (view || 640) + AROUND))];
    const wanted = new Set<number>();
    for (let i = from; i <= to; i += 1) wanted.add(i);
    // Lo que tiene el foco sigue pintado aunque se aparte: si no, el foco se perdería.
    if (active || current !== undefined) lines.forEach((line, i) => {
      if (line.kind === 'row' && line.row === active?.row) wanted.add(i);
      if (current !== undefined && holds(line, current)) wanted.add(i);
    });
    const found: Piece[] = [];
    let last = -1;
    const gap = (next: number) => { if (next > last + 1) found.push({ key: `g${last}`, height: offsets[next] - offsets[last + 1] }); };
    for (const i of [...wanted].sort((a, b) => a - b)) { gap(i); found.push({ key: lines[i].key, line: lines[i] }); last = i; }
    gap(lines.length);
    return found;
  });
  const holds = (line: Line, id: number) => (line.kind === 'bar' && line.change?.id === id) || (!!line.cells && [...line.cells.values()].some((change) => change.id === id));

  /** Las filas con propuesta crecen con su texto: su alto se mide al pintarlas. */
  function measure(node: HTMLElement, key: string | undefined) {
    const watch = new ResizeObserver(() => {
      const height = node.offsetHeight;
      if (!key || !height || sizes.get(key) === height) return;
      if (sizes.size > 20_000) sizes.clear();
      sizes.set(key, height);
      measured += 1;
    });
    if (key) watch.observe(node);
    return {
      update(next: string | undefined) { if (next === key) return; key = next; watch.disconnect(); if (key) watch.observe(node); },
      destroy: () => watch.disconnect(),
    };
  }
  function scrolled() {
    // A saltos de cinco filas: no hace falta rehacer nada en cada píxel.
    const next = Math.floor(host!.scrollTop / (5 * ROW)) * 5 * ROW;
    if (windowed && next !== top) top = next;
  }

  /** Va a una celda, esté pintada o no. `false` si no existe. */
  export async function focusCell(row: number, column: number): Promise<boolean> {
    if (row < 0 || row >= rows.length || column < 0 || column >= (rows[row]?.length ?? 0)) return false;
    active = { row, column };
    await tick();
    const cell = document.getElementById(`cell-${row}-${column}`);
    cell?.focus({ preventScroll: true });
    cell?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    return true;
  }
  /** Va a un cambio: al cambio, no a su botón, para que una tecla que ya venía de camino no lo acepte. */
  export async function show(): Promise<void> {
    await tick();
    const box = host?.querySelector<HTMLElement>(`[data-change="${current}"]`);
    box?.focus({ preventScroll: true });
    box?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
  const sizeOf = () => table?.offsetHeight ?? 0;
  /** Aplica una decisión: lo que queda debajo sube o baja hasta su sitio nuevo, sin saltar. */
  export async function settling(id: number, run: () => void): Promise<void> {
    const from = host?.querySelector(`[data-change="${id}"]`)?.closest('tr')?.getBoundingClientRect().top;
    const [height, scroll] = [sizeOf(), host?.scrollTop];
    run();
    await tick();
    const moved = height - sizeOf();
    if (from === undefined || !moved || Math.abs(moved) > 260 || host?.scrollTop !== scroll || !canMove()) return;
    const edge = host!.getBoundingClientRect().bottom;
    for (const row of table!.querySelectorAll<HTMLElement>('tbody tr[data-line]')) {
      const { top: at } = row.getBoundingClientRect();
      if (at > from + 1 && at < edge) row.animate([{ transform: `translateY(${moved}px)` }, { transform: 'none' }], { duration: 200, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)' });
    }
  }
  // Lo aceptado se señala un momento donde ha caído.
  let fresh = $state<{ row: number; column?: number } | null>(null);
  let freshTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(freshTimer));
  export async function celebrate(row: number, column?: number): Promise<void> {
    clearTimeout(freshTimer);
    fresh = { row, column };
    freshTimer = setTimeout(() => (fresh = null), 1500);
    await tick();
    if (column !== undefined) settle(document.getElementById(`cell-${row}-${column}`));
  }

  /** Intro baja a la celda siguiente y Mayús+Intro sube, como en cualquier hoja. */
  function moveInColumn(event: KeyboardEvent, row: number, column: number) {
    if (event.key !== 'Enter' || event.isComposing) return;
    const next = row + (event.shiftKey ? -1 : 1);
    if (next < 0 || next >= rows.length) return;
    event.preventDefault();
    void focusCell(next, column);
  }

  const place = $derived(new Map(open.map((change, i) => [change.id, `${i + 1} de ${open.length}`])));
  const clash = (change: SheetChange) => sheetChangeState(change, rows) === 'conflict';
  const now: CellReader = (row, column) => rows[row]?.[column] ?? '';
  /** La hoja con todo lo propuesto: una fórmula nueva suele contar con los demás cambios del bot. */
  const whole = $derived.by(() => {
    const { draft } = decideSheetChanges({ ...createSpreadsheetDraft('', 'csv'), rows }, open, open.map((change) => change.id), true);
    const read: CellReader = (row, column) => draft.rows[row]?.[column] ?? '';
    return { read };
  });
  /** Lo que da una fórmula propuesta, si se puede saber. */
  function results(change: SheetChange & { kind: 'cell' }): string {
    const before = formulaResult(change.before, now);
    if (!looksLikeFormula(change.after)) return before === undefined ? '' : `Antes daba ${shownResult(before)}`;
    const alone = formulaResult(change.after, (row, column) => (row === change.row && column === change.column ? change.after : now(row, column)));
    const all = formulaResult(change.after, whole.read);
    if (all === undefined) return 'Fórmula: su resultado no se calcula aquí';
    const first = all === alone ? `Da ${shownResult(all)}` : `Da ${shownResult(all)} con todos los cambios${alone === undefined ? '' : `; solo con este, ${shownResult(alone)}`}`;
    return `${first}${before === undefined ? '' : `; antes, ${shownResult(before)}`}`;
  }
  /** En su campo no se ve entero, o lleva algo que no se ve. */
  const cut = (value: string) => value.length > 20 || /[\r\n]/.test(value) || hasHidden(value);
  const spoken = (cells: readonly string[]) => cells.map((value, i) => value && `${letters[i]}, ${value}`).filter(Boolean).join('; ') || 'fila vacía';
  const titleCase = (text: string) => text[0].toUpperCase() + text.slice(1);
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="grid-wrap" bind:this={host} bind:clientHeight={view} bind:clientWidth={viewWidth} onscroll={scrolled}>
  <table bind:this={table} aria-rowcount={windowed ? rows.length + 1 : undefined} style:--view={`${viewWidth}px`}>
    <caption class="sr-only">Hoja editable; cada campo contiene el valor CSV/TSV original</caption>
    <colgroup><col class="heads" />{#each letters as letter, column (letter)}<col class:wide={columnsTouched.has(column)} />{/each}</colgroup>
    <thead>
      <tr aria-rowindex={windowed ? 1 : undefined}><td class="corner"></td>{#each letters as letter, columnIndex (letter)}<th scope="col" class:on={active?.column === columnIndex}>{letter}</th>{/each}</tr>
    </thead>
    <tbody>
      {#each pieces as { key, line, height } (key)}
        {#if !line}
          <tr class="gap" aria-hidden="true" style:height={`${height}px`}><td colspan={letters.length + 1}></td></tr>
        {:else if line.kind === 'row'}
          {@const row = rows[line.row] ?? []}
          {@const rowIndex = line.row}
          <tr data-line class:titles={rowIndex === 0} class:leaving={line.change && !clash(line.change)} class:fresh={fresh?.row === rowIndex && fresh.column === undefined}
            aria-rowindex={windowed ? rowIndex + 2 : undefined} use:measure={windowed && line.tall ? line.key : undefined}>
            <th scope="row" class:on={active?.row === rowIndex}>{rowIndex + 1}</th>
            {#each letters as letter, columnIndex (letter)}
              {@const change = line.cells?.get(columnIndex)}
              {@const value = row[columnIndex]}
              {@const clashes = !!change && clash(change)}
              <td class:noted={commented.some((box) => covers(box, rowIndex, columnIndex))} class:chosen={covers(chosen, rowIndex, columnIndex)}
                class:proposed={!!change} class:clashes class:fresh={fresh?.row === rowIndex && fresh.column === columnIndex}>
                {#if value !== undefined}<label class="sr-only" for={`cell-${rowIndex}-${columnIndex}`}>Fila {rowIndex + 1}, columna {columnIndex + 1}</label><input class="bare" class:number={isNumber(rowIndex ? value : rows[1]?.[columnIndex] ?? '')} id={`cell-${rowIndex}-${columnIndex}`} {value} onfocus={() => { active = { row: rowIndex, column: columnIndex }; onfocuscell(rowIndex, columnIndex); }} onblur={() => (active = null)} onkeydown={(event) => moveInColumn(event, rowIndex, columnIndex)} oninput={(event) => onedit(rowIndex, columnIndex, event.currentTarget.value)} />{/if}
                {#if change?.kind === 'cell'}
                  <ChangeBox id={change.id} name={sheetChangeName(change)} stamp={`${batch}:${change.id}:${clashes} ${change.before} ${change.after}`} position={place.get(change.id)}
                    conflict={clashes} current={current === change.id} before={change.before} after={change.after} fresh={!change.before} struck={cut(change.before)} end={!looksLikeFormula(change.after) && isNumber(change.before) && isNumber(change.after)}
                    code={looksLikeFormula(change.after)} result={clashes ? '' : results(change)} notes={notesOf(change)}
                    ondecide={(accept) => ondecide(change.id, accept)} onfocus={() => oncurrent(change.id)} onleave={() => void focusCell(rowIndex, columnIndex)}>
                    {#if clashes}Has cambiado esta celda después. El bot proponía:{/if}
                  </ChangeBox>
                {/if}
              </td>
            {/each}
          </tr>
        {:else if line.kind === 'added' && line.change?.kind === 'insert'}
          {@const change = line.change}
          <tr data-line class="added" use:measure={windowed ? line.key : undefined}>
            <th scope="row"><span aria-hidden="true">+</span><span class="sr-only">Fila propuesta</span></th>
            {#each letters as letter, columnIndex (letter)}
              {@const value = change.cells[columnIndex] ?? ''}
              {@const result = formulaResult(value, whole.read)}
              <td><ins class:number={isNumber(value)} class:code={looksLikeFormula(value)}><SeenText text={value} /></ins>{#if result !== undefined}<small class="number">da {shownResult(result)}</small>{/if}</td>
            {/each}
          </tr>
        {:else if line.change}
          {@const change = line.change}
          {@const clashes = clash(change)}
          <tr data-line class="bar" use:measure={windowed ? line.key : undefined}>
            <td colspan={letters.length + 1}><div class="stay">
              {#if change.kind === 'cell'}
                <ChangeBox id={change.id} name={sheetChangeName(change)} stamp={`${batch}:${change.id}:lost ${change.before} ${change.after}`} position={place.get(change.id)} conflict current={current === change.id}
                  before={change.before} after={change.after} ondecide={(accept) => ondecide(change.id, accept)} onfocus={() => oncurrent(change.id)} onleave={() => void focusCell(0, 0)}>
                  La fila de este cambio ya no está. El bot proponía en la columna {letters[change.column] ?? change.column + 1}:
                </ChangeBox>
              {:else}
                <ChangeBox id={change.id} name={sheetChangeName(change)} stamp={`${batch}:${change.id}:${clashes} ${change.kind} ${change.cells.join(' ')}`} position={place.get(change.id)}
                  conflict={clashes} current={current === change.id} label={clashes ? 'El bot proponía quitar esta fila, pero la has cambiado después.' : change.kind === 'insert' ? titleCase(sheetChangeName(change)) : `Se quita la fila ${change.row + 1}`}
                  out={change.kind === 'remove'} notes={notesOf(change)} ondecide={(accept) => ondecide(change.id, accept)} onfocus={() => oncurrent(change.id)} onleave={() => void focusCell(Math.min(change.row, rows.length - 1), 0)}>
                  <span class="sr-only">{spoken(change.cells)}</span>
                </ChangeBox>
              {/if}
            </div></td>
          </tr>
        {/if}
      {/each}
    </tbody>
  </table>
</div>

<style>
  .grid-wrap { position: relative; max-width: 100%; max-height: min(64vh, 640px); overflow: auto; scroll-padding: 32px 10px 10px 52px; border-radius: 10px; background: var(--surface); box-shadow: 0 0 0 1px var(--line), var(--lift-2); }
  /* Anchos fijos: al pintar solo lo que se ve, las columnas no pueden depender de qué filas toca pintar. */
  table { border-collapse: separate; border-spacing: 0; table-layout: fixed; width: max-content; min-width: 100%; font-size: 14px; }
  col { width: 9.5rem; }
  col.heads { width: 44px; }
  col.wide { width: 14rem; }
  th, td { padding: 0; border: solid var(--line); border-width: 0 1px 1px 0; }
  tr > :last-child { border-inline-end: 0; }
  tbody tr:last-child > * { border-bottom: 0; }
  th, .corner { height: 28px; background: var(--bg-dark); color: var(--muted); font-size: 12px; font-weight: 500; text-align: center; transition: background-color var(--t-1), color var(--t-1); }
  th.on { background: var(--selection); color: var(--text-strong); font-weight: 700; }
  thead > tr > * { position: sticky; top: 0; z-index: 2; }
  th[scope='row'], .corner { position: sticky; left: 0; z-index: 1; }
  thead .corner { z-index: 3; }
  td { position: relative; vertical-align: top; }
  td input { display: block; width: 100%; height: 34px; box-sizing: border-box; border: 0; background: transparent; padding: 0 10px; color: var(--text-strong); font-weight: 500; }
  .titles input { font-weight: 700; }
  .number { text-align: end; font-variant-numeric: tabular-nums; }
  td input:focus-visible { outline: 2px solid var(--blue); outline-offset: -2px; }
  .noted::after { content: ''; position: absolute; top: 0; right: 0; border: 5px solid; border-color: var(--yellow) var(--yellow) transparent transparent; pointer-events: none; }
  .chosen { background: color-mix(in srgb, var(--yellow) 14%, transparent); }
  .gap, .gap td { border: 0; }
  .proposed { padding: 0 4px 4px; background: color-mix(in srgb, var(--purple) 9%, transparent); }
  /* Lo de antes sigue en su campo, tachado, y se puede editar. */
  .proposed:not(.clashes) input, .leaving input { color: var(--soft); text-decoration: line-through; text-decoration-color: var(--red); }
  .proposed input { height: 30px; padding-inline: 7px; }
  .leaving > * { background: color-mix(in srgb, var(--red) 11%, var(--surface)); }
  .added > * { background: color-mix(in srgb, var(--green) 13%, var(--surface)); }
  .added th { color: var(--text-strong); font-size: 16px; font-weight: 700; }
  .added ins { display: block; min-height: 34px; box-sizing: border-box; max-height: 12em; overflow: auto; padding: 7px 10px; color: var(--text-strong); font-weight: 600; line-height: 20px; text-decoration: none; overflow-wrap: anywhere; white-space: pre-wrap; }
  .added small { display: block; padding: 0 10px 6px; color: var(--soft); font-size: 12.5px; }
  .code { font-family: var(--mono); font-size: 0.93em; }
  .bar td { padding: 4px; background: color-mix(in srgb, var(--purple) 9%, transparent); }
  /* La barra se queda a la vista aunque la hoja se desplace a los lados. */
  .stay { position: sticky; left: 4px; box-sizing: border-box; width: fit-content; min-width: min(20rem, calc(var(--view) - 12px)); max-width: min(46rem, calc(var(--view) - 12px)); }
  .fresh::before, .fresh > td::before { content: ''; position: absolute; inset: 0; background: color-mix(in srgb, var(--green) 30%, transparent); pointer-events: none; animation: fade 1400ms var(--ease-in) forwards; }
  @keyframes fade { to { opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .fresh::before, .fresh > td::before { animation: none; } }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
</style>
