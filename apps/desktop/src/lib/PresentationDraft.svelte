<script lang="ts">
  import { api } from './api';
  import { newClientId } from './chat';
  import { tick, untrack } from 'svelte';
  import { addSlideComment, canSendPresentationReview, createPresentationDraft, createPresentationSender, editSlideText, isCommentStale, presentationReviewPayload, presentationStorageKey, reorderSlides, removeSlideComment, reanchorSlideComment, restorePresentationDraft, stalePresentationComments, type PresentationDraft } from './presentation-draft';
  import { serializePptx } from './presentation-pptx';
  let { channelId, onclose }: { channelId: string; onclose: () => void } = $props();
  // El borrador y sus comentarios se guardan en el almacenamiento local de esta conversación.
  const storageKey = presentationStorageKey(untrack(() => channelId));
  function readLocalDraft(): PresentationDraft {
    try { return restorePresentationDraft(globalThis.localStorage?.getItem(storageKey) ?? null); }
    catch { return createPresentationDraft(); }
  }
  let draft: PresentationDraft = $state(readLocalDraft());
  $effect(() => {
    try { globalThis.localStorage?.setItem(storageKey, JSON.stringify(draft)); }
    catch { /* Si el perfil no permite almacenamiento, el borrador sigue disponible mientras la vista está abierta. */ }
  });
  let selected = $state('title');
  let note = $state('');
  let status = $state('');
  let sentMessage = $state('');
  let sending = $state(false);
  let payload = $derived(presentationReviewPayload(draft));
  let staleComments = $derived(stalePresentationComments(draft));
  let reanchorTargets = $state<Record<string, string>>({});
  const commentInputs: Record<string, HTMLInputElement | undefined> = {};
  let root: HTMLElement | undefined = $state();
  let sendButton: HTMLButtonElement | undefined = $state();
  let statusMessage: HTMLParagraphElement | undefined = $state();
  async function focusAfterRender(target: () => HTMLElement | undefined) {
    await tick();
    target()?.focus();
  }
  function nextResolutionStep() {
    const stale = root?.querySelector<HTMLElement>('.stale-resolution select');
    // Un botón desactivado no admite el foco: entonces va al mensaje de estado.
    return stale ?? (sendButton?.disabled ? statusMessage : sendButton);
  }
  const sender = createPresentationSender((channel, message, clientId) => api.sendMessage(channel, message, [], 'queue', { clientId }), () => newClientId());
  async function comment(slideId: string) { const next = addSlideComment(draft, slideId, selected, note); if (next !== draft) { draft = next; note = ''; status = 'Comentario guardado en el borrador local.'; await focusAfterRender(() => commentInputs[slideId]); } }
  async function reanchor(commentId: string) {
    const target = reanchorTargets[commentId];
    const separator = target?.indexOf(':') ?? -1;
    if (separator < 1) return;
    const next = reanchorSlideComment(draft, commentId, target.slice(0, separator), target.slice(separator + 1));
    if (next !== draft) { draft = next; reanchorTargets = { ...reanchorTargets, [commentId]: '' }; status = 'Comentario re-anclado al texto vigente.'; await focusAfterRender(nextResolutionStep); }
  }
  async function removeComment(commentId: string, slideId?: string) {
    draft = removeSlideComment(draft, commentId);
    status = 'Comentario eliminado del borrador local.';
    await focusAfterRender(() => (slideId ? commentInputs[slideId] : undefined) ?? nextResolutionStep());
  }
  async function send() {
    if (!canSendPresentationReview(draft)) { status = 'Hay comentarios con referencias obsoletas. Corrige o elimina esos comentarios antes de enviar.'; return; }
    sending = true; const message = payload; const result = await sender.send(channelId, message); sending = false;
    status = result.ok ? 'Revisión enviada al chat elegido.' : `No se pudo enviar; el borrador sigue aquí. ${result.error}`;
    if (result.ok) sentMessage = message;
    await focusAfterRender(() => statusMessage);
  }
  function downloadPptx() {
    const bytes = serializePptx(draft); const buffer = new ArrayBuffer(bytes.byteLength); new Uint8Array(buffer).set(bytes);
    const blob = new Blob([buffer], { type: 'application/vnd.openxmlformats-officedocument.presentationml.presentation' });
    const url = URL.createObjectURL(blob); const link = document.createElement('a');
    link.href = url; link.download = 'resultados-campana-ejemplo.pptx'; link.click(); URL.revokeObjectURL(url);
  }
