<script lang="ts">
  import { untrack } from 'svelte';
  import { BrandCampaignError, citedSources, sampleBrandProfiles } from './brand-campaign';
  import {
    CHANNEL_LABELS, OFFER_FIELD_LABELS, acceptProposal, campaignReviewStorageKey, createCampaignReview, defaultCampaignBrief, describeFlag,
    describeOfferChange, dismissProposal, editCampaignPiece, editedChannels, emptyCampaignOffer, findProfile, pieceClipboardText,
    pieceCopyNotice, proposeCampaignOfferChanges, rebriefCampaignReview, restoreCampaignReview,
    type CampaignReview, type EditableField, type OfferPieceResult, type OfferPieceStatus,
  } from './campaign-review';
  import type { CampaignChannel } from './brand-campaign';
  import type { CampaignOffer, OfferChange, OfferField } from './campaign-offer-change';
  let { channelId, onclose, copyText = (text: string) => navigator.clipboard.writeText(text) }: {
    channelId: string; onclose: () => void; copyText?: (text: string) => Promise<void>;
  } = $props();
  const profiles = sampleBrandProfiles();
  // El borrador y sus ediciones se guardan en el almacenamiento local de esta conversación.
  const storageKey = campaignReviewStorageKey(untrack(() => channelId));
  function readLocalReview(): CampaignReview {
    try {
      const restored = restoreCampaignReview(globalThis.localStorage?.getItem(storageKey) ?? null, profiles);
      if (restored) return restored;
    } catch { /* Sin almacenamiento, se parte de la primera ficha. */ }
    return createCampaignReview(profiles[0], defaultCampaignBrief());
  }
  let review: CampaignReview = $state(readLocalReview());
  $effect(() => {
    try { globalThis.localStorage?.setItem(storageKey, JSON.stringify(review)); }
    catch { /* Si el perfil no permite almacenamiento, el borrador sigue disponible mientras la vista está abierta. */ }
  });
  let profile = $derived(findProfile(review.profileId, profiles) ?? profiles[0]);
  let nextProfileId = $state(untrack(() => review.profileId));
  let nextLaunch = $state(untrack(() => review.brief.launch));
  let nextStartDate = $state(untrack(() => review.brief.startDate));
  let status = $state('');
  let error = $state('');
  // Cambiar de ficha descarta las ediciones: se pide una confirmación explícita en la propia vista.
  let confirmDiscard: CampaignChannel[] = $state([]);
  const labels = (channels: CampaignChannel[]) => channels.map(channel => CHANNEL_LABELS[channel].toLowerCase()).join(', ');

  function regenerate(discardConfirmed = false) {
    const chosen = findProfile(nextProfileId, profiles);
    if (!chosen) return;
    const edited = chosen.id === review.profileId ? [] : editedChannels(review, profile);
    if (edited.length && !discardConfirmed) {
      confirmDiscard = edited;
      return;
    }
    confirmDiscard = [];
    try {
      const result = rebriefCampaignReview(review, chosen, { launch: nextLaunch, startDate: nextStartDate });
      review = result.review;
      offerResult = null;
      error = '';
      status = edited.length ? 'Borradores preparados con la otra ficha; las ediciones anteriores se han descartado.'
        : result.affected.length ? `Borradores preparados de nuevo. Se conservan tus ediciones; revisa la propuesta nueva en: ${labels(result.affected)}.`
        : result.kept.length ? `Borradores preparados de nuevo. Se conservan tus ediciones en: ${labels(result.kept)}.`
        : 'Borradores preparados de nuevo desde la ficha.';
    } catch (e) {
      error = e instanceof BrandCampaignError ? e.message : 'No se pudieron preparar los borradores.';
    }
  }
  // Cambio de oferta, precio o fecha: solo propone texto en las piezas que mencionan el valor anterior.
  const offerFields: OfferField[] = ['offer', 'price', 'date'];
  let offerBefore: CampaignOffer = $state(emptyCampaignOffer());
  let offerAfter: CampaignOffer = $state(emptyCampaignOffer());
  let offerResult: { pieces: OfferPieceResult[]; unplaced: OfferChange[]; total: number } | null = $state(null);
  const OFFER_STATUS: Record<OfferPieceStatus, string> = {
    unaffected: 'No cambia: no menciona ningún valor anterior.',
    proposed: 'Cambia: tiene una propuesta pendiente de revisar.',
    review_edit: 'Revísala a mano: el original mencionaba el valor anterior, pero tu edición ya no.',
    review_conflict: 'Revísala a mano: varios datos tenían el mismo valor anterior con valores nuevos distintos.',
    outdated: 'Propuesta retirada: has cambiado el texto después de pedirla. Vuelve a pulsar «Proponer cambios de oferta».',
    pending_proposal: 'No se ha tocado: resuelve antes la propuesta que ya tiene pendiente.',
  };
  function proposeOffer() {
    const result = proposeCampaignOfferChanges(review, profile, offerBefore, offerAfter);
    review = result.review;
    offerResult = { pieces: result.pieces, unplaced: result.report.unplaced, total: result.report.changes.length };
    const changed = result.pieces.filter(piece => piece.status === 'proposed').map(piece => piece.channel);
    status = !result.report.changes.length ? 'Los valores nuevos coinciden con los actuales: no hay nada que proponer.'
      : changed.length ? `Propuestas de oferta listas para revisar en: ${labels(changed)}. No se ha cambiado ningún texto todavía.`
      : 'Ninguna pieza recibe propuesta automática; mira el resumen del cambio de oferta.';
  }
  function offerNote(channel: CampaignChannel): OfferPieceResult | undefined {
    const result = offerResult?.pieces.find(piece => piece.channel === channel);
    return result && result.status !== 'unaffected' && result.status !== 'proposed' ? result : undefined;
  }
  function edit(pieceId: string, field: EditableField, value: string) {
    const channel = review.campaign.pieces.find(piece => piece.id === pieceId)?.channel;
    const hadProposal = !!channel && !!review.proposals[channel];
    review = editCampaignPiece(review, profile, pieceId, field, value);
    if (!channel || !hadProposal || review.proposals[channel]) return;
    status = `Propuesta de oferta retirada en: ${labels([channel])}, porque has cambiado el texto. Vuelve a pulsar «Proponer cambios de oferta».`;
    if (offerResult) offerResult = { ...offerResult, pieces: offerResult.pieces.map(piece => piece.channel === channel ? { ...piece, status: 'outdated' } : piece) };
  }
  async function copy(pieceId: string) {
    const piece = review.campaign.pieces.find(item => item.id === pieceId);
    if (!piece) return;
    try {
      await copyText(pieceClipboardText(piece));
      status = pieceCopyNotice(piece);
    } catch {
      status = 'No se pudo copiar al portapapeles; selecciona el texto y cópialo a mano.';
    }
  }
