<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from './api';
  import { newClientId } from './chat';
  import {
    acceptAllHunks, acceptHunk, addComment, clearProposal, createDraft, createReviewSender, editDraft, editHunk,
    expectedReplies, extractProposal, isCurrentVersion, loadProposal, markSent, rejectAllHunks, rejectHunk, removeComment,
    replyForReview, restoreVersion, reviewMessage, saveVersion, type DocumentDraft,
  } from './document-draft';
  import type { ChannelPage } from './types';

  // Borrador solo en memoria, con su historial de versiones: cerrar la revisión lo descarta.
  // Se puede mandar una copia al chat del canal como mensaje; la página no se publica ni se modifica.
  let { page, channelId, onclose }: { page: ChannelPage; channelId: string; onclose: () => void } = $props();
  // Se parte de la página al abrir la revisión; ChannelPages recrea el componente por página.
  let draft: DocumentDraft = $state(createDraft(untrack(() => page)));
  let editor: HTMLTextAreaElement | undefined = $state();
  let note = $state('');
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

  const sender = createReviewSender(api.sendMessage, () => newClientId());
  let sending = $state(false);
  let sent = $state('');
  let sendError = $state('');

  async function sendReview() {
    sending = true;
    sent = '';
    sendError = '';
    const markdown = draft.markdown;
    const result = await sender.send(channelId, reviewMessage(draft, { channelId, pageTitle: page.title }));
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
  }

  const timeFormat = new Intl.DateTimeFormat('es-ES', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  let versions = $derived([...draft.history].reverse());
</script>

<section class="draft" aria-labelledby="document-draft-heading">
  <div class="draft-header">
    <h3 id="document-draft-heading">Revisar «{page.title}»</h3>
    <button class="btn" type="button" onclick={onclose}>Cerrar revisión</button>
  </div>
  <p class="hint">
    Borrador local sobre la versión {draft.baseVersion}. No se guarda: al cerrar se descarta.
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
        </li>
      {/each}
    </ul>
  {:else}
    <p class="hint">Aún no hay comentarios.</p>
  {/if}

  <div class="send">
    <button class="btn" type="button" onclick={sendReview} disabled={sending} aria-busy={sending}>
      {sending ? 'Enviando…' : sendError ? 'Reintentar envío' : 'Enviar cambios al chat'}
    </button>
  </div>
  {#if sent}<p role="status">{sent}</p>{/if}
  {#if sendError}<p role="alert">{sendError}</p>{/if}

  <section class="proposal" aria-labelledby="document-proposal-heading">
    <h4 id="document-proposal-heading">Propuesta del bot</h4>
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
          onclick={() => withVersion('Antes de cerrar la propuesta', clearProposal)}>Cerrar propuesta</button>
      </div>
      <ol class="hunks" aria-label="Cambios propuestos">
        {#each draft.proposal.hunks as hunk (hunk.id)}
          <li class={hunk.status}>
            <p class="meta">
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
                  <button class="btn" type="button"
                    onclick={() => withVersion(`Antes de aceptar el cambio ${hunk.id}`, (current) => acceptHunk(current, hunk.id))}>
                    Aceptar
                  </button>
                {/if}
                <button class="btn" type="button"
                  onclick={() => withVersion(`Antes de rechazar el cambio ${hunk.id}`, (current) => rejectHunk(current, hunk.id))}>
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
    <h4 id="document-history-heading">Historial del borrador</h4>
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
            <strong>{version.label}</strong>
            <span class="meta">
              · {timeFormat.format(version.at)} · {version.markdown.length} caracteres
              · {version.comments.length} {version.comments.length === 1 ? 'comentario' : 'comentarios'}
              {#if version.proposal}· con propuesta del bot{/if}
            </span>
          </p>
          {#if current}
            <p class="meta">Es el estado actual.</p>
          {:else}
            <button class="btn" type="button" onclick={() => restore(version.id)}>Volver a esta versión</button>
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
