<script lang="ts">
  import { untrack } from 'svelte';
  import { BrandCampaignError, citedSources, sampleBrandProfiles } from './brand-campaign';
  import { assetRequirements, campaignAssets, exportCampaignPiece, selectCampaignAsset } from './campaign-assets';
  import {
    CHANNEL_LABELS, OFFER_FIELD_LABELS, acceptProposal, campaignReviewStorageKey, createCampaignReview, defaultCampaignBrief, describeFlag,
    describeOfferChange, dismissProposal, editCampaignPiece, campaignDiscardWarning, emptyCampaignOffer, findProfile, pieceClipboardText,
    pieceCopyNotice, proposeCampaignOfferChanges, rebriefCampaignReview, restoreCampaignReview,
    type CampaignReview, type EditableField, type OfferPieceResult, type OfferPieceStatus,
  } from './campaign-review';
  import './work-views.css';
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
  let assets = $derived(campaignAssets(review.profileId));
  let nextProfileId = $state(untrack(() => review.profileId));
  let nextLaunch = $state(untrack(() => review.brief.launch));
  let nextStartDate = $state(untrack(() => review.brief.startDate));
  let status = $state('');
  let error = $state('');
  const offerFields: OfferField[] = ['offer', 'price', 'date'];
  let offerBefore: CampaignOffer = $state(emptyCampaignOffer());
  let offerAfter: CampaignOffer = $state(emptyCampaignOffer());
  // Cada edición sustituye review. Los campos del formulario se editan por separado.
  let warning = $derived(campaignDiscardWarning(review, profile, nextProfileId, offerBefore, offerAfter, nextLaunch));
  let changingBrand = $derived(nextProfileId !== review.profileId);
  let draft = $derived({ warning, nextLaunch, nextStartDate });
  let confirmation = $state.raw<typeof draft | null>(null);
  const labels = (channels: CampaignChannel[]) => channels.map(channel => CHANNEL_LABELS[channel].toLowerCase()).join(', ');

  function regenerate(discardConfirmed = false) {
    const chosen = findProfile(nextProfileId, profiles);
    if (!chosen) return;
    const discarding = warning !== null;
    const discardBrand = discarding && changingBrand;
    if (discarding && (!discardConfirmed || confirmation !== draft)) {
      confirmation = draft;
      return;
    }
    confirmation = null;
    try {
      const result = rebriefCampaignReview(review, chosen, { launch: nextLaunch, startDate: nextStartDate });
      if (chosen.id !== review.profileId) {
        offerBefore = emptyCampaignOffer();
        offerAfter = emptyCampaignOffer();
      }
      review = result.review;
      offerResult = null;
      error = '';
      status = discardBrand ? 'Borradores preparados con la otra ficha. Se han descartado los cambios anteriores.'
        : result.affected.length ? `Borradores preparados de nuevo. Se conservan tus ediciones; revisa la propuesta nueva en: ${labels(result.affected)}.`
        : result.kept.length ? `Borradores preparados de nuevo. Se conservan tus ediciones en: ${labels(result.kept)}.`
        : 'Borradores preparados de nuevo desde la ficha.';
    } catch (e) {
      error = e instanceof BrandCampaignError ? e.message : 'No se pudieron preparar los borradores.';
    }
  }
  // Cambio de oferta, precio o fecha: solo propone texto en las piezas que mencionan el valor anterior.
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
<section class="campaign wv" aria-labelledby="campaign-heading">
  <header><h3 id="campaign-heading" tabindex="-1">Revisar campaña multicanal (sintética)</h3><button class="btn quiet" type="button" onclick={onclose}>Cerrar</button></header>
  <p class="hint">Tres borradores locales a partir de una ficha de marca ficticia. Editar y copiar no envían, programan ni publican nada: copiar solo deja el texto en tu portapapeles. Las ediciones se guardan en este navegador.</p>
  <form class="brief" onsubmit={(event) => { event.preventDefault(); regenerate(); }}>
    <label>Ficha de marca<select bind:value={nextProfileId}>{#each profiles as item (item.id)}<option value={item.id}>{item.name} · v{item.version}</option>{/each}</select></label>
    <label>Lanzamiento<input bind:value={nextLaunch} /></label>
    <label>Fecha de inicio<input type="date" bind:value={nextStartDate} /></label>
    <button class="btn" type="submit">Preparar borradores</button>
  </form>
  {#if warning && confirmation === draft}
    <div class="confirm" role="alert">
      <p>{changingBrand ? 'Cambiar de ficha descarta los cambios de esta marca.' : 'Cambiar el lanzamiento descarta las propuestas de oferta pendientes.'}</p>
      {#if warning.edited.length}<p>Ediciones y recursos en {labels(warning.edited)}.</p>{/if}
      {#if warning.pending.length}<p>Propuestas pendientes en {labels(warning.pending)}.</p>{/if}
      {#if warning.hasOffer}<p>Se borrarán los valores del formulario de oferta.</p>{/if}
      <p>La exportación solo incluye la pieza actual, sin propuestas ni valores del formulario.</p>
      <button class="btn" type="button" onclick={() => regenerate(true)}>{changingBrand ? 'Descartar ediciones y cambiar de ficha' : 'Descartar propuestas y preparar borradores'}</button>
      <button class="btn" type="button" onclick={() => (confirmation = null)}>Cancelar</button>
    </div>
  {/if}
  {#if error}<p class="notice bad" role="alert">{error}</p>{/if}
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
    {@const asset = assets.find(item => item.id === review.assets[piece.channel])}
    {@const requirements = assetRequirements(piece.channel, asset)}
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
            <dt>Oferta</dt><dd>{#if review.offerNeedsReview[piece.channel]}Revisa la oferta tras sustituir el texto.{:else}Versión {review.offerVersions[piece.channel] ?? 1} de esta pieza{/if}</dd>
            <dt>Procedencia</dt>
            <dd>Ficha {review.campaign.brand.name} · versión {review.campaign.brand.version} · fuentes citadas: {cited.map(source => source.label).join(', ') || 'ninguna'}</dd>
          </dl>
          <label>Recurso para {CHANNEL_LABELS[piece.channel].toLowerCase()}
            <select value={asset?.id ?? ''} onchange={(event) => (review = selectCampaignAsset(review, piece.channel, event.currentTarget.value))}>
              <option value="">Solo texto</option>
              {#each assets as item (item.id)}<option value={item.id}>{item.label}</option>{/each}
            </select>
          </label>
          <label>Título<input value={piece.title} oninput={(event) => edit(piece.id, 'title', event.currentTarget.value)} /></label>
          <label>Texto<textarea rows="6" value={piece.body} oninput={(event) => edit(piece.id, 'body', event.currentTarget.value)}></textarea></label>
          <button class="btn" type="button" onclick={() => copy(piece.id)}>Copiar {CHANNEL_LABELS[piece.channel].toLowerCase()}</button>
          <a class="btn" download={`campaña-${piece.channel}.json`}
            href={`data:application/json;charset=utf-8,${encodeURIComponent(exportCampaignPiece(review, piece.channel))}`}>
            Exportar {CHANNEL_LABELS[piece.channel].toLowerCase()} (JSON)
          </a>
          <small class="hint">Incluye la versión de oferta, los avisos y la referencia al recurso, sin adjuntar archivos.</small>
        </div>
        <div class="flags" aria-label={`Avisos de revisión: ${CHANNEL_LABELS[piece.channel]}`}>
          <strong>Avisos de revisión</strong>
          {#if piece.review.length || requirements.length}
            <ul>
              {#each requirements as requirement (requirement)}<li>{CHANNEL_LABELS[piece.channel]} · {requirement}</li>{/each}
              {#each piece.review as flag, index (index)}<li class={flag.kind}>{describeFlag(flag)}</li>{/each}
            </ul>
          {:else}
            <p>Sin avisos.</p>
          {/if}
          {#if offerNote(piece.channel)}
            {@const note = offerNote(piece.channel)!}
            <p class="offer-note">{OFFER_STATUS[note.status]} ({note.changes.map(describeOfferChange).join('; ')})</p>
          {/if}
          {#if review.proposals[piece.channel]}
            {@const proposal = review.proposals[piece.channel]!}
            <div class="proposal appear">
              {#if proposal.offerChanges?.length}
                <p>Cambio de oferta: {proposal.offerChanges.map(describeOfferChange).join('; ')}. Tu texto actual se conserva hasta que aceptes. Texto propuesto:</p>
              {:else}
                <p>Los datos del encargo han cambiado y esta pieza tiene ediciones tuyas, que se conservan. Texto nuevo que propone la ficha:</p>
              {/if}
              <pre>{proposal.title}{'\n\n'}{proposal.body}</pre>
              <button class="btn primary" type="button" onclick={() => (review = acceptProposal(review, profile, piece.channel))}>Usar propuesta</button>
              <button class="btn" type="button" onclick={() => (review = dismissProposal(review, piece.channel))}>Mantener mi texto</button>
            </div>
          {/if}
        </div>
      </div>
    </article>
  {/each}
  {#if status}<p class="notice" role="status">{status}</p>{/if}
</section>
<style>
  .campaign { container-type: inline-size; display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; min-width: 0; font-weight: 500; }
  .campaign header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 8px; }
  h3 { margin: 0; font-size: 20px; font-weight: 700; color: var(--text-strong); }
  h4 { margin: 0 0 12px; font-size: 16px; font-weight: 700; color: var(--text-strong); }
  p { margin: 0; }
  .hint, .meta { color: var(--muted); font-size: 13px; font-weight: 500; line-height: 1.5; }
  .hint { max-width: 74ch; }
  .campaign label { display: grid; gap: 5px; min-width: 0; font-size: 13px; color: var(--soft); }
  .notice, .confirm { padding: 10px 14px; border-radius: var(--r-2); background: var(--neutral-wash); color: var(--text-strong); font-size: 14px; }
  .notice.bad { background: var(--error-wash); }
  .confirm { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; background: var(--warning-wash); }
  .confirm p { flex-basis: 100%; }
  .brief { display: flex; align-items: end; flex-wrap: wrap; gap: 10px; padding: 14px 16px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .brief label { flex: 1 1 150px; }
  dl { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: 5px 16px; margin: 0; font-size: 13.5px; }
  dt { color: var(--muted); }
  dd { margin: 0; color: var(--text); overflow-wrap: anywhere; }
  .profile { padding: 4px 2px; }
  .examples ul { margin: 0; padding-left: 1.1rem; }
  .examples small { color: var(--muted); }
  .offer { display: grid; gap: 10px; justify-items: start; padding: 16px 18px; border-radius: var(--r-3); background: var(--neutral-wash); }
  .offer h4 { margin: 0; }
  .offer-grid { display: grid; grid-template-columns: max-content minmax(0, 1fr) minmax(0, 1fr); gap: 6px 10px; align-items: center; width: 100%; max-width: 620px; font-size: 13.5px; }
  .offer-grid strong { font-size: 12.5px; font-weight: 600; color: var(--muted); }
  .offer-summary { font-size: 14px; }
  .offer-summary ul { margin: 0; padding-left: 1.1rem; }
  .offer-summary p, .offer-note { margin: .4rem 0 0; }
  article { min-width: 0; padding: 20px 22px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-2); }
  .piece { display: grid; grid-template-columns: minmax(0, 1fr); gap: 20px; }
  .fields { display: grid; justify-items: start; gap: 12px; min-width: 0; }
  .fields > :is(label, dl) { width: 100%; }
  .fields h4 { margin: 0; }
  .fields .meta { font-size: 13px; }
  .fields :is(input, textarea, select) { width: 100%; min-width: 0; }
  .fields textarea { font-size: 15px; line-height: 1.6; }
  .flags { min-width: 0; font-size: 13.5px; line-height: 1.5; }
  .flags > strong { color: var(--text-strong); }
  .flags > ul { list-style: none; display: grid; gap: 6px; margin: 8px 0 0; padding: 0; }
  .flags li { padding: 7px 11px; border-radius: 10px; background: var(--warning-wash); overflow-wrap: anywhere; }
  .flags li::before { content: '!'; margin-inline-end: 8px; color: var(--yellow); font-weight: 800; }
  .flags > p { color: var(--muted); }
  .proposal { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; padding: 14px; border-radius: 12px; background: color-mix(in srgb, var(--purple) 12%, transparent); }
  .proposal p, .proposal pre { flex-basis: 100%; }
  .proposal pre { white-space: pre-wrap; overflow-wrap: anywhere; margin: 0; font: inherit; color: var(--text-strong); padding: 10px 12px; border-radius: 8px; background: var(--bg-dark); }
  @container (min-width: 720px) { .piece { grid-template-columns: minmax(0, 1.7fr) minmax(13rem, 1fr); gap: 32px; } }
</style>
