<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { api } from './api';
  import { newClientId } from './chat';
  import { expectedReplies, replyForReview } from './document-draft';
  import {
    addSheetComment, createSpreadsheetDraft, createSpreadsheetSender, editCell, extractSpreadsheet,
    readSpreadsheetProposal, spreadsheetCellName,
    formulaCellCount, formulaSafety, saveFormulasChoice, xmlInvalidCharacterCount,
    isSpreadsheetReviewSent,
    hasOwnSheetWork, keepBothSheets, spreadsheetDraftShape, restoreSpreadsheetDraft, restoreSpreadsheetRevision, serializeDelimited, serializeXlsx, spreadsheetReviewMessage, type SpreadsheetDraft, xlsxExportNotice,
  } from './spreadsheet-draft';
  import { clearReviewedPaste, decideSheetChanges, realignChanges, realignComments, sheetChangeName, sheetChangeNotes, sheetChangeState, sheetProposal, strandedFormulas, type SheetChange } from './sheet-proposal';
  import { decisionGuard } from './decision-guard';
  import { removeSent, sentReview } from './sent-review';
  import SheetGrid from './SheetGrid.svelte';
  import ProposalBar from './ProposalBar.svelte';
  import './work-views.css';
  import { draftKeeper, forgetUnsaved, unsavedDraft, unsavedKeys } from './draft-keeper';
  import { draftSlots, draftStorage, removeDraft } from './draft-storage';
  import DraftNotices from './DraftNotices.svelte';
  import type { ChannelPage } from './types';

  let { page, channelId, onclose }: { page: ChannelPage; channelId: string; onclose: () => void } = $props();
  const sheet = extractSpreadsheet(untrack(() => page.markdown));
  const storageKey = untrack(() => `omabot.spreadsheet-draft.v1:${channelId}:${page.id}`);
  const fresh = (): SpreadsheetDraft => ({ ...createSpreadsheetDraft(sheet?.source ?? '', sheet?.format ?? 'csv'), pageVersion: page.version });
  const stored = (key: string) => restoreSpreadsheetDraft(unsavedDraft(key) ?? draftStorage(() => globalThis.localStorage, key, spreadsheetDraftShape).read());
  const upToDate = (found: SpreadsheetDraft, now = fresh()) => found.source === now.source && found.delimiter === now.delimiter;
  const slots = untrack(() => draftSlots(() => globalThis.localStorage, storageKey, page.version, (key) => {
    const found = stored(key);
    if (!found) return 'none';
    return upToDate(found) ? (hasOwnSheetWork(found) ? 'same' : 'blank') : hasOwnSheetWork(found) ? 'other' : 'none';
  }, spreadsheetDraftShape, unsavedKeys()));
  // Una versión nueva de la página no borra los borradores de las anteriores: siguen en su sitio y se ofrecen.
  let olderKeys = $state(slots.others);
  let openKey = $state(slots.home);
  let olderSeen = $state(false);
  let vanished = $state(false);
  const older = $derived.by(() => {
    if (openKey !== slots.home) return { page: page.version, open: true, drafts: [{ key: openKey, version: draft.pageVersion }] };
    if (olderSeen || !olderKeys.length) return undefined;
    return { page: page.version, open: false, drafts: olderKeys.map((key) => ({ key, version: untrack(() => stored(key))?.pageVersion })) };
  });
  const keeper = draftKeeper<SpreadsheetDraft>({
    getStorage: () => globalThis.localStorage, shape: spreadsheetDraftShape,
    get: () => draft, set: replaceDraft, show: (next) => (view = next),
    open: (raw, key) => {
      const found = restoreSpreadsheetDraft(raw);
      if (key !== slots.home) return found ?? fresh();
      return found && upToDate(found) ? { ...found, pageVersion: page.version } : fresh();
    },
    parse: restoreSpreadsheetDraft, merge: keepBothSheets, count: (item) => item.revisions.length,
  });
  // Sin observar celda a celda: el borrador nunca se cambia por dentro, y una hoja grande tiene decenas de miles.
  let draft: SpreadsheetDraft = $state.raw(untrack(() => keeper.load(slots.home)));
  /** Otra versión del borrador: la de otra ventana o una anterior. Lo propuesto busca su sitio en ella. */
  function replaceDraft(next: SpreadsheetDraft) {
    if (changes.length) changes = realignChanges(changes, draft.rows, next.rows);
    draft = next;
  }
  let view = $state(keeper.view());
  untrack(() => keeper.begin());
  // En una hoja grande, guardar en cada tecla se nota al escribir: se espera a que pare un instante. Lo demás, y
  // cerrar, recargar u ocultar la ventana, guarda en el acto.
  const LARGE = 4000;
  const MAX_UNSAVED_MS = 1500;
  let typing = false;
  let waiting: ReturnType<typeof setTimeout> | undefined;
  let waitingSince = 0;
  function flush() {
    waitingSince = 0;
    clearTimeout(waiting);
    keeper.persist();
  }
  $effect(() => {
    const cells = draft.rows.length * (draft.rows[0]?.length ?? 0);
    if (typing && cells > LARGE) {
      untrack(keeper.touch);
      clearTimeout(waiting);
      waitingSince ||= Date.now();
      waiting = setTimeout(flush, Math.max(0, Math.min(300, waitingSince + MAX_UNSAVED_MS - Date.now())));
    } else untrack(flush);
    typing = false;
  });
  $effect(() => {
    const hidden = () => { if (document.visibilityState === 'hidden') flush(); };
    document.addEventListener('visibilitychange', hidden);
    const stop = keeper.listen();
    return () => {
      document.removeEventListener('visibilitychange', hidden);
      clearTimeout(waiting);
      stop();
    };
  });
  function openDraft(key: string) {
    // Con algo sin guardar no se cambia: el aviso dice qué hay que resolver antes.
    if (!keeper.leave('switch')) return;
    vanished = key !== slots.home && !stored(key);
    if (vanished) { olderKeys = olderKeys.filter((item) => item !== key); return; }
    draft = keeper.load(key);
    openKey = key;
    keeper.begin();
    clearProposal();
    replyIds = sentSheet.open(key);
    sentMessage = notice = sendError = '';
    void tick().then(() => grid?.focusCell(0, 0));
  }
  function discardOlder(key: string) {
    forgetUnsaved(key);
    removeDraft(() => globalThis.localStorage, key);
    removeSent(() => globalThis.localStorage, key);
    olderKeys = olderKeys.filter((item) => item !== key);
    keeper.refresh();
    void tick().then(() => grid?.focusCell(0, 0));
  }
  let range = $state('A1');
  let note = $state('');
  let notice = $state('');
  let sendError = $state('');
  let sending = $state(false);
  let sentMessage = $state('');
  /** La hoja que se envió: es la que leyó el bot, y contra ella se compara lo que devuelve. Sobrevive a cerrar la revisión. */
  const sentSheet = sentReview<string[][]>(() => globalThis.localStorage, (value): value is string[][] =>
    Array.isArray(value) && value.length > 0 && value.every((row) => Array.isArray(row) && row.every((cell) => typeof cell === 'string')));
  let replyIds = $state.raw<string[]>(untrack(() => sentSheet.open(slots.home)));
  let pastedProposal = $state('');
  /** Solo se vacía el texto pegado si esa misma propuesta ya se cargó y se resolvió. */
  let reviewedPastedProposal = '';
  let fetchingProposal = $state(false);
  /** Lo que eligió la persona con la casilla; mientras no la toque, manda lo que dice la hoja. */
  let formulaChoice = $state<boolean | undefined>(undefined);
  let includeChart = $state(false);
  let chartRange = $state('A1:B3');
  let lastCell = { row: 0, column: 0 };
  let formulaCount = $derived(formulaCellCount(draft.rows));
  let formulaSafe = $derived(formulaSafety(draft.rows));
  let saveFormulas = $derived(saveFormulasChoice(formulaChoice, draft.rows));
  let notCalculations = $derived(formulaSafe.unsafe.length
    ? `No son cálculos normales: ${formulaSafe.unsafe[0].cell} ${formulaSafe.unsafe[0].reason}${formulaSafe.unsafe.length > 1 ? ` (y ${formulaSafe.unsafe.length - 1} más)` : ''}.`
    : '');
  let reviewMessage = $derived(spreadsheetReviewMessage(draft, { channelId, title: page.title }));
  // Escribir el mensaje entero cuesta en una hoja grande: solo si hay uno enviado con el que comparar.
  let sent = $derived(sentMessage !== '' && isSpreadsheetReviewSent(sentMessage, reviewMessage));
  // La casilla «Celda o rango» sigue a la celda en la que se trabaja hasta que se escribe en ella.
  let rangeTouched = $state(false);
  let hovered = $state('');
  /** «A1:B3» a filas y columnas desde 0; nada si no se entiende. */
  function area(text: string) {
    const match = /^([A-Z]+)(\d+)(?::([A-Z]+)(\d+))?$/.exec(text.trim().toUpperCase());
    if (!match) return undefined;
    const column = (name: string) => [...name].reduce((n, letter) => n * 26 + letter.charCodeAt(0) - 64, 0) - 1;
    const a = { row: Number(match[2]) - 1, column: column(match[1]) };
    const b = match[3] ? { row: Number(match[4]) - 1, column: column(match[3]) } : a;
    return { top: Math.min(a.row, b.row), bottom: Math.max(a.row, b.row), left: Math.min(a.column, b.column), right: Math.max(a.column, b.column) };
  }
  const commented = $derived(draft.comments.map((item) => area(item.range)));
  const chosen = $derived(note || rangeTouched || hovered ? area(hovered || range) : undefined);

  function focusCell(row: number, column: number) {
    lastCell = { row, column };
    if (!rangeTouched && !note) range = spreadsheetCellName(row, column);
  }
  function edit(row: number, column: number, value: string) {
    typing = true;
    draft = editCell(draft, row, column, value);
  }

  const sender = createSpreadsheetSender(api.sendMessage, () => newClientId());

  function comment() {
    const next = addSheetComment(draft, range, note);
    if (next === draft) { notice = 'Indica una celda o rango válido (por ejemplo A1 o A1:B3) y escribe un comentario.'; return; }
    draft = next;
    sentMessage = '';
    note = '';
    notice = '';
    rangeTouched = false;
  }

  function restoreRevision(id: number) {
    const restored = restoreSpreadsheetRevision(draft, id);
    replaceDraft({ ...restored, comments: realignComments(draft.comments, draft.rows, restored.rows) });
    sentMessage = '';
    notice = 'Se restauró la revisión como un nuevo estado; el historial anterior se conserva.';
    void tick().then(async () => { if (!await grid?.focusCell(lastCell.row, lastCell.column)) await grid?.focusCell(0, 0); });
  }

  async function sendReview() {
    sending = true;
    sendError = '';
    const message = reviewMessage;
    const { rows } = draft;
    const result = await sender.send(channelId, message);
    sending = false;
    if (result.ok) {
      sentMessage = message;
      if (!pending.length) clearProposal();
      replyIds = expectedReplies(result.accepted as Parameters<typeof expectedReplies>[0]);
      pastedProposal = '';
      reviewedPastedProposal = '';
      sentSheet.remember(rows, replyIds);
    }
    else sendError = result.error;
  }

  // Propuesta del bot: cada cambio se ve en su celda o en su fila y se decide ahí mismo. Vive mientras la revisión
  // está abierta; lo aceptado va al borrador, con la hoja de antes en el historial.
  let root: HTMLElement | undefined = $state();
  let grid: SheetGrid | undefined = $state();
  let changes = $state.raw<SheetChange[]>([]);
  /** Cada propuesta cargada es otra: sus cambios vuelven a numerarse desde 1. */
  let batch = $state(0);
  /** ¿Se sabe qué hoja leyó el bot? Si no, no se aceptan todos de golpe. */
  let sure = $state(true);
  let current = $state<number | undefined>();
  let message = $state('');
  let warning = $state('');
  const pending = $derived(changes.filter((change) => sheetChangeState(change, draft.rows) !== 'done'));
  const columnsTouched = $derived(new Set(pending.length ? changes.flatMap((change) => (change.kind === 'cell' ? [change.column] : [])) : []));
  const barItems = $derived(pending.map((change) => ({ id: change.id, name: sheetChangeName(change), conflict: sheetChangeState(change, draft.rows) === 'conflict' })));
  const clashes = $derived(barItems.filter((item) => item.conflict).length);
  const warnings = $derived([warning, clashes && (clashes === 1 ? 'Un cambio choca con algo que has tocado tú después de pedirlo: ese no se aplica.' : `${clashes} cambios chocan con algo que has tocado tú después de pedirlos: esos no se aplican.`)].filter(Boolean).join(' '));

  // Todo resuelto, también a mano: lo enviado ya no hace falta, ni la respuesta pegada, que con el envío siguiente
  // parecería la suya. Si vuelve a quedar algo por decidir, se guarda otra vez.
  $effect(() => {
    if (!changes.length) return;
    if (pending.length) sentSheet.reopen();
    else {
      sentSheet.finish();
      pastedProposal = clearReviewedPaste(pastedProposal, reviewedPastedProposal);
      if (!pastedProposal) reviewedPastedProposal = '';
    }
  });
  function clearProposal() {
    changes = [];
    current = undefined;
    message = warning = '';
  }
  function loadProposal(text: string, requireCodeBlock = true): boolean {
    // Se lee antes de saber contra qué comparar: el ancho esperado es el de la hoja enviada, si se conoce.
    const expected = sentSheet.known() ?? draft.rows;
    const expectedColumns = expected[0]?.length ?? 0;
    const rows = readSpreadsheetProposal(text, draft.delimiter, requireCodeBlock, expectedColumns, expected.length);
    clearProposal();
    if (!rows) {
      notice = requireCodeBlock ? 'No se encontró un bloque CSV/TSV de la hoja en la respuesta del bot.' : `No se pudo leer una tabla con ${expectedColumns} columnas. Revisa el contenido pegado.`;
      return false;
    }
    const read = sentSheet.base(!requireCodeBlock, rows);
    const base = read.content ?? draft.rows;
    batch += 1;
    changes = sheetProposal(draft.rows, rows, base);
    if (!pending.length) { sentSheet.finish(); notice = 'La propuesta coincide con la hoja actual.'; return true; }
    sure = read.sure;
    notice = '';
    message = pending.length === 1 ? 'El bot propone un cambio.' : `El bot propone ${pending.length} cambios.`;
    const gone = pending.filter((change) => change.kind === 'remove').length;
    warning = [
      !sure && 'No se sabe qué versión de la hoja leyó el bot: si cambiaste algo después de pedírselo, puede salir aquí como cambio suyo. Mira cada uno antes de aceptarlo; por eso no se pueden aceptar todos de golpe.',
      gone > 2 && gone > base.length / 2 && 'La respuesta trae muchas menos filas que tu hoja: quizá el bot solo ha devuelto una parte. Míralo antes de quitar nada.',
      rows[0].length !== expectedColumns && `La respuesta tiene ${rows[0].length} columnas y tu hoja, ${expectedColumns}: comprueba que cada dato caiga en la suya.`,
    ].filter(Boolean).join(' ');
    current = pending[0].id;
    return true;
  }

  async function fetchProposal() {
    if (!replyIds.length) return;
    fetchingProposal = true;
    const pressed = document.activeElement;
    try {
      const { messages } = await api.channelHistory(channelId, 100);
      const reply = replyForReview(messages, replyIds);
      // Si la persona ha seguido con otra cosa, no se le quita el foco: F8 la lleva.
      const waiting = document.activeElement === pressed || document.activeElement === document.body;
      if (!reply) notice = 'El bot aún no ha respondido a esta revisión.';
      else if (loadProposal(reply.text) && pending.length && waiting) await grid?.show();
    } catch (error) { notice = `No se pudo leer la respuesta del bot: ${String(error)}`; }
    finally { fetchingProposal = false; }
  }

  async function reviewPastedProposal() {
    if (loadProposal(pastedProposal, false)) {
      reviewedPastedProposal = pastedProposal;
      if (pending.length) await grid?.show();
    }
  }

  async function step(by: 1 | -1) {
    if (!pending.length) return;
    const at = pending.findIndex((change) => change.id === current);
    current = pending[at < 0 ? (by > 0 ? 0 : pending.length - 1) : (at + by + pending.length) % pending.length].id;
    message = '';
    await grid?.show();
  }
  const summary = () => {
    const [yes, no] = (['accepted', 'rejected'] as const).map((status) => changes.filter((change) => change.status === status).length);
    return `Todo decidido: ${yes} ${yes === 1 ? 'aceptado' : 'aceptados'} y ${no} ${no === 1 ? 'rechazado' : 'rechazados'}.`;
  };
  async function decide(ids: number[], accept: boolean) {
    const at = pending.findIndex((change) => change.id === ids[0]);
    if (at < 0) return;
    const change = pending[at];
    const apply = () => {
      const result = decideSheetChanges(draft, changes, ids, accept);
      draft = result.draft;
      changes = result.changes;
      const left = pending.length;
      // Sigue en la próxima decisión, que ocupa el lugar de esta.
      current = pending[Math.min(at, left - 1)]?.id;
      const name = sheetChangeName(change);
      message = !left ? summary() : ids.length > 1 ? `Queda${left === 1 ? ' 1' : `n ${left}`} por decidir.`
        : `${name[0].toUpperCase()}${name.slice(1)}: ${accept ? 'aceptado' : 'rechazado'}. Queda${left === 1 ? ' 1' : `n ${left}`}.`;
    };
    if (ids.length === 1 && grid) await grid.settling(change.id, apply); else apply();
    decisionGuard.replaced();
    // Dónde ha quedado: aceptar otras filas la mueve.
    const now = changes.find((item) => item.id === change.id)!;
    if (current !== undefined) await grid?.show();
    else await grid?.focusCell(Math.min(now.row, draft.rows.length - 1), now.kind === 'cell' ? now.column : 0);
    // La celda responde: se ve dónde ha caído lo aceptado.
    if (accept && ids.length === 1 && now.kind !== 'remove') void grid?.celebrate(now.row, now.kind === 'cell' ? now.column : undefined);
  }
  const stranded = $derived(pending.length ? strandedFormulas(draft.rows, pending) : []);
  const notesOf = (change: SheetChange) => sheetChangeNotes(change, draft.rows, stranded, commented);
  // Con miles de cambios, buscar cada uno en la lista se notaría.
  const byId = $derived(new Map(changes.map((change) => [change.id, change])));
  function detail(id: number) {
    const change = byId.get(id)!;
    const notes = notesOf(change);
    if (change.kind === 'cell') return { before: change.before, after: change.after, notes };
    const cells = change.cells.filter(Boolean).join(' · ') || 'fila vacía';
    return change.kind === 'remove' ? { before: cells, after: '', gone: true, notes } : { before: '', after: cells, notes };
  }
  function keys(event: KeyboardEvent) {
    // También sin foco en ningún sitio, como queda al pulsar en un hueco de la hoja.
    if (event.key !== 'F8' || !pending.length || event.defaultPrevented || !(event.target === document.body || root?.contains(event.target as Node))) return;
    event.preventDefault();
    void step(event.shiftKey ? -1 : 1);
  }

  function download() {
    const omittedCharacters = xmlInvalidCharacterCount(draft.rows);
    let bytes: Uint8Array;
    try { bytes = serializeXlsx(draft.rows, { saveFormulas, ...(includeChart ? { chartRange } : {}) }); }
    catch (error) { notice = error instanceof Error ? error.message : 'El rango del gráfico no es válido.'; return; }
    const fileName = `${page.title.replace(/[^\p{L}\p{N}._-]+/gu, '-').replace(/^-|-$/g, '') || 'hoja'}.xlsx`;
    notice = xlsxExportNotice(fileName, { omitted: omittedCharacters, formulaCells: formulaCount, saveFormulas });
    const blob = new Blob([bytes.buffer as ArrayBuffer], { type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = fileName;
    anchor.click();
    URL.revokeObjectURL(url);
  }
</script>

<svelte:window onkeydown={keys} />

<section class="sheet-draft wv" aria-labelledby="spreadsheet-draft-heading" bind:this={root}>
  <div class="header">
    <div>
      <h3 id="spreadsheet-draft-heading">Revisar hoja «{page.title}»</h3>
      <p class="hint">Borrador guardado en este dispositivo. El XLSX lleva datos y fórmulas compatibles, sin los comentarios. Enviar al chat no guarda ni publica la página.</p>
    </div>
    <button class="btn quiet" type="button" onclick={() => { if (keeper.leave('close')) onclose(); }}>Cerrar revisión</button>
  </div>
  <DraftNotices {view} {older} {vanished} onmine={() => keeper.settle(true)} ontheirs={() => keeper.settle(false)} onsave={() => keeper.persist(true)} onleave={onclose}
    onresume={openDraft} onnew={() => { if (openKey === slots.home) olderSeen = true; else openDraft(slots.home); }} ondiscard={discardOlder} />
  <div class="toolbar">
    <div class="comment-bar">
      <label class="sr-only" for="sheet-range">Celda o rango</label>
      <input id="sheet-range" bind:value={range} oninput={() => (rangeTouched = true)} placeholder="A1:B3" />
      <label class="sr-only" for="sheet-note">Comentario</label>
      <input id="sheet-note" bind:value={note} placeholder="Comentario para esa celda o rango…" onkeydown={(event) => event.key === 'Enter' && comment()} />
      <button class="btn quiet" type="button" onclick={comment}>Anclar comentario</button>
    </div>
    <div class="export-bar">
      <label class="formula-option"><input type="checkbox" checked={saveFormulas} onchange={(event) => (formulaChoice = event.currentTarget.checked)} /> Guardar fórmulas</label>
      <label class="formula-option"><input type="checkbox" bind:checked={includeChart} /> Incluir gráfico local</label>
      {#if includeChart}<label for="chart-range">Rango del gráfico</label><input id="chart-range" bind:value={chartRange} placeholder="A1:B3" />{/if}
      <button class="btn" type="button" onclick={download}>Descargar XLSX</button>
      <span class="formulas" aria-live="polite">{formulaCount} {formulaCount === 1 ? 'celda' : 'celdas'} con «=» {saveFormulas ? 'se escribirán como fórmulas' : 'se guardarán como texto'}{notCalculations ? `. ${notCalculations}` : ''}</span>
    </div>
  </div>
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
  <div class="review">
    {#if pending.length || message}
      {#key batch}
        <ProposalBar items={barItems} {current} {message} warning={warnings} {detail} onstep={(by) => void step(by)} onall={(ids, accept) => void decide(ids, accept)}
          allowAll={sure} keeps="La hoja de antes queda en «Historial local», por si quieres volver." />
      {/key}
    {/if}
    <SheetGrid bind:this={grid} rows={draft.rows} open={pending} {columnsTouched} {batch} {current} {commented} {chosen} {notesOf}
      onedit={edit} onfocuscell={focusCell} oncurrent={(id) => { if (current !== id) { current = id; message = ''; } }} ondecide={(id, accept) => void decide([id], accept)} />
  </div>
  {#if draft.comments.length}
    <ul class="notes" aria-label="Comentarios anclados">
      {#each draft.comments as item (item.id)}<li onpointerenter={() => (hovered = item.range)} onpointerleave={() => (hovered = '')}><strong>{item.range}:</strong> {item.note}</li>{/each}
    </ul>
  {/if}
  <section class="proposal" aria-label="Propuesta del bot">
    <h4>Propuesta del bot</h4>
    <p class="hint">Cada cambio se ve en su celda o en su fila, con lo de antes tachado, y lo decides ahí. F8 lleva al siguiente y Mayús+F8 al anterior.</p>
    <button class="btn" type="button" onclick={fetchProposal} disabled={fetchingProposal || !replyIds.length}>
      {fetchingProposal ? 'Buscando…' : 'Traer respuesta del bot a esta revisión'}
    </button>
    <label for="sheet-proposal">O pega aquí la tabla CSV/TSV que devolvió el bot</label>
    <textarea id="sheet-proposal" bind:value={pastedProposal} rows="4"></textarea>
    <button class="btn" type="button" onclick={reviewPastedProposal}>Revisar propuesta</button>
  </section>
  {#if draft.revisions.length}
    <section class="revisions" aria-label="Historial de revisiones">
      <h4>Historial local</h4>
      <ul>
        {#each draft.revisions as revision (revision.id)}
          <li><span id={`revision-label-${revision.id}`}>{revision.label}</span> <button class="btn quiet" type="button" aria-describedby={`revision-label-${revision.id}`} onclick={() => restoreRevision(revision.id)}>Restaurar revisión</button></li>
        {/each}
      </ul>
    </section>
  {/if}
  <button class="btn primary" type="button" onclick={sendReview} disabled={sending || sent}>{sending ? 'Enviando…' : sent ? 'Revisión enviada' : 'Enviar cambios al chat'}</button>
  {#if sent}<p class="notice" role="status">Revisión enviada al chat del canal.</p>{/if}
  {#if sendError}<p class="notice bad" role="alert">{sendError}</p>{/if}
</section>

<style>
  .sheet-draft { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; min-width: 0; font-weight: 500; }
  .header { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: 8px 16px; }
  .header > div { flex: 1 1 260px; min-width: 0; }
  h3 { margin: 0; font-size: 20px; font-weight: 700; color: var(--text-strong); overflow-wrap: anywhere; }
  h4 { margin: 0; font-size: 16px; font-weight: 700; color: var(--text-strong); }
  p { margin: 0; }
  .hint { max-width: 74ch; color: var(--muted); font-size: 13px; font-weight: 500; line-height: 1.5; }
  .notice { padding: 10px 14px; border-radius: var(--r-2); background: var(--neutral-wash); color: var(--text-strong); font-size: 14px; overflow-wrap: anywhere; }
  .notice.bad { background: var(--error-wash); }
  .toolbar { display: grid; gap: 8px; padding: 8px; border-radius: 14px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); font-size: 13.5px; }
  .comment-bar, .export-bar { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 14px; min-width: 0; }
  .comment-bar { gap: 6px; }
  #sheet-range { width: 6.5rem; text-align: center; font-variant-numeric: tabular-nums; font-weight: 600; }
  #sheet-note { flex: 1 1 12rem; }
  #chart-range { width: 6.5rem; }
  .export-bar { padding-inline-start: 6px; color: var(--soft); }
  .formula-option { display: inline-flex; align-items: center; gap: 7px; min-height: 32px; cursor: pointer; }
  .formulas { color: var(--muted); font-size: 12.5px; }
  .review { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; }
  ul { list-style: none; margin: 0; padding: 0; }
  .notes { display: flex; flex-wrap: wrap; gap: 8px; }
  .notes li { padding: 9px 13px; border-radius: 12px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); font-size: 14px; overflow-wrap: anywhere; }
  .notes strong { color: var(--yellow); }
  .proposal, .revisions { display: grid; grid-template-columns: minmax(0, 1fr); justify-items: start; gap: 9px; margin-top: 12px; }
  .proposal label { font-size: 13px; color: var(--soft); }
  .proposal textarea { width: 100%; font-family: var(--mono); font-size: 13px; }
  .revisions ul { width: 100%; }
  .revisions li { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 4px 12px; border-top: 1px solid var(--line); min-height: 44px; font-size: 14px; }
  .sheet-draft > .primary { justify-self: start; }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
</style>