</script>
<section class="campaign" aria-labelledby="campaign-heading">
  <header><h3 id="campaign-heading">Revisar campaña multicanal (sintética)</h3><button class="btn" type="button" onclick={onclose}>Cerrar</button></header>
  <p class="hint">Tres borradores locales a partir de una ficha de marca ficticia. Editar y copiar no envían, programan ni publican nada: copiar solo deja el texto en tu portapapeles. Las ediciones se guardan en este navegador.</p>
  <form class="brief" onsubmit={(event) => { event.preventDefault(); regenerate(); }}>
    <label>Ficha de marca<select bind:value={nextProfileId}>{#each profiles as item (item.id)}<option value={item.id}>{item.name} · v{item.version}</option>{/each}</select></label>
    <label>Lanzamiento<input bind:value={nextLaunch} /></label>
    <label>Fecha de inicio<input type="date" bind:value={nextStartDate} /></label>
    <button class="btn" type="submit">Preparar borradores</button>
  </form>
  {#if confirmDiscard.length}
    <div class="confirm" role="alert">
      <p>Cambiar de ficha descarta tus ediciones en: {labels(confirmDiscard)}. Cópialas antes si las quieres conservar.</p>
      <button class="btn" type="button" onclick={() => regenerate(true)}>Descartar ediciones y cambiar de ficha</button>
      <button class="btn" type="button" onclick={() => (confirmDiscard = [])}>Cancelar</button>
    </div>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <aside class="profile" aria-labelledby="campaign-profile-heading">
    <h4 id="campaign-profile-heading">Ficha usada: {review.campaign.brand.name} · versión {review.campaign.brand.version}</h4>
    <dl>
      <dt>Identificador</dt><dd>{review.campaign.brand.id}</dd>
      <dt>Campaña</dt><dd><code>{review.campaign.campaignId}</code></dd>
      <dt>Audiencia</dt><dd>{profile.audience}</dd>
      <dt>Tono</dt><dd>{profile.tone}</dd>
      <dt>Términos prohibidos</dt><dd>{profile.bannedTerms.join(', ') || 'Ninguno'}</dd>
      <dt>Fuentes</dt><dd>{profile.sources.map(source => source.label).join(', ') || 'Ninguna'}</dd>
      <dt>Ejemplos aprobados</dt>
      <dd class="examples">
        {#if profile.approvedExamples.length}
          <ul>{#each profile.approvedExamples as example, index (index)}<li>«{example}»</li>{/each}</ul>
        {:else}Ninguno{/if}
        <small>Referencia de voz para contrastar a mano: en este corte los borradores no se generan a partir de ellos.</small>
      </dd>
    </dl>
  </aside>
  <form class="offer" aria-labelledby="campaign-offer-heading" onsubmit={(event) => { event.preventDefault(); proposeOffer(); }}>
    <h4 id="campaign-offer-heading">Cambio de oferta, precio o fecha</h4>
    <p class="hint">Escribe los valores tal como aparecen ahora en los textos y los nuevos. Solo se propone texto para las piezas que los mencionan; tus ediciones y el original se conservan hasta que aceptes cada propuesta.</p>
    <div class="offer-grid">
      <span></span><strong>Ahora</strong><strong>Nuevo</strong>
      {#each offerFields as field (field)}
        <span>{OFFER_FIELD_LABELS[field]}</span>
        <input aria-label={`${OFFER_FIELD_LABELS[field]} actual`} name={`offer-before-${field}`} bind:value={offerBefore[field]} />
        <input aria-label={`${OFFER_FIELD_LABELS[field]} nuevo`} name={`offer-after-${field}`} bind:value={offerAfter[field]} />
      {/each}
    </div>
    <button class="btn" type="submit">Proponer cambios de oferta</button>
    {#if offerResult && offerResult.total}
      <div class="offer-summary" aria-label="Piezas afectadas por el cambio de oferta">
        <ul>
          {#each offerResult.pieces as item (item.channel)}
            <li class={item.status}><strong>{CHANNEL_LABELS[item.channel]}</strong>: {OFFER_STATUS[item.status]}{#if item.changes.length} ({item.changes.map(describeOfferChange).join('; ')}){/if}</li>
          {/each}
        </ul>
        {#if offerResult.unplaced.length}
          <p>Sin rastro en ninguna pieza: {offerResult.unplaced.map(describeOfferChange).join('; ')}. Añádelo a mano si hace falta.</p>
        {/if}
      </div>
    {/if}
  </form>
  {#each review.campaign.pieces as piece (piece.id)}
    {@const cited = citedSources(piece, profile)}
    <article aria-labelledby={`${piece.id}-heading`}>
      <div class="piece">
        <div class="fields">
          <h4 id={`${piece.id}-heading`}>{CHANNEL_LABELS[piece.channel]} · {piece.proposedDate}</h4>
          <dl class="meta" aria-label={`Datos de la pieza: ${CHANNEL_LABELS[piece.channel]}`}>
            <dt>Canal</dt><dd>{CHANNEL_LABELS[piece.channel]}</dd>
            <dt>Fecha propuesta</dt><dd>{piece.proposedDate}</dd>
            <dt>Audiencia</dt><dd>{piece.audience.trim() || 'Falta'}</dd>
            <dt>Llamada a la acción</dt><dd>{piece.cta.trim() || 'Falta'}</dd>
            <dt>Destino</dt><dd>{piece.destinationUrl.trim() || 'Falta'}</dd>
            <dt>Procedencia</dt>
            <dd>Ficha {review.campaign.brand.name} · versión {review.campaign.brand.version} · fuentes citadas: {cited.map(source => source.label).join(', ') || 'ninguna'}</dd>
          </dl>
          <label>Título<input value={piece.title} oninput={(event) => edit(piece.id, 'title', event.currentTarget.value)} /></label>
          <label>Texto<textarea rows="6" value={piece.body} oninput={(event) => edit(piece.id, 'body', event.currentTarget.value)}></textarea></label>
          <button class="btn" type="button" onclick={() => copy(piece.id)}>Copiar {CHANNEL_LABELS[piece.channel].toLowerCase()}</button>
        </div>
        <div class="flags" aria-label={`Avisos de revisión: ${CHANNEL_LABELS[piece.channel]}`}>
          <strong>Avisos de revisión</strong>
          {#if piece.review.length}
            <ul>{#each piece.review as flag, index (index)}<li class={flag.kind}>{describeFlag(flag)}</li>{/each}</ul>
          {:else}
            <p>Sin avisos.</p>
          {/if}
          {#if offerNote(piece.channel)}
            {@const note = offerNote(piece.channel)!}
            <p class="offer-note">{OFFER_STATUS[note.status]} ({note.changes.map(describeOfferChange).join('; ')})</p>
          {/if}
          {#if review.proposals[piece.channel]}
            {@const proposal = review.proposals[piece.channel]!}
            <div class="proposal">
              {#if proposal.offerChanges?.length}
                <p>Cambio de oferta: {proposal.offerChanges.map(describeOfferChange).join('; ')}. Tu texto actual se conserva hasta que aceptes. Texto propuesto:</p>
              {:else}
                <p>Los datos del encargo han cambiado y esta pieza tiene ediciones tuyas, que se conservan. Texto nuevo que propone la ficha:</p>
              {/if}
              <pre>{proposal.title}{'\n\n'}{proposal.body}</pre>
              <button class="btn" type="button" onclick={() => (review = acceptProposal(review, profile, piece.channel))}>Usar propuesta</button>
              <button class="btn" type="button" onclick={() => (review = dismissProposal(review, piece.channel))}>Mantener mi texto</button>
            </div>
          {/if}
        </div>
      </div>
    </article>
  {/each}
  {#if status}<p role="status">{status}</p>{/if}
</section>
<style>.campaign{display:grid;gap:.8rem;min-width:0}.campaign header{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:.5rem}.hint,.meta{color:var(--muted)}.brief{display:flex;align-items:end;flex-wrap:wrap;gap:.6rem}.campaign label{display:grid;gap:.3rem}.offer{display:grid;gap:.5rem;justify-items:start}.offer h4,.offer .hint{margin:0}.offer-grid{display:grid;grid-template-columns:max-content minmax(8rem,1fr) minmax(8rem,1fr);gap:.3rem .6rem;align-items:center}.offer-summary ul{margin:0;padding-left:1.1rem}.offer-summary p,.offer-note{margin:.4rem 0 0}.profile,.offer,.campaign article{border:1px solid var(--line);border-radius:.5rem;padding:1rem}.profile h4,.piece h4{margin:0 0 .5rem}.profile dl{display:grid;grid-template-columns:max-content 1fr;gap:.25rem 1rem;margin:0}.profile dd{margin:0;overflow-wrap:anywhere}.piece{display:grid;grid-template-columns:minmax(0,2fr) minmax(12rem,1fr);gap:1rem}.fields{display:grid;gap:.5rem;min-width:0}.fields .meta{display:grid;grid-template-columns:max-content 1fr;gap:.15rem .8rem;margin:0}.fields .meta dt{font-weight:600}.fields .meta dd{margin:0;overflow-wrap:anywhere}.fields input,.fields textarea{width:100%;box-sizing:border-box}.flags{border-left:3px solid var(--warning,#a65b00);padding-left:.75rem}.flags ul{margin:.4rem 0 0;padding-left:1.1rem}.flags li{margin:.3rem 0}.examples ul{margin:0;padding-left:1.1rem}.examples small{color:var(--muted)}.confirm{display:flex;align-items:center;flex-wrap:wrap;gap:.5rem}.confirm p{margin:0;flex-basis:100%}.proposal{margin-top:.75rem;display:grid;gap:.4rem}.proposal p{margin:0}.proposal pre{white-space:pre-wrap;margin:0;font:inherit;background:var(--surface-2,transparent);border:1px dashed var(--line);padding:.5rem}@media (max-width:40rem){.piece{grid-template-columns:1fr}.flags{border-left:0;border-top:3px solid var(--warning,#a65b00);padding:.5rem 0 0}}</style>
