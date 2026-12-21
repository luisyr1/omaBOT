<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from './api';
  import { newClientId } from './chat';
  import {
    addSheetComment, createSpreadsheetDraft, createSpreadsheetSender, editCell, extractSpreadsheet,
    formulaCellCount, xmlInvalidCharacterCount,
    isSpreadsheetReviewSent,
    serializeDelimited, serializeXlsx, spreadsheetReviewMessage, type SpreadsheetDraft,
  } from './spreadsheet-draft';
  import type { ChannelPage } from './types';

  let { page, channelId, onclose }: { page: ChannelPage; channelId: string; onclose: () => void } = $props();
  const sheet = extractSpreadsheet(untrack(() => page.markdown));
  const storageKey = untrack(() => `omabot.spreadsheet-draft.v1:${channelId}:${page.id}`);
  function restoreDraft(): SpreadsheetDraft {
    const initial = createSpreadsheetDraft(sheet?.source ?? '', sheet?.format ?? 'csv');
    try {
      const saved = globalThis.localStorage?.getItem(storageKey);
      if (!saved) return initial;
      const value = JSON.parse(saved) as Partial<SpreadsheetDraft>;
      if (value.source !== initial.source || value.delimiter !== initial.delimiter
        || !Array.isArray(value.rows) || !value.rows.every((row) => Array.isArray(row) && row.every((cell) => typeof cell === 'string'))
        || !Array.isArray(value.comments) || !value.comments.every((item) => typeof item?.range === 'string' && typeof item?.note === 'string')) return initial;
      return { ...initial, ...value } as SpreadsheetDraft;
    } catch { return initial; }
  }
  let draft: SpreadsheetDraft = $state(restoreDraft());
  let range = $state('A1');
  let note = $state('');
  let notice = $state('');
  let sendError = $state('');
  let sending = $state(false);
  let sentMessage = $state('');
  let saveFormulas = $state(false);
  let includeChart = $state(false);
  let chartRange = $state('A1:B3');
  $effect(() => {
    try { globalThis.localStorage?.setItem(storageKey, JSON.stringify(draft)); } catch { /* El borrador sigue disponible en memoria. */ }
  });
  let formulaCount = $derived(formulaCellCount(draft.rows));
  let reviewMessage = $derived(spreadsheetReviewMessage(draft, { channelId, title: page.title }));
  let sent = $derived(isSpreadsheetReviewSent(sentMessage, reviewMessage));
  const sender = createSpreadsheetSender(api.sendMessage, () => newClientId());

  function comment() {
    const next = addSheetComment(draft, range, note);
    if (next === draft) { notice = 'Indica una celda o rango válido (por ejemplo A1 o A1:B3) y escribe un comentario.'; return; }
    draft = next;
    sentMessage = '';
    note = '';
    notice = '';
  }

  async function sendReview() {
    sending = true;
    sendError = '';
    const message = reviewMessage;
    const result = await sender.send(channelId, message);
    sending = false;
    if (result.ok) sentMessage = message;
    else sendError = result.error;
  }

  function download() {
    const omittedCharacters = xmlInvalidCharacterCount(draft.rows);
    let bytes: Uint8Array;
    try { bytes = serializeXlsx(draft.rows, { saveFormulas, ...(includeChart ? { chartRange } : {}) }); }
    catch (error) { notice = error instanceof Error ? error.message : 'El rango del gráfico no es válido.'; return; }
    notice = omittedCharacters
      ? `Se omitieron ${omittedCharacters} caracteres no permitidos por XML 1.0 al crear el XLSX.`
      : '';
    const blob = new Blob([bytes.buffer as ArrayBuffer], { type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `${page.title.replace(/[^\p{L}\p{N}._-]+/gu, '-').replace(/^-|-$/g, '') || 'hoja'}.xlsx`;
    anchor.click();
    URL.revokeObjectURL(url);
  }
</script>

<section class="sheet-draft" aria-labelledby="spreadsheet-draft-heading">
  <div class="header">
    <h3 id="spreadsheet-draft-heading">Revisar hoja «{page.title}»</h3>
    <button class="btn" type="button" onclick={onclose}>Cerrar revisión</button>
  </div>
  <p class="hint">Borrador guardado en este dispositivo. Descarga una copia XLSX con datos y fórmulas compatibles; los comentarios del editor no se incluyen. Enviar al chat es una acción aparte y no guarda ni publica la página.</p>
  <div class="toolbar">
    <label for="sheet-range">Celda o rango</label>
    <input id="sheet-range" bind:value={range} placeholder="A1:B3" />
    <label for="sheet-note">Comentario</label>
    <input id="sheet-note" bind:value={note} onkeydown={(event) => event.key === 'Enter' && comment()} />
    <button class="btn" type="button" onclick={comment}>Anclar comentario</button>
    <label class="formula-option"><input type="checkbox" bind:checked={saveFormulas} /> Guardar fórmulas</label>
    <span aria-live="polite">{formulaCount} {formulaCount === 1 ? 'celda' : 'celdas'} con «=» {saveFormulas ? 'se escribirán como fórmulas' : 'se guardarán como texto'}</span>
    <label class="formula-option"><input type="checkbox" bind:checked={includeChart} /> Incluir gráfico local</label>
    {#if includeChart}<label for="chart-range">Rango del gráfico</label><input id="chart-range" bind:value={chartRange} placeholder="A1:B3" />{/if}
    <button class="btn" type="button" onclick={download}>Descargar XLSX</button>
  </div>
  {#if notice}<p role="status">{notice}</p>{/if}
  <div class="grid-wrap">
    <table>
      <caption>Hoja editable; cada campo contiene el valor CSV/TSV original</caption>
      <tbody>
        {#each draft.rows as row, rowIndex (rowIndex)}
          <tr>
            <th scope="row">{rowIndex + 1}</th>
            {#each row as value, columnIndex (`${rowIndex}-${columnIndex}`)}
              <td><label class="sr-only" for={`cell-${rowIndex}-${columnIndex}`}>Fila {rowIndex + 1}, columna {columnIndex + 1}</label><input id={`cell-${rowIndex}-${columnIndex}`} value={value} oninput={(event) => (draft = editCell(draft, rowIndex, columnIndex, event.currentTarget.value))} /></td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if draft.comments.length}
    <ul aria-label="Comentarios anclados">
      {#each draft.comments as item (item.id)}<li><strong>{item.range}:</strong> {item.note}</li>{/each}
    </ul>
  {/if}
  <button class="btn primary" type="button" onclick={sendReview} disabled={sending || sent}>{sending ? 'Enviando…' : sent ? 'Revisión enviada' : 'Enviar cambios al chat'}</button>
  {#if sent}<p role="status">Revisión enviada al chat del canal.</p>{/if}
  {#if sendError}<p role="alert">{sendError}</p>{/if}
</section>

<style>
  .sheet-draft { display: grid; gap: .8rem; min-width: 0; }
  .header, .toolbar { display: flex; align-items: center; flex-wrap: wrap; gap: .55rem; }
  h3 { margin: 0 auto 0 0; }
  .hint { margin: 0; color: var(--muted); }
  .toolbar input { min-width: 8rem; }
  .grid-wrap { position: relative; max-width: 100%; overflow: auto; border: 1px solid var(--line); border-radius: .5rem; }
  table { border-collapse: collapse; width: max-content; min-width: 100%; }
  th, td { border: 1px solid var(--line); padding: .2rem; }
  th { min-width: 2rem; background: var(--panel); }
  td input { min-width: 9rem; width: 100%; border: 0; background: transparent; padding: .45rem; color: inherit; }
  td input:focus { outline: 2px solid var(--accent); outline-offset: -2px; }
  caption { text-align: left; padding: .5rem; color: var(--muted); }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
</style>