</script>
<section class="presentation" aria-labelledby="presentation-heading" bind:this={root}>
  <header><h3 id="presentation-heading">Borrador sintético de presentación</h3><button class="btn" onclick={onclose}>Cerrar</button></header>
  <p class="hint">Borrador local con cifras ficticias. Los comentarios y ediciones se guardan en este navegador; editar o comentar no envía nada al chat. Solo «Enviar revisión al chat» envía una vez la revisión con los anclajes. Revisa el borrador en la misma ventana de la conversación.</p>
  <div class="actions"><button class="btn" onclick={() => (draft = reorderSlides(draft))}>Reordenar diapositivas</button><button class="btn primary" onclick={downloadPptx}>Descargar PPTX editable</button></div>
  {#each draft.slides as slide (slide.id)}
    <article><div class="preview" aria-label={`Vista previa 16:9: ${slide.title}`}><h2>{slide.title}</h2>{#each slide.elements as element (element.id)}<p>{element.text}</p>{/each}</div>
      {#if slide.id === 'slide-results'}<figure class="chart-preview"><figcaption><strong>{draft.chart.title}</strong><span>Unidad: {draft.chart.unit}</span></figcaption><ul>{#each draft.chart.points as point (point.label)}<li><span>{point.label}</span><meter min="0" max="12" value={point.value}>{point.value}</meter><strong>{point.value} {draft.chart.unit}</strong></li>{/each}</ul><small>Fuente: {draft.chart.source}. Numeradores y denominadores, clics, impresiones, conversiones, gasto e ingresos quedan en la hoja editable.</small></figure>{/if}
      <label>Título<input value={slide.title} oninput={(event) => (draft = { ...draft, slides: draft.slides.map(item => item.id === slide.id ? { ...item, title: event.currentTarget.value } : item) })} /></label>
      {#each slide.elements as element (element.id)}
        <label>{element.id}<input value={element.text} oninput={(event) => (draft = editSlideText(draft, slide.id, element.id, event.currentTarget.value))} /></label>
      {/each}
      <label>Notas de presentación<textarea rows="3" value={slide.notes} oninput={(event) => (draft = { ...draft, slides: draft.slides.map(item => item.id === slide.id ? { ...item, notes: event.currentTarget.value } : item) })}></textarea></label>
      <label>Elemento para comentar<select bind:value={selected}>{#each slide.elements as element (element.id)}<option value={element.id}>{element.id}</option>{/each}</select></label>
      <label>Comentario<input bind:this={commentInputs[slide.id]} bind:value={note} /></label><button class="btn" aria-describedby={`slide-comment-help-${slide.id}`} onclick={() => comment(slide.id)}>Añadir comentario</button><span class="sr-only" id={`slide-comment-help-${slide.id}`}>Añade un comentario a la diapositiva {slide.title}</span>
      {#each draft.comments.filter(item => item.slideId === slide.id) as item (item.id)}<p class:stale={isCommentStale(draft, item)}><strong>{isCommentStale(draft, item) ? 'Referencia obsoleta' : 'Comentario'}:</strong> “{item.quote}” — {item.note} ({item.elementId}) <button class="btn" type="button" aria-describedby={`remove-comment-help-${item.id}`} onclick={() => removeComment(item.id, slide.id)}>Eliminar comentario</button><span class="sr-only" id={`remove-comment-help-${item.id}`}>Elimina el comentario de la diapositiva {slide.title}: {item.quote}</span></p>{/each}
    </article>
  {/each}
  {#if staleComments.length}
    <section aria-labelledby="stale-comments-heading">
      <h4 id="stale-comments-heading">Resolver comentarios obsoletos</h4>
      <p>Elige explícitamente un elemento vigente para re-anclar cada comentario o elimínalo. El envío seguirá bloqueado hasta resolverlos todos.</p>
      {#each staleComments as item (item.id)}
        <div class="stale-resolution">
          <p><strong>“{item.quote}”</strong> — {item.note}</p>
          <label>Nuevo anclaje
            <select value={reanchorTargets[item.id] ?? ''} onchange={(event) => (reanchorTargets[item.id] = event.currentTarget.value)}>
              <option value="">Elige diapositiva y elemento</option>
              {#each draft.slides as targetSlide (targetSlide.id)}
                {#each targetSlide.elements as targetElement (targetElement.id)}
                  <option value={`${targetSlide.id}:${targetElement.id}`}>{targetSlide.title} · {targetElement.id}: {targetElement.text}</option>
                {/each}
              {/each}
            </select>
          </label>
          <button class="btn" type="button" aria-describedby={`reanchor-help-${item.id}`} onclick={() => reanchor(item.id)} disabled={!reanchorTargets[item.id]}>Re-anclar comentario</button><span class="sr-only" id={`reanchor-help-${item.id}`}>Re-ancla el comentario: {item.quote}</span>
          <button class="btn" type="button" aria-describedby={`stale-remove-help-${item.id}`} onclick={() => removeComment(item.id)}>Eliminar comentario</button><span class="sr-only" id={`stale-remove-help-${item.id}`}>Elimina el comentario obsoleto: {item.quote}</span>
        </div>
      {/each}
    </section>
  {/if}
  <button bind:this={sendButton} class="btn primary" onclick={send} disabled={sending || sentMessage === payload || !canSendPresentationReview(draft)}>{sending ? 'Enviando…' : 'Enviar revisión al chat'}</button>
  {#if staleComments.length}<p role="alert">No se puede enviar: {staleComments.length} comentario(s) tienen una referencia obsoleta. El anclaje conserva su diapositiva y elemento originales.</p>{/if}
  {#if status}<p bind:this={statusMessage} role="status" tabindex="-1">{status}</p>{/if}
</section>
<style>.presentation{display:grid;gap:.8rem;min-width:0;max-width:100%;overflow-wrap:anywhere}.presentation header,.actions{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:.5rem}.presentation article,.stale-resolution{min-width:0;max-width:100%;box-sizing:border-box;border:1px solid var(--line);border-radius:.5rem;padding:1rem}.presentation label{display:grid;gap:.3rem;margin:.5rem 0;min-width:0}.presentation input,.presentation select,.presentation textarea{box-sizing:border-box;width:100%;max-width:40rem;min-width:0}.hint{color:var(--muted)}.stale{color:var(--warning,#a65b00)}.preview{aspect-ratio:16/9;max-width:48rem;margin:auto;padding:5%;display:flex;flex-direction:column;justify-content:center;overflow:hidden;border:1px solid var(--line);border-radius:.4rem;background:var(--surface,#fff);color:var(--text,#222);overflow-wrap:anywhere}.preview h2{font-size:clamp(1rem,3vw,2rem);margin:0 0 1rem}.preview p{font-size:clamp(.75rem,1.7vw,1.2rem);margin:.35rem 0}.chart-preview{box-sizing:border-box;width:100%;max-width:48rem;margin:1rem auto;padding:1rem;border:1px solid var(--line);border-radius:.4rem}.chart-preview figcaption,.chart-preview li{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:1rem}.chart-preview ul{list-style:none;padding:0}.chart-preview li{margin:.5rem 0}.chart-preview meter{flex:1;max-width:18rem}.sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}</style>
