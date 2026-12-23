<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api } from './api';
  import ContactEditor from './ContactEditor.svelte';
  import ContactsDoubt from './ContactsDoubt.svelte';
  import { contactsSession, keepContacts, saveCsv, unexported } from './contacts-session';
  import {
    arrange, correctionRows, describe, drop, evaluate, exportCsv, keyOf, moveContact, put, readTable, rowList,
    type Corrections, type Doubt, type ExportKind, type PersonRow, type RowSort,
  } from './contacts-corrections';
  import {
    MAX_CONTACTS_CSV_BYTES, ROW_FILTERS, csvBytes, csvProblem, decodeCsv, exportFileName, filterRows, formatKiB,
    plural, reviewSummary, sizeProblem, type ContactsCsvReview, type RowFilter,
  } from './contacts-review';
  import { guardDecisions } from './decision-guard';

  // El CSV y lo que se corrige solo viven en memoria: no van al almacenamiento local, al chat ni al
  // registro. El daemon lo revisa sin guardarlo (#916). Cada canal tiene lo suyo (`contacts-session`).
  let { channelId, onclose }: { channelId: string; onclose: () => void } = $props();

  // ChannelPages recrea la vista con cada canal.
  const kept = untrack(() => contactsSession(channelId));
  const NONE: Corrections = new Map();
  let csv = $state.raw(kept?.csv ?? '');
  /** Nombre del archivo cargado; vacío si el CSV se pegó o se editó. */
  let source = $state<string>(kept?.source ?? '');
  /** Lo último que se revisó. Las correcciones son de ese texto y de ningún otro. */
  let reviewed = $state.raw<{ csv: string; source: string; review: ContactsCsvReview } | null>(kept ?? null);
  let corrections = $state.raw<Corrections>(kept?.corrections ?? NONE);
  let exported = $state.raw<Corrections>(kept?.exported ?? NONE);
  let history = $state.raw<Corrections[]>([]);
  let lastKey: string | undefined;
  let filter = $state<RowFilter>('all');
  let sort = $state<RowSort>('row');
  let query = $state('');
  let page = $state(0);
  /** Fila que se está corrigiendo. Mientras, la lista no se mueve aunque cambie su orden. */
  let editing = $state<number | null>(null);
  let held = $state.raw<number[] | null>(null);
  /**
   * Sube con cada cambio del CSV. Una respuesta que llega después de un cambio es de otro texto:
   * se descarta en vez de mostrarla como si fuera del CSV actual.
   */
  let version = 0;
  let busy = $state(false);
  let notice = $state(kept ? `Sigues donde lo dejaste, con ${plural(kept.corrections.size, 'corrección', 'correcciones')}.` : '');
  let error = $state('');
  let said = $state('');
  let heading: HTMLElement | undefined = $state();
  let resultHeading: HTMLElement | undefined = $state();
  let listHeading: HTMLElement | undefined = $state();
  let fileInput: HTMLInputElement | undefined = $state();
  let list: HTMLElement | undefined = $state();
  let dialog: HTMLDialogElement | undefined = $state();
  /** Lo que se va a perder si la persona dice que sí. */
  let asking = $state<'discard' | 'close' | 'replace' | null>(null);

  // Con teclado, el botón pulsado puede desaparecer al cambiar la vista: el foco pasa a donde
  // sigue el trabajo en vez de perderse en el `body` (como en DocumentDraft).
  async function focusAfterChange(target: () => HTMLElement | null | undefined) {
    await tick();
    target()?.focus();
  }
  onMount(() => { heading?.focus(); });

  // El cuadro de texto cambia los saltos de línea: eso no lo convierte en otro archivo.
  const plain = (text: string) => text.replace(/^\ufeff/, '').replaceAll('\r', '');
  const same = $derived(!!reviewed && (csv === reviewed.csv || plain(csv) === plain(reviewed.csv)));
  const review = $derived(same ? reviewed!.review : null);
  const table = $derived(reviewed && readTable(reviewed.csv, reviewed.review));
  const evaluation = $derived(reviewed && table ? evaluate(table, reviewed.review, corrections) : null);
  const pending = $derived(unexported({ corrections, exported }));
  const hadDoubts = $derived(!!evaluation && (evaluation.doubts.length > 0 || [...corrections.values()].some(({ kind }) => kind === 'pair')));

  $effect(() => keepContacts(channelId, reviewed ? { ...reviewed, corrections, exported } : undefined));

  const PAGE = 50;
  const order = $derived(held ?? (evaluation ? arrange(filterRows(evaluation.rows, filter), sort, query).map(({ row }) => row) : []));
  const pages = $derived(Math.max(1, Math.ceil(order.length / PAGE)));
  const current = $derived(Math.min(page, pages - 1));
  const shown = $derived(evaluation ? order.slice(current * PAGE, (current + 1) * PAGE).map((row) => evaluation.byRow.get(row)!) : []);

  // El límite se comprueba antes de enviar nada: al pegar o escribir, y al elegir un archivo,
  // por su tamaño y sin leerlo si no cabe.
  const tooBig = $derived(sizeProblem(csvBytes(csv)));

  async function load(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    // El tamaño se comprueba antes de leer: un archivo que no cabe ni se abre.
    const problem = sizeProblem(file.size);
    if (problem) {
      replaceCsv('', '');
      error = problem;
      input.value = '';
      return;
    }
    const loading = ++version;
    try {
      const decoded = decodeCsv(new Uint8Array(await file.arrayBuffer()));
      if (loading !== version) return;
      replaceCsv(decoded.text, file.name);
      notice = decoded.warning
        ? `Archivo cargado. ${decoded.warning}`
        : same && corrections.size ? 'Es el mismo archivo: tus correcciones siguen aquí.' : 'Archivo cargado. Pulsa «Revisar contactos».';
    } catch {
      if (loading === version) error = 'No se ha podido leer el archivo.';
    } finally {
      // Para poder elegir otra vez el mismo archivo.
      input.value = '';
    }
  }

  /** Cambia el CSV y retira lo que se refería al anterior, incluida una revisión en curso. */
  function replaceCsv(text: string, name: string) {
    version++;
    csv = text;
    source = name;
    error = '';
    notice = '';
    closeEditor();
  }

  function edit(event: Event) {
    const wasBusy = busy;
    replaceCsv((event.currentTarget as HTMLTextAreaElement).value, '');
    if (wasBusy) notice = 'Has cambiado el CSV mientras se revisaba: esa revisión se descartará. Vuelve a pulsar «Revisar contactos».';
  }

  /** Vuelve al archivo de las correcciones. */
  function goBack() {
    if (!reviewed) return;
    replaceCsv(reviewed.csv, reviewed.source);
    notice = 'Has vuelto al archivo de tus correcciones.';
    void focusAfterChange(() => resultHeading);
  }

  async function run(sure = false) {
    if (busy) return;
    const problem = csvProblem(csv);
    if (problem) {
      error = problem;
      notice = '';
      return;
    }
    if (pending && !same && !sure) { void ask('replace'); return; }
    const sent = version;
    const again = same;
    busy = true;
    error = '';
    notice = '';
    try {
      const result = await api.reviewContactsCsv(csv);
      if (sent !== version) return;
      if (!readTable(csv, result)) throw new Error('el resultado no corresponde a este CSV');
      reviewed = { csv, source, review: result };
      if (!again) resetCorrections();
      resetList();
      notice = again && corrections.size
        ? `${reviewSummary(result)} Tus ${plural(corrections.size, 'corrección sigue puesta', 'correcciones siguen puestas')} encima.`
        : reviewSummary(result);
      void focusAfterChange(() => resultHeading);
    } catch (e) {
      if (sent !== version) return;
      error = `No se ha podido revisar el CSV: ${e instanceof Error ? e.message : String(e)}`;
    } finally {
      busy = false;
    }
  }

  function resetCorrections() {
    corrections = exported = NONE;
    history = [];
    lastKey = undefined;
    said = '';
  }
  function resetList() {
    closeEditor();
    filter = 'all';
    sort = 'row';
    query = '';
    page = 0;
  }

  /** Pone un cambio y guarda lo anterior para deshacerlo. */
  function change(next: Corrections, text: string, key?: string) {
    if (!key || key !== lastKey) history = [...history.slice(-199), corrections];
    lastKey = key;
    const paused = evaluation?.paused.size ?? 0;
    corrections = next;
    said = (evaluation?.paused.size ?? 0) > paused
      ? `${text} Una aclaración queda en pausa: era de filas que ya no son la misma persona. Vuelve a aclararlo.` : text;
  }
  function undoLast() {
    const before = history.at(-1);
    if (!before) return;
    history = history.slice(0, -1);
    lastKey = undefined;
    corrections = before;
    said = 'Deshecho el último cambio.';
    if (!history.length) void focusAfterChange(() => resultHeading);
  }
  function decide({ first, second }: Doubt, isSame: boolean) {
    change(put(corrections, { kind: 'pair', first, second, same: isSame }), `Filas ${first} y ${second}: ${isSame ? 'unidas como la misma persona' : 'quedan como personas distintas'}.`);
  }

  function closeEditor() {
    editing = null;
    held = null;
  }
  const button = (row: number) => list?.querySelector<HTMLElement>(`[data-row="${row}"]`);
  async function toggle(row: number) {
    if (editing === row) { await finish(); return; }
    held = order;
    editing = row;
    await tick();
    document.getElementById(`contact-${row}-editor`)?.querySelector<HTMLElement>('input, select')?.focus();
  }
  /** Cierra el editor y sigue a la fila hasta donde haya quedado. */
  async function finish() {
    const row = editing;
    closeEditor();
    if (row === null) return;
    const at = order.indexOf(row);
    if (at >= 0) page = Math.floor(at / PAGE);
    await focusAfterChange(() => (at >= 0 ? button(row) : listHeading));
  }
  /** Lleva a una fila, aunque el filtro la esconda, y la abre. */
  async function show(row: number) {
    resetList();
    page = Math.floor(order.indexOf(row) / PAGE);
    await toggle(row);
  }
  async function step(person: PersonRow, by: number, target: HTMLElement) {
    const position = person.position! + by;
    if (position < 1 || position > (evaluation?.eligible ?? 0)) return;
    const label = target.dataset.step;
    change(moveContact(corrections, person, position), `${person.name || `Fila ${person.row}`}: ahora en el puesto ${position}.`, `order:${person.contact}`);
    page = Math.floor(order.indexOf(person.row) / PAGE);
    // Al moverse la fila, el navegador suelta el foco.
    await focusAfterChange(() => list?.querySelector<HTMLElement>(`[data-row="${person.row}"]`)?.closest('li')?.querySelector<HTMLElement>(`[data-step="${label}"]`));
  }
  function turn(to: number) {
    closeEditor();
    page = to;
    void focusAfterChange(() => listHeading);
  }

  function download(kind: ExportKind) {
    if (!table || !evaluation || (kind === 'eligible' && !evaluation.eligible)) return;
    const name = exportFileName(source, kind === 'eligible' ? 'aptos' : 'revision');
    saveCsv(name, exportCsv(table, evaluation, kind));
    // Solo la revisión completa lleva todo lo corregido: la de aptos no dice nada de los excluidos.
    if (kind === 'review') exported = corrections;
    notice = said = kind === 'eligible'
      ? `Descarga preparada: ${name}, con ${plural(evaluation.eligible, 'contacto apto', 'contactos aptos')}. No se ha enviado nada.`
      : `Descarga preparada: ${name}, con todas las filas y tus correcciones. Incluye a quien no puedes escribir. No se ha enviado nada.`;
  }

  async function ask(what: 'discard' | 'close' | 'replace') {
    asking = what;
    // Con los botones ya puestos: el diálogo da el foco al primero, que no borra nada.
    await tick();
    dialog?.showModal();
  }
  /** El aviso de cierre llega tarde: si ya hay otra pregunta abierta, no se vacía. */
  function closed() {
    if (!dialog?.open) asking = null;
  }
  function confirmed() {
    const what = asking;
    dialog?.close();
    if (what === 'replace') void run(true);
    else if (what === 'close') leave();
    else discard();
  }
  function discard() {
    forget();
    notice = 'Se ha borrado todo lo de esta revisión.';
    void focusAfterChange(() => heading);
  }
  function forget() {
    replaceCsv('', '');
    reviewed = null;
    resetCorrections();
    resetList();
    if (fileInput) fileInput.value = '';
    keepContacts(channelId);
  }
  function leave() {
    forget();
    onclose();
  }

  let logLength = $state(20);
  const log = $derived([...corrections.values()].reverse());
