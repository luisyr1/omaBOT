<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api } from './api';
  import { newClientId } from './chat';
  import {
    acceptAllHunks, acceptHunk, addComment, clearProposal, createDraft, createReviewSender, editDraft, editHunk,
    expectedReplies, extractProposal, isCurrentVersion, loadProposal, markSent, rejectAllHunks, rejectHunk, removeComment,
    reanchorComment, replyForReview, reportExportInputs, restoreVersion, reviewMessage, reviewPayloadBytes, saveVersion, draftStorageKey,
    restoreDraft, type DocumentDraft,
  } from './document-draft';
  import type { ChannelPage } from './types';

  // El borrador y su historial se guardan en el almacenamiento local de esta conversación.
  let { page, channelId, botId, onclose }: { page: ChannelPage; channelId: string; botId?: string; onclose: () => void } = $props();
  // Se parte de la página al abrir la revisión; ChannelPages recrea el componente por página.
  const storageKey = draftStorageKey(channelId, untrack(() => page.id));
  function readLocalDraft(): DocumentDraft {
    try { return restoreDraft(globalThis.localStorage?.getItem(storageKey) ?? null, untrack(() => page)); }
    catch { return createDraft(untrack(() => page)); }
  }
  let draft: DocumentDraft = $state(readLocalDraft());
  $effect(() => {
    try { globalThis.localStorage?.setItem(storageKey, JSON.stringify(draft)); }
    catch { /* Si el perfil no permite almacenamiento, el borrador sigue disponible mientras la vista está abierta. */ }
  });
  let editor: HTMLTextAreaElement | undefined = $state();
  let heading: HTMLElement | undefined = $state();
  let proposalHeading: HTMLElement | undefined = $state();
  let historyHeading: HTMLElement | undefined = $state();
  let root: HTMLElement | undefined = $state();
  let note = $state('');

  // Con teclado, el botón pulsado suele desaparecer al cambiar la vista («Revisar», «Traer la
  // respuesta», «Aceptar», «Volver a esta versión»): el foco pasa a donde sigue el trabajo
  // en vez de perderse en el `body`.
  async function focusAfterChange(target: () => HTMLElement | null | undefined) {
    await tick();
    target()?.focus();
  }
  onMount(() => { heading?.focus(); });
  let notice = $state('');

  function edit(event: Event) {
    draft = editDraft(draft, (event.currentTarget as HTMLTextAreaElement).value);
  }

  function comment() {
    const start = editor?.selectionStart ?? 0;
    const end = editor?.selectionEnd ?? 0;
    const next = addComment(draft, start, end, note);
    if (next === draft) {
      notice = start === end ? 'Selecciona un texto del borrador para comentarlo.' : 'Escribe una nota y selecciona un texto.';
      return;
    }
    draft = next;
    note = '';
    notice = '';
  }

  function reanchor(id: number) {
    const start = editor?.selectionStart ?? 0;
    const end = editor?.selectionEnd ?? 0;
    const next = reanchorComment(draft, id, start, end);
    if (next === draft) {
      notice = 'Selecciona un fragmento vigente del borrador para reanclar el comentario.';
      return;
    }
    draft = reanchorComment(saveVersion(draft, 'Antes de reanclar un comentario'), id, start, end);
    notice = 'Comentario reanclado al texto seleccionado.';
  }

  // El canal de origen queda ligado al abrir la página; el editor no puede redirigir el envío.
  const sender = createReviewSender(api.sendMessage, channelId, () => newClientId());
  let sending = $state(false);
  let sent = $state('');
  let sendError = $state('');
  let exporting = $state(false);
  let exportNotice = $state('');
  let exportError = $state('');
  let exportedFile: { path: string; format: 'DOCX' | 'PDF' } | null = $state(null);
  let exportedPair: { docx: string; pdf: string } | null = $state(null);
  let templateDialog = $state(false);
  let selectedTemplate = $state('informe');
  const reportTemplates = [
    { id: 'informe', name: 'Informe', sections: ['Resumen', 'Análisis', 'Conclusiones'], footer: 'Informe preparado desde la revisión indicada.' },
    { id: 'ejecutivo', name: 'Resumen ejecutivo', sections: ['Resumen ejecutivo', 'Hallazgos', 'Acciones'], footer: 'Resumen ejecutivo · OmaBOT' },
  ];
  const currentTemplate = $derived(reportTemplates.find((item) => item.id === selectedTemplate) ?? reportTemplates[0]);

  async function exportTemplatedReport() {
    if (!botId) return;
    exporting = true;
    templateDialog = false;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      // Congela una sola revisión; el DOCX queda disponible aunque falle el PDF.
      const inputs = reportExportInputs({ botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown, comments: draft.comments });
      const result = await api.exportOfficeReportTemplate({
        ...inputs.pdf,
        template: { sections: currentTemplate.sections, footer: currentTemplate.footer },
      });
      if (result.pdf && result.docx.source === 'workspace' && result.pdf.source === 'workspace') {
        exportedPair = { docx: result.docx.path, pdf: result.pdf.path };
      } else if (result.docx.source === 'workspace') {
        exportedFile = { path: result.docx.path, format: 'DOCX' };
      }
      exportNotice = result.pdf
        ? `DOCX y PDF de la revisión ${inputs.pdf.revision} guardados con «${currentTemplate.name}» en la Biblioteca.${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`
        : `DOCX de la revisión ${inputs.pdf.revision} guardado con «${currentTemplate.name}» en la Biblioteca; no se generó el PDF.${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `No se guardó la pareja DOCX/PDF. El borrador sigue intacto. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function exportReport(format: 'DOCX' | 'PDF') {
    if (!botId) return;
    exporting = true;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      const inputs = reportExportInputs({
        botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown,
        comments: draft.comments,
      });
      const result = format === 'DOCX'
        ? await api.exportOfficeReportDocx(inputs.docx)
        : await api.exportOfficeReportPdf(inputs.pdf);
      if (result.file.source === 'workspace') exportedFile = { path: result.file.path, format };
      exportNotice = `${format} guardado en la Biblioteca: ${result.name}${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `No se ha exportado el ${format}; no se ha guardado un archivo parcial. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function exportPairedReport() {
    if (!botId) return;
    exporting = true;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      // Ambas peticiones salen de una sola instantánea del borrador y comparten revisión y fuentes.
      const inputs = reportExportInputs({
        botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown,
        comments: draft.comments,
      });
      const docx = await api.exportOfficeReportDocx(inputs.docx);
      const pdf = await api.exportOfficeReportPdf(inputs.pdf);
      if (docx.file.source === 'workspace' && pdf.file.source === 'workspace') {
        exportedPair = { docx: docx.file.path, pdf: pdf.file.path };
      }
      const warnings = [...docx.warnings, ...pdf.warnings];
      exportNotice = `DOCX y PDF de la revisión ${inputs.docx.revision} guardados en la Biblioteca: ${docx.name} y ${pdf.name}${warnings.length ? ` ${warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `La pareja DOCX/PDF no se ha completado. Si el primer formato llegó a guardarse, conserva su versión; vuelve a generar ambos desde la revisión actual. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function openPairedFile(format: 'DOCX' | 'PDF') {
    if (!botId || !exportedPair) return;
    const path = format === 'DOCX' ? exportedPair.docx : exportedPair.pdf;
    try {
      await api.openBotLibraryFile(botId, { source: 'workspace', path });
    } catch (e) {
      exportError = `El ${format} está guardado, pero no se pudo abrir: ${String(e)}`;
    }
  }

  async function openExport() {
    if (!botId || !exportedFile) return;
    try {
      await api.openBotLibraryFile(botId, { source: 'workspace', path: exportedFile.path });
    } catch (e) {
      exportError = `El ${exportedFile.format} está guardado, pero no se pudo abrir: ${String(e)}`;
    }
  }

  async function sendReview() {
    sending = true;
    sent = '';
    sendError = '';
    const markdown = draft.markdown;
    const context = { channelId, pageTitle: page.title };
    const result = await sender.send(
      reviewMessage(draft, context),
      reviewPayloadBytes(draft, context),
    );
    sending = sender.sending;
    if (result.ok) {
      draft = saveVersion(markSent(draft, markdown), 'Tras enviar la revisión al chat');
      replyIds = expectedReplies(result.accepted);
      sent = result.accepted.delivery === 'queued'
        ? 'Revisión enviada: espera en la cola del chat del canal.'
        : 'Revisión enviada al chat del canal.';
    } else {
      sendError = result.error;
    }
  }

  // Propuesta del bot (corte 3): se revisa como cambios marcados y lo aceptado solo
  // cambia este borrador local.
  // Ids de las respuestas al último envío: solo esas se ofrecen como propuesta.
  let replyIds: string[] = $state([]);
  let pasted = $state('');
  let fetching = $state(false);
  let proposalNotice = $state('');

  function review(text: string) {
    withVersion('Antes de cargar la propuesta del bot', (current) => loadProposal(current, extractProposal(text)));
    const count = draft.proposal?.hunks.length ?? 0;
    proposalNotice = count ? '' : 'La propuesta coincide con el texto enviado: no hay cambios que revisar.';
    void focusAfterChange(() => proposalHeading);
  }

  function decideHunk(id: number, label: string, change: (current: DocumentDraft) => DocumentDraft) {
    withVersion(label, change);
    void focusAfterChange(() => root?.querySelector<HTMLElement>(`#hunk-status-${id}`));
  }

  function reviewPasted() {
    if (!pasted.trim()) {
      proposalNotice = 'Pega la versión del bot para revisarla.';
      return;
    }
    review(pasted);
    pasted = '';
  }

  async function fetchReply() {
    fetching = true;
    proposalNotice = '';
    try {
      const { messages } = await api.channelHistory(channelId, 100);
      const reply = replyForReview(messages, replyIds);
      if (reply) review(reply.text);
      else proposalNotice = 'El bot aún no ha respondido a esta revisión. Espera a que termine y vuelve a intentarlo.';
    } catch (e) {
      proposalNotice = `No se ha podido leer el chat del canal: ${String(e)}`;
    } finally {
      fetching = false;
    }
  }

  const statusLabel = { pending: 'Pendiente', accepted: 'Aceptado', rejected: 'Rechazado', conflict: 'En conflicto' };
  let pendingCount = $derived(draft.proposal?.hunks.filter((hunk) => hunk.status === 'pending').length ?? 0);

  // Historial local (corte 4): se guarda una versión antes de cada paso que cambia mucho
  // el borrador, y a mano. Vive en memoria con el borrador y se descarta al cerrar.
  let historyNotice = $state('');

  /** Guarda el estado actual con `label` y luego aplica `change`. */
  function withVersion(label: string, change: (current: DocumentDraft) => DocumentDraft) {
    draft = change(saveVersion(draft, label));
  }

  function saveNow() {
    const next = saveVersion(draft, 'Guardada a mano');
    historyNotice = next === draft ? 'No hay cambios desde la última versión guardada.' : 'Versión guardada.';
    draft = next;
  }

  function restore(id: number) {
    const label = draft.history.find((version) => version.id === id)?.label ?? '';
    draft = restoreVersion(draft, id);
    proposalNotice = '';
    historyNotice = `Has vuelto a «${label}». El estado anterior queda guardado en el historial.`;
    void focusAfterChange(() => historyHeading);
  }

  const timeFormat = new Intl.DateTimeFormat('es-ES', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  let versions = $derived([...draft.history].reverse());
</script>

<section class="draft" aria-labelledby="document-draft-heading" bind:this={root}>
  <div class="draft-header">
    <h3 id="document-draft-heading" tabindex="-1" bind:this={heading}>Revisar «{page.title}»</h3>
    <button class="btn" type="button" onclick={onclose}>Cerrar revisión</button>
  </div>
  <p class="hint">
    Borrador local sobre la versión {draft.baseVersion}. Se recupera al volver a abrir esta página en esta conversación.
    «Enviar cambios al chat» manda una copia al chat del canal sin publicar la página.
  </p>

  <label for="document-draft-text">Markdown del borrador</label>
  <textarea id="document-draft-text" bind:this={editor} value={draft.markdown} oninput={edit} rows="14" spellcheck="true"></textarea>

  <div class="add">
    <label for="document-draft-note">Nota sobre el texto seleccionado</label>
    <input id="document-draft-note" type="text" bind:value={note} />
    <button class="btn" type="button" onclick={comment}>Comentar selección</button>
  </div>
  {#if notice}<p role="status">{notice}</p>{/if}

  {#if draft.comments.length}
    <ul class="comments" aria-label="Comentarios del borrador">
      {#each draft.comments as item (item.id)}
        <li class:stale={item.stale}>
          <blockquote>{item.quote}</blockquote>
          <p>{item.note}</p>
          <p class="meta">
            {#if item.stale}Desfasado: el texto comentado ya no está.{:else}Aparición {item.occurrence + 1}{/if}
          </p>
          <button class="btn" type="button"
            onclick={() => withVersion('Antes de quitar un comentario', (current) => removeComment(current, item.id))}>
            Quitar comentario
          </button>
          {#if item.stale}
            <button class="btn" type="button" onclick={() => reanchor(item.id)}>
              Reanclar a la selección del borrador
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="hint">Aún no hay comentarios.</p>
  {/if}

  <div class="send">
    <button class="btn" type="button" onclick={() => { templateDialog = true; }} disabled={exporting || !botId}>
      Exportar con plantilla…
    </button>
    <button class="btn" type="button" onclick={exportPairedReport} disabled={exporting || !botId} aria-busy={exporting}>
      {exporting ? 'Exportando…' : 'Exportar revisión a DOCX y PDF'}
    </button>
    <button id="send-review-button" class="btn" type="button" onclick={sendReview} disabled={sending} aria-busy={sending}>
      {sending ? 'Enviando…' : sendError ? 'Reintentar envío' : 'Enviar cambios al chat'}
    </button>
  </div>
  {#if templateDialog}
    <section class="proposal" aria-labelledby="report-template-heading">
      <h4 id="report-template-heading">Elegir plantilla de informe</h4>
      <label for="report-template">Plantilla</label>
      <select id="report-template" bind:value={selectedTemplate}>
        {#each reportTemplates as template (template.id)}<option value={template.id}>{template.name}</option>{/each}
      </select>
      <div class="hint" aria-live="polite">
        <strong>Vista previa</strong>
        <p>{page.title} · revisión {draft.baseVersion}</p>
        <ol>{#each currentTemplate.sections as section}<li>{section}</li>{/each}</ol>
        <p>{currentTemplate.footer}</p>
        <p>Contenido: {draft.markdown.slice(0, 180)}{draft.markdown.length > 180 ? '…' : ''}</p>
      </div>
      <div class="send">
        <button class="btn" type="button" onclick={() => { templateDialog = false; }}>Cancelar</button>
        <button class="btn" type="button" onclick={exportTemplatedReport} disabled={exporting || !botId} aria-busy={exporting}>
          Exportar DOCX y PDF
        </button>
      </div>
    </section>
  {/if}
  <div class="send">
    <button class="btn" type="button" onclick={() => exportReport('DOCX')} disabled={exporting || !botId} aria-busy={exporting}>
      {exporting ? 'Exportando…' : 'Exportar revisión a DOCX'}
    </button>
    <button class="btn" type="button" onclick={() => exportReport('PDF')} disabled={exporting || !botId} aria-busy={exporting}>
      {exporting ? 'Exportando…' : 'Exportar revisión a PDF'}
    </button>
    {#if exportedFile}<button class="btn" type="button" onclick={openExport}>Abrir {exportedFile.format}</button>{/if}
    {#if exportedPair}
      <button class="btn" type="button" onclick={() => openPairedFile('DOCX')}>Abrir DOCX</button>
      <button class="btn" type="button" onclick={() => openPairedFile('PDF')}>Abrir PDF</button>
    {/if}
  </div>
  <p class="hint">El DOCX incluye los comentarios de revisión. El PDF se exporta sin comentarios.</p>
  {#if !botId}<p class="hint">La exportación a la Biblioteca está disponible en canales directos con un bot.</p>{/if}
  {#if exportNotice}<p role="status">{exportNotice}</p>{/if}
  {#if exportError}<p role="alert">{exportError}</p>{/if}
  {#if sent}<p role="status">{sent}</p>{/if}
  {#if sendError}<p role="alert">{sendError}</p>{/if}

  <section class="proposal" aria-labelledby="document-proposal-heading">
    <h4 id="document-proposal-heading" tabindex="-1" bind:this={proposalHeading}>Propuesta del bot</h4>
    <p class="hint">
      Revisa cada cambio antes de incorporarlo: lo aceptado solo cambia este borrador; la página no se publica.
    </p>
    {#if !draft.proposal}
      <div class="send">
        <button class="btn" type="button" onclick={fetchReply} disabled={fetching || !replyIds.length} aria-busy={fetching}>
          {fetching ? 'Buscando…' : 'Traer la respuesta del bot a esta revisión'}
        </button>
      </div>
      {#if !replyIds.length}<p class="hint">Envía antes los cambios al chat para traer su respuesta.</p>{/if}
      <label for="document-proposal-text">O pega aquí la versión del bot</label>
      <textarea id="document-proposal-text" bind:value={pasted} rows="5"></textarea>
      <div class="send">
        <button class="btn" type="button" onclick={reviewPasted}>Revisar propuesta</button>
      </div>
    {:else}
      {#if draft.proposal.stale}
        <p role="alert">
          Has editado el borrador desde que lo enviaste: los cambios que tocan tus ediciones salen en conflicto
          y no se pueden aceptar.
        </p>
      {/if}
      <div class="send">
        <button class="btn" type="button" disabled={!pendingCount}
          onclick={() => withVersion('Antes de aceptar todos los pendientes', acceptAllHunks)}>
          Aceptar todos los pendientes ({pendingCount})
        </button>
        <button class="btn" type="button" disabled={!pendingCount}
          onclick={() => withVersion('Antes de rechazar todos los pendientes', rejectAllHunks)}>
          Rechazar todos los pendientes
        </button>
        <button class="btn" type="button"
          onclick={() => {
            withVersion('Antes de cerrar la propuesta', clearProposal);
            void focusAfterChange(() => proposalHeading);
          }}>Cerrar propuesta</button>
      </div>
      <ol class="hunks" aria-label="Cambios propuestos">
        {#each draft.proposal.hunks as hunk (hunk.id)}
          <li class={hunk.status}>
            <p class="meta" id="hunk-status-{hunk.id}" tabindex="-1">
              Cambio {hunk.id}: {statusLabel[hunk.status]}{#if hunk.inserted !== hunk.proposed} (editado){/if}
            </p>
            {#if hunk.removed}<del aria-label="Texto que se descarta">{hunk.removed}</del>{/if}
            {#if hunk.status === 'pending'}
              <label for="hunk-{hunk.id}">Texto que se incorpora</label>
              <textarea id="hunk-{hunk.id}" rows="3" value={hunk.inserted}
                oninput={(event) => (draft = editHunk(draft, hunk.id, event.currentTarget.value))}></textarea>
            {:else if hunk.inserted}
              <ins aria-label="Texto que se incorpora">{hunk.inserted}</ins>
            {/if}
            {#if hunk.status === 'conflict'}
              <p class="meta">Tu borrador cambió en esta zona: no se aplica para no pisar tus ediciones.</p>
            {/if}
            {#if hunk.status === 'pending' || hunk.status === 'conflict'}
              <div class="send">
                {#if hunk.status === 'pending'}
                  <button class="btn" type="button" aria-describedby="hunk-status-{hunk.id}"
                    onclick={() => decideHunk(hunk.id, `Antes de aceptar el cambio ${hunk.id}`, (current) => acceptHunk(current, hunk.id))}>
                    Aceptar
                  </button>
                {/if}
                <button class="btn" type="button" aria-describedby="hunk-status-{hunk.id}"
                  onclick={() => decideHunk(hunk.id, `Antes de rechazar el cambio ${hunk.id}`, (current) => rejectHunk(current, hunk.id))}>
                  Rechazar
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ol>
    {/if}
    {#if proposalNotice}<p role="status">{proposalNotice}</p>{/if}
  </section>

  <section class="history" aria-labelledby="document-history-heading">
    <h4 id="document-history-heading" tabindex="-1" bind:this={historyHeading}>Historial del borrador</h4>
    <p class="hint">
      Se guarda una versión antes de aceptar, rechazar o quitar algo, y al enviar al chat. Volver a una versión
      recupera su texto, sus comentarios y su propuesta; el estado actual queda guardado antes. Es solo local:
      no publica la página ni la guarda en la Biblioteca.
    </p>
    <div class="send">
      <button class="btn" type="button" onclick={saveNow}>Guardar versión</button>
    </div>
    {#if historyNotice}<p role="status">{historyNotice}</p>{/if}
    <ol class="versions" aria-label="Versiones guardadas">
      {#each versions as version (version.id)}
        {@const current = isCurrentVersion(draft, version.id)}
        <li class:current>
          <p>
            <strong id="document-version-{version.id}">{version.label}</strong>
            <span class="meta">
              · {timeFormat.format(version.at)} · {version.markdown.length} caracteres
              · {version.comments.length} {version.comments.length === 1 ? 'comentario' : 'comentarios'}
              {#if version.proposal}· con propuesta del bot{/if}
            </span>
          </p>
          {#if current}
            <p class="meta">Es el estado actual.</p>
          {:else}
            <button class="btn" type="button" aria-describedby="document-version-{version.id}"
              onclick={() => restore(version.id)}>Volver a esta versión</button>
          {/if}
        </li>
      {/each}
    </ol>
  </section>
</section>

<style>
  .draft { display: grid; gap: .6rem; max-width: 75ch; }
  .draft-header { display: flex; align-items: center; flex-wrap: wrap; gap: .6rem; }
  h3 { margin: 0 auto 0 0; font-size: 1.2rem; }
  .hint, .meta { color: var(--muted); font-size: .85rem; margin: 0; }
  textarea { width: 100%; font-family: var(--mono, monospace); line-height: 1.5; }
  .add { display: flex; align-items: center; flex-wrap: wrap; gap: .5rem; }
  .add input { flex: 1; min-width: 12rem; }
  .comments { list-style: none; padding: 0; display: grid; gap: .5rem; }
  .comments li { border: 1px solid var(--line); border-radius: .5rem; padding: .6rem; }
  .comments li.stale { border-style: dashed; }
  .versions { list-style: none; padding: 0; display: grid; gap: .4rem; }
  .versions li { border: 1px solid var(--line); border-radius: .5rem; padding: .5rem .6rem; display: flex; align-items: center; flex-wrap: wrap; gap: .5rem; justify-content: space-between; }
  .versions li p { margin: 0; }
  .versions li.current { border-width: 2px; }
  .proposal, .history { display: grid; gap: .5rem; border-top: 1px solid var(--line); padding-top: .6rem; }
  h4 { margin: 0; font-size: 1.05rem; }
  .send { display: flex; flex-wrap: wrap; gap: .5rem; }
  .hunks { padding-inline-start: 1.2rem; display: grid; gap: .5rem; }
  .hunks li { border: 1px solid var(--line); border-radius: .5rem; padding: .6rem; display: grid; gap: .3rem; }
  .hunks li.conflict { border-style: dashed; }
  .hunks li.rejected, .hunks li.accepted { opacity: .75; }
  del, ins { display: block; white-space: pre-wrap; font-family: var(--mono, monospace); padding: .2rem .4rem; border-radius: .3rem; }
  del { background: color-mix(in srgb, #d33 15%, transparent); }
  ins { background: color-mix(in srgb, #2a2 15%, transparent); text-decoration: none; }
  blockquote { margin: 0 0 .3rem; padding-inline-start: .6rem; border-inline-start: 3px solid var(--line); white-space: pre-wrap; }
</style>
