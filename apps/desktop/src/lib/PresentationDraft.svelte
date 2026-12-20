<script lang="ts">
  import { api } from './api';
  import { newClientId } from './chat';
  import { addSlideComment, createPresentationDraft, createPresentationSender, editSlideText, isCommentStale, presentationReviewPayload, reorderSlides, type PresentationDraft } from './presentation-draft';
  import { serializePptx } from './presentation-pptx';
  let { channelId, onclose }: { channelId: string; onclose: () => void } = $props();
  let draft: PresentationDraft = $state(createPresentationDraft());
  let selected = $state('title');
  let note = $state('');
  let status = $state('');
  let sentMessage = $state('');
  let sending = $state(false);
  let payload = $derived(presentationReviewPayload(draft));
  const sender = createPresentationSender((channel, message, clientId) => api.sendMessage(channel, message, [], 'queue', { clientId }), () => newClientId());
  function comment(slideId: string) { const next = addSlideComment(draft, slideId, selected, note); if (next !== draft) { draft = next; note = ''; status = 'Comentario guardado en el borrador local.'; } }
  async function send() { sending = true; const result = await sender.send(channelId, payload); sending = false; status = result.ok ? 'Revisión enviada al chat elegido.' : `No se pudo enviar; el borrador sigue aquí. ${result.error}`; if (result.ok) sentMessage = payload; }
  function downloadPptx() {
    const bytes = serializePptx(draft); const buffer = new ArrayBuffer(bytes.byteLength); new Uint8Array(buffer).set(bytes);
    const blob = new Blob([buffer], { type: 'application/vnd.openxmlformats-officedocument.presentationml.presentation' });
    const url = URL.createObjectURL(blob); const link = document.createElement('a');
    link.href = url; link.download = 'resultados-campana-ejemplo.pptx'; link.click(); URL.revokeObjectURL(url);
  }
</script>
<section class="presentation" aria-labelledby="presentation-heading">
  <header><h3 id="presentation-heading">Borrador sintético de presentación</h3><button class="btn" onclick={onclose}>Cerrar</button></header>
  <p class="hint">Borrador local con cifras ficticias. Edita el guion y expórtalo como PPTX con un gráfico editable; editar no envía cambios al chat.</p>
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
      <label>Comentario<input bind:value={note} /></label><button class="btn" onclick={() => comment(slide.id)}>Añadir comentario</button>
      {#each draft.comments.filter(item => item.slideId === slide.id) as item (item.id)}<p class:stale={isCommentStale(draft, item)}><strong>{isCommentStale(draft, item) ? 'Referencia obsoleta' : 'Comentario'}:</strong> “{item.quote}” — {item.note} ({item.elementId})</p>{/each}
    </article>
  {/each}
  <button class="btn primary" onclick={send} disabled={sending || sentMessage === payload}>{sending ? 'Enviando…' : 'Enviar revisión al chat'}</button>
  {#if status}<p role="status">{status}</p>{/if}
</section>
<style>.presentation{display:grid;gap:.8rem}.presentation header,.actions{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:.5rem}.presentation article{border:1px solid var(--line);border-radius:.5rem;padding:1rem}.presentation label{display:grid;gap:.3rem;margin:.5rem 0}.presentation input,.presentation select,.presentation textarea{max-width:40rem}.hint{color:var(--muted)}.stale{color:var(--warning,#a65b00)}.preview{aspect-ratio:16/9;max-width:48rem;margin:auto;padding:5%;display:flex;flex-direction:column;justify-content:center;overflow:hidden;border:1px solid var(--line);border-radius:.4rem;background:var(--surface,#fff);color:var(--text,#222);overflow-wrap:anywhere}.preview h2{font-size:clamp(1rem,3vw,2rem);margin:0 0 1rem}.preview p{font-size:clamp(.75rem,1.7vw,1.2rem);margin:.35rem 0}.chart-preview{max-width:48rem;margin:1rem auto;padding:1rem;border:1px solid var(--line);border-radius:.4rem}.chart-preview figcaption,.chart-preview li{display:flex;align-items:center;justify-content:space-between;gap:1rem}.chart-preview ul{list-style:none;padding:0}.chart-preview li{margin:.5rem 0}.chart-preview meter{flex:1;max-width:18rem}</style>