</script>

<section class="contacts" aria-labelledby="contacts-review-heading">
  <header>
    <h3 id="contacts-review-heading" tabindex="-1" bind:this={heading}>Revisar contactos CSV</h3>
    <button class="btn quiet" type="button" onclick={() => (pending ? ask('close') : leave())}>Cerrar revisión de contactos</button>
  </header>
  <p class="lead">Repasa una lista antes de escribir a nadie: qué se repite, quién se ha dado de baja y a quién puedes contactar.</p>

  <div class="slot" class:full={!!source}>
    <label class="title" for="contacts-file">Archivo CSV</label>
    {#if source}<p class="name">{source}</p>{/if}
    <p class="hint">{source ? formatKiB(csvBytes(csv)) : `Con columnas de correo, nombre, empresa, baja y permiso. Hasta ${formatKiB(MAX_CONTACTS_CSV_BYTES)}.`}</p>
    <!-- El campo real sigue ahí para el teclado y el lector; el nombre lo enseña la ficha. -->
    <label class="btn pick">
      <input id="contacts-file" type="file" accept=".csv,text/csv" bind:this={fileInput} onchange={load} />
      {source ? 'Cambiar' : 'Elegir archivo CSV'}
    </label>
  </div>
  <div class="paste">
    <label class="title" for="contacts-csv">O pega aquí el CSV</label>
    <textarea class="input bare" id="contacts-csv" rows={review ? 4 : 7} spellcheck="false" value={csv} oninput={edit}></textarea>
  </div>

  <div class="actions">
    <!-- No se desactiva al trabajar: perdería el foco. -->
    <button class="btn primary" type="button" onclick={() => run()} aria-disabled={busy} aria-busy={busy}>
      {busy ? 'Revisando…' : 'Revisar contactos'}
    </button>
    <button class="btn quiet" type="button" onclick={() => (review || corrections.size ? ask('discard') : discard())} disabled={busy || (!csv && !reviewed)}>
      {review || corrections.size ? 'Descartar la importación' : 'Borrar CSV'}
    </button>
    <span class="hint private">Se hace en este equipo. No se guarda ni se envía al chat.</span>
  </div>
  {#if tooBig && !error}<p class="problem" role="alert">{tooBig}</p>{/if}
  {#if error}<p class="problem" role="alert">{error}</p>{/if}
  <!-- Siempre presente: una región viva que nace con el texto no se anuncia. -->
  <p class="status" role="status">{notice}</p>
  {#if corrections.size && !same}
    <div class="other">
      <p>Este CSV no es el de tus correcciones ({corrections.size}). Siguen con el archivo anterior.</p>
      <button class="btn" type="button" onclick={goBack}>Volver al anterior</button>
    </div>
  {/if}

  {#if review && table && evaluation}
    <section class="result" aria-labelledby="contacts-result-heading">
      <div class="result-head">
        <h4 id="contacts-result-heading" tabindex="-1" bind:this={resultHeading}>Resultado</h4>
        <button class="btn" type="button" onclick={() => download('eligible')} disabled={!evaluation.eligible}>
          Exportar solo los aptos ({evaluation.eligible})
        </button>
        <button class="btn" type="button" onclick={() => download('review')}>Exportar la revisión completa</button>
      </div>
      {#if !evaluation.eligible}<p class="hint">No hay contactos aptos que exportar.</p>{/if}
      <dl class="totals">
        <div><dt>Contactos únicos</dt><dd>{evaluation.unique}</dd></div>
        <div><dt>Filas duplicadas</dt><dd>{evaluation.duplicates}</dd></div>
        <div class:warn={evaluation.uncertain > 0}><dt>Filas dudosas</dt><dd>{evaluation.uncertain}</dd></div>
        <div class:bad={evaluation.excluded > 0}><dt>Filas excluidas</dt><dd>{evaluation.excluded}</dd></div>
        <div class:good={evaluation.eligible > 0}><dt>Contactos aptos</dt><dd>{evaluation.eligible}</dd></div>
      </dl>
      <p class="hint">«Apto» significa que el archivo, o tú al aclararlo, indica permiso y no consta baja. No es una autorización legal para contactar.</p>
      <p class="hint">{review.ranking}</p>

      {#if review.missing_columns.length}
        <h5>Columnas ausentes</h5>
        <ul class="missing">
          {#each review.missing_columns as item (item.column)}
            <li><strong>{item.column}</strong>: {item.effect}</li>
          {/each}
        </ul>
      {/if}

      {#if hadDoubts}
        <ContactsDoubt {table} {corrections} {evaluation} ondecide={decide} />
        {#if review.possible_matches_truncated}<p class="hint">Hay más parejas parecidas de las que se muestran.</p>{/if}
      {/if}

      <div class="list-head">
        <h5 id="contacts-table-caption" tabindex="-1" bind:this={listHeading}>Filas del CSV ({order.length})</h5>
        <label for="contacts-search">Buscar</label>
        <input id="contacts-search" type="search" autocomplete="off" placeholder="Nombre, correo o fila" value={query}
          oninput={(event) => { closeEditor(); query = event.currentTarget.value; page = 0; }} />
        <label for="contacts-filter">Mostrar</label>
        <select id="contacts-filter" value={filter} onchange={(event) => { closeEditor(); filter = event.currentTarget.value as RowFilter; page = 0; }}>
          {#each ROW_FILTERS as option (option.id)}<option value={option.id}>{option.label}</option>{/each}
        </select>
        <label for="contacts-sort">Ordenar por</label>
        <select id="contacts-sort" value={sort} onchange={(event) => { closeEditor(); sort = event.currentTarget.value as RowSort; page = 0; }}>
          <option value="row">Fila</option><option value="position">Puesto</option><option value="name">Nombre</option>
        </select>
      </div>
      <p class="hint">La cabecera es la fila 1. {sort === 'position' ? 'Usa las flechas para cambiar el orden propuesto.' : 'Para cambiar el orden propuesto, ordena por puesto.'}</p>
      {#if shown.length}
        <ul class="people" aria-labelledby="contacts-table-caption" bind:this={list}>
          {#each shown as person (person.row)}
            {@const open = editing === person.row}
            <li class:open class:excluded={!person.eligible}>
              <div class="person">
                <span class="num"><span class="unseen">Fila </span>{person.row}</span>
                <div class="who">
                  <p class="full-name">{person.name || 'Sin nombre'}{#if person.corrected}<span class="tag">Corregida por ti</span>{/if}</p>
                  <p class="mail">{person.email || 'Sin correo'}{person.company ? ` · ${person.company}` : ''}</p>
                  <p class="why">{#if person.class !== 'unique' || person.rows.length > 1 || person.label === 'Persona distinta'}<strong>{person.label}.</strong>{/if} {person.reason}</p>
                </div>
                <span class="mark" class:good={person.eligible}>{person.eligible ? `Apto, puesto ${person.position}` : 'Excluida'}</span>
                <div class="tools">
                  {#if sort === 'position' && person.eligible && person.row === person.contact && editing === null}
                    <button class="btn quiet step" type="button" data-step="up" aria-label="Subir la fila {person.row}" aria-disabled={person.position === 1} onclick={(event) => step(person, -1, event.currentTarget)}>↑</button>
                    <button class="btn quiet step" type="button" data-step="down" aria-label="Bajar la fila {person.row}" aria-disabled={person.position === evaluation.eligible} onclick={(event) => step(person, 1, event.currentTarget)}>↓</button>
                  {/if}
                  <button class="btn" type="button" data-row={person.row} aria-expanded={open} aria-controls="contact-{person.row}-editor"
                    aria-label="Corregir la fila {person.row}" onclick={() => toggle(person.row)}>{open ? 'Cerrar' : 'Corregir'}</button>
                </div>
              </div>
              {#if open}
                <ContactEditor {table} {corrections} {evaluation} {person} onchange={change} onclose={finish} onshow={show} />
              {/if}
            </li>
          {/each}
        </ul>
        {#if pages > 1}
          <nav class="pager" aria-label="Páginas de la lista">
            <button class="btn" type="button" disabled={current === 0} onclick={() => turn(current - 1)}>Anteriores</button>
            <span>{current * PAGE + 1}–{Math.min((current + 1) * PAGE, order.length)} de {order.length}</span>
            <button class="btn" type="button" disabled={current >= pages - 1} onclick={() => turn(current + 1)}>Siguientes</button>
          </nav>
        {/if}
      {:else}
        <p class="nothing">No hay filas con este filtro.</p>
      {/if}

      {#if corrections.size}
        <details class="log">
          <summary>Tus correcciones ({corrections.size})</summary>
          <ol>
            {#each log.slice(0, logLength) as item (keyOf(item))}
              {@const key = keyOf(item)}
              <li>
                <span>{#if item.kind !== 'pair'}<strong>{rowList(correctionRows(item)).replace('f', 'F')}.</strong>{/if}
                  {describe(table, item)}{#if evaluation.paused.has(key)}<em> {evaluation.active.has(key) ? 'Lo que excluye sigue valiendo; el resto, en pausa' : 'En pausa'}: esas filas ya no son la misma persona.</em>{/if}</span>
                <button class="btn quiet" type="button" aria-label="Deshacer: {describe(table, item)}"
                  onclick={(event) => { const summary = event.currentTarget.closest('details')?.querySelector('summary'); change(drop(corrections, key), 'Corrección deshecha.'); void focusAfterChange(() => (summary?.isConnected ? summary : resultHeading)); }}>Deshacer</button>
              </li>
            {/each}
          </ol>
          {#if log.length > logLength}<button class="btn" type="button" onclick={() => (logLength += 50)}>Ver más</button>{/if}
        </details>
      {/if}

      <div class="bar" class:idle={!corrections.size && !history.length}>
        <p role="status">{said}</p>
        <span class="left">{corrections.size ? `${plural(corrections.size, 'corrección', 'correcciones')}${pending ? ' sin exportar' : ', ya exportadas'}` : ''}</span>
        {#if history.length}<button class="btn" type="button" onclick={undoLast}>Deshacer lo último</button>{/if}
      </div>
    </section>
  {/if}
</section>

<dialog class="confirm" bind:this={dialog} aria-labelledby="contacts-confirm-title" aria-describedby="contacts-confirm-text" onclose={closed}>
  {#if asking}
    <h2 id="contacts-confirm-title">{asking === 'discard' ? '¿Descartar esta importación?' : asking === 'close' ? 'Tienes correcciones sin exportar' : '¿Revisar otro archivo?'}</h2>
    <p id="contacts-confirm-text">
      {#if asking === 'discard'}
        Se borran el archivo cargado, el resultado{corrections.size ? ` y ${plural(corrections.size, 'corrección tuya', 'correcciones tuyas')}` : ''}. Tu archivo original no se toca. No se puede deshacer.
      {:else}
        {plural(corrections.size, 'corrección no está', 'correcciones no están')} en ninguna revisión completa exportada. Si sigues, {corrections.size === 1 ? 'se pierde' : 'se pierden'}.
      {/if}
    </p>
    <div class="choices">
      <button class="btn primary" type="button" onclick={() => dialog?.close()}>{asking === 'replace' ? 'No, conservarlas' : 'Seguir con la revisión'}</button>
      <!-- La guardia, solo en lo que borra: quedarse nunca se ignora. -->
      <span use:guardDecisions data-decision="contacts-{asking}"><button class="btn danger" type="button" onclick={confirmed}>{asking === 'discard' ? 'Descartar todo' : asking === 'close' ? 'Cerrar y perderlas' : 'Revisar y perderlas'}</button></span>
    </div>
  {/if}
</dialog>

<style>
  .contacts { container-type: inline-size; display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; max-width: 820px; margin: 0 auto 20px; }
  header, .result-head { display: flex; align-items: center; flex-wrap: wrap; gap: 8px 12px; }
  header { flex-wrap: nowrap; }
  header .btn { flex: none; margin-inline-end: -14px; }
  h3, h4, h5, p { margin: 0; }
  h3, h4, h5 { color: var(--text-strong); }
  h3, h4 { margin-right: auto; }
  h3 { font-size: 20px; }
  h4 { font-size: 18px; }
  h5 { font-size: 16px; }
  .result > h5 { margin-top: 8px; }
  .result :global(.doubts) { margin-top: 8px; }
  .lead { max-width: 70ch; color: var(--soft); line-height: 1.5; }
  .hint { color: var(--muted); font-size: 13px; line-height: 1.45; }
  .title { font-weight: 700; color: var(--text-strong); }

  .slot { display: grid; justify-items: start; gap: 4px; padding: 16px; border: 1.5px dashed var(--control-line); border-radius: var(--r-3); }
  .slot.full { border: 1.5px solid var(--line); background: var(--surface); }
  .name { overflow-wrap: anywhere; }
  .pick { position: relative; margin-top: 10px; }
  .pick input { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: pointer; }
  .pick:focus-within { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .paste { display: grid; gap: 8px; }
  textarea { width: 100%; font-family: var(--mono); font-size: 13px; font-weight: 500; line-height: 1.55; resize: vertical; }

  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .actions .btn { min-height: 44px; }
  .btn[aria-disabled='true'] { opacity: 0.6; cursor: default; }
  .private { margin-left: 4px; }
  .problem { padding: 12px 16px; border-radius: var(--r-2); background: var(--error-bg); color: var(--error-text); line-height: 1.5; overflow-wrap: anywhere; }
  .status { color: var(--soft); font-size: 14px; line-height: 1.5; }
  .status:empty { position: absolute; }

  .result { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; padding-top: 20px; border-top: 1px solid var(--line); animation: arrive var(--t-3) var(--ease-out); }
  @keyframes arrive { from { transform: translateY(10px); } }
  .totals { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 10px; margin: 0; }
  .totals div { display: flex; flex-direction: column-reverse; justify-content: flex-end; padding: 14px 16px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .totals dt { color: var(--soft); font-size: 13px; line-height: 1.35; }
  .totals dd { margin: 0; color: var(--text-strong); font-size: 26px; font-weight: 800; line-height: 1.25; font-variant-numeric: tabular-nums; }
  .totals .good dd { color: var(--green); }
  .totals .warn dd { color: var(--yellow); }
  .totals .bad dd { color: var(--red); }
  .missing { display: grid; gap: 6px; margin: 0; padding: 12px 16px; border-radius: var(--r-2); background: var(--warning-wash); list-style: none; font-size: 14px; line-height: 1.5; }

  .list-head { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; margin-top: 10px; }
  .list-head h5 { margin-right: auto; }
  .list-head label { color: var(--soft); font-size: 14px; }
  .list-head select { width: auto; min-height: 36px; border-radius: 10px; font-size: 14px; }
  .list-head input { width: 190px; }
  /* Lo que recibe el foco no queda debajo de la barra de deshacer. */
  .result :global(:is(button, input, select, textarea, summary)) { scroll-margin-block: 24px 100px; }
  .people { display: grid; margin: 0; padding: 0; border-block: 1px solid var(--line); list-style: none; }
  .people > li + li { border-top: 1px solid var(--line); }
  .people > li.open { margin-inline: -14px; padding-inline: 14px; border-radius: var(--r-2); background: var(--neutral-wash); }
  .person { display: grid; grid-template-columns: 38px minmax(0, 1fr) auto auto; align-items: center; gap: 4px 14px; padding: 12px 0; }
  .num { color: var(--muted); font-size: 13px; font-variant-numeric: tabular-nums; }
  .unseen { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .who { min-width: 0; line-height: 1.45; overflow-wrap: anywhere; }
  .full-name { color: var(--text-strong); font-weight: 700; }
  .mail, .why { color: var(--soft); font-size: 13.5px; }
  .tag { display: inline-block; margin-left: 8px; padding: 1px 8px; border-radius: 99px; background: var(--neutral-tint); color: var(--text-strong); font-size: 12px; font-weight: 700; }
  .mark { color: var(--red); font-size: 13.5px; font-weight: 700; white-space: nowrap; }
  .mark.good { color: var(--green); }
  .tools { display: flex; align-items: center; gap: 2px; }
  .step { min-width: 34px; padding-inline: 8px; font-size: 16px; }
  .btn.step[aria-disabled='true'] { opacity: 0.35; }
  .pager { display: flex; align-items: center; justify-content: center; gap: 14px; color: var(--soft); font-size: 14px; font-variant-numeric: tabular-nums; }
  .log summary { min-height: 32px; color: var(--text-strong); font-weight: 700; line-height: 32px; cursor: pointer; }
  .log ol { display: grid; margin: 6px 0 10px; padding: 0; list-style: none; }
  .log li { display: flex; align-items: center; gap: 10px; padding: 6px 0; font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .log li > span { flex: 1; min-width: 0; }
  .log em { color: var(--yellow); font-style: normal; }
  .bar { position: sticky; bottom: 8px; z-index: 2; display: flex; flex-wrap: wrap; align-items: center; gap: 4px 14px; padding: 10px 12px 10px 18px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-3); font-size: 14px; line-height: 1.4; }
  .bar.idle { position: absolute; width: 1px; height: 1px; padding: 0; overflow: hidden; clip-path: inset(50%); }
  .bar p { flex: 1 1 220px; color: var(--text-strong); }
  .bar .left { color: var(--soft); }
  .other { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; padding: 12px 16px; border-radius: var(--r-2); background: var(--warning-wash); line-height: 1.5; }
  .other p { flex: 1 1 240px; }
  .confirm { width: min(460px, calc(100vw - 32px)); box-sizing: border-box; padding: 22px 24px; border: 1px solid var(--line); border-radius: var(--r-4); background: var(--surface); box-shadow: var(--lift-3); color: var(--text); }
  .confirm::backdrop { background: var(--overlay); }
  .confirm h2 { margin: 0 0 8px; color: var(--text-strong); font-size: 20px; }
  .confirm p { font-size: 15px; line-height: 1.5; }
  .choices { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 18px; }
  .nothing { padding: 20px; border: 1px dashed var(--line); border-radius: var(--r-3); color: var(--soft); }

  @container (max-width: 640px) {
    .totals { grid-template-columns: repeat(auto-fit, minmax(125px, 1fr)); }
    .private { flex-basis: 100%; margin: 0; }
    .person { grid-template-columns: 26px minmax(0, 1fr) auto; }
    .person .who { grid-column: 2 / -1; }
    .person .num { align-self: start; padding-top: 2px; }
    .person .mark { grid-column: 2; }
    .list-head { display: grid; grid-template-columns: auto minmax(0, 1fr); }
    .list-head h5 { grid-column: 1 / -1; }
    .list-head :is(input, select) { width: 100%; }
  }
  @media (prefers-reduced-motion: reduce) { .result { animation: none; } }
</style>
