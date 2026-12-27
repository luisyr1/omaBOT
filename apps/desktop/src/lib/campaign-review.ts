// Revisión local de las tres piezas de buildBrandCampaign (#915). Todo vive en memoria y en el
// almacenamiento local de la conversación: nada se envía, se programa ni se publica.

import { campaignAssets } from './campaign-assets.ts';
import {
  buildBrandCampaign, pieceContentFlags, sampleBrandProfiles,
  type BrandCampaign, type BrandProfile, type CampaignBrief, type CampaignChannel, type CampaignPiece, type PieceMetadataField, type ReviewFlag,
} from './brand-campaign.ts';
import {
  mentions, proposeOfferChanges, type CampaignOffer, type OfferChange, type OfferChangeReport, type OfferField, type PieceOfferStatus, type PieceText,
} from './campaign-offer-change.ts';

export type EditableField = 'title' | 'body';

/**
 * Texto propuesto para una pieza: por un cambio del encargo (la ficha) o, si lleva
 * `offerChanges`, por un cambio de oferta, precio o fecha.
 */
export interface PieceProposal { title: string; body: string; offerChanges?: OfferChange[] }

export interface CampaignReview {
  profileId: string;
  brief: CampaignBrief;
  campaign: BrandCampaign;
  assets: Partial<Record<CampaignChannel, string>>;
  /** Versión local de la oferta de cada pieza, desde 1. Solo avanza al aceptar un cambio. */
  offerVersions: Partial<Record<CampaignChannel, number>>;
  acceptedPrices: Partial<Record<CampaignChannel, string>>;
  offerNeedsReview: Partial<Record<CampaignChannel, boolean>>;
  /** Propuestas pendientes por canal: no sustituyen el texto de la persona hasta que ella las acepta. */
  proposals: Partial<Record<CampaignChannel, PieceProposal>>;
}

export interface RebriefResult {
  review: CampaignReview;
  /** Canales cuyas ediciones se han conservado. */
  kept: CampaignChannel[];
  /** Canales editados cuyo texto generado ha cambiado y tienen una propuesta pendiente. */
  affected: CampaignChannel[];
}

export const CHANNEL_LABELS: Record<CampaignChannel, string> = { email: 'Correo', post: 'Publicación', landing: 'Página' };

export function campaignReviewStorageKey(channelId: string): string {
  return `omabot.brand-campaign-review.v1:${channelId}`;
}

export function defaultCampaignBrief(): CampaignBrief {
  return { launch: 'Lanzamiento de primavera', startDate: '2027-03-30' };
}

export function findProfile(profileId: string, profiles: BrandProfile[] = sampleBrandProfiles()): BrandProfile | undefined {
  return profiles.find(profile => profile.id === profileId);
}

/** Prepara una revisión nueva; lanza BrandCampaignError si la ficha o el encargo no son válidos. */
export function createCampaignReview(profile: BrandProfile, brief: CampaignBrief): CampaignReview {
  return {
    profileId: profile.id, brief: { ...brief }, campaign: buildBrandCampaign(profile, brief),
    proposals: {}, assets: {}, offerVersions: {}, acceptedPrices: {}, offerNeedsReview: {},
  };
}

function sameText(a: { title: string; body: string }, b: { title: string; body: string }): boolean {
  return a.title === b.title && a.body === b.body;
}

/** Canales que perderían texto editado, recursos u ofertas al cambiar de marca. */
export function editedChannels(review: CampaignReview, profile: BrandProfile): CampaignChannel[] {
  if (profile.id !== review.profileId) return [];
  const generated = buildBrandCampaign(profile, review.brief).pieces;
  return review.campaign.pieces
    .filter(piece => {
      const original = generated.find(item => item.channel === piece.channel);
      return review.assets[piece.channel] || review.offerVersions[piece.channel] || !original || !sameText(piece, original);
    })
    .map(piece => piece.channel);
}

/**
 * Vuelve a preparar las piezas con un encargo nuevo. Con la misma ficha, las piezas sin editar
 * toman el texto nuevo y las editadas conservan el texto de la persona; si su texto generado
 * cambia, la versión nueva queda como propuesta pendiente. Con otra ficha se parte de cero
 * (la vista pide confirmación antes). Lanza BrandCampaignError si el encargo no es válido.
 */
export function rebriefCampaignReview(review: CampaignReview, profile: BrandProfile, brief: CampaignBrief): RebriefResult {
  const next = createCampaignReview(profile, brief);
  if (profile.id !== review.profileId) return { review: next, kept: [], affected: [] };
  const previous = buildBrandCampaign(profile, review.brief).pieces;
  const proposals: CampaignReview['proposals'] = {};
  const kept: CampaignChannel[] = [];
  const affected: CampaignChannel[] = [];
  const offerNeedsReview = { ...review.offerNeedsReview };
  const pieces = next.campaign.pieces.map(fresh => {
    const current = review.campaign.pieces.find(piece => piece.channel === fresh.channel);
    const before = previous.find(piece => piece.channel === fresh.channel);
    const pending = review.proposals[fresh.channel];
    if (pending && before && sameText(fresh, before)) proposals[fresh.channel] = pending;
    if (!current || !before || sameText(current, before) || sameText(current, fresh)) {
      if (review.offerVersions[fresh.channel] && (!current || !sameText(current, fresh))) offerNeedsReview[fresh.channel] = true;
      return fresh;
    }
    kept.push(fresh.channel);
    if (!sameText(fresh, before)) {
      proposals[fresh.channel] = { title: fresh.title, body: fresh.body };
      affected.push(fresh.channel);
    }
    const preserved = { ...fresh, title: current.title, body: current.body };
    return { ...preserved, review: pieceReviewFlags(preserved, profile, brief.launch) };
  });
  return {
    review: { ...review, brief: next.brief, campaign: { ...next.campaign, pieces }, proposals, offerNeedsReview },
    kept, affected,
  };
}

export const OFFER_FIELD_LABELS: Record<OfferField, string> = { offer: 'Oferta', price: 'Precio', date: 'Fecha' };

export function emptyCampaignOffer(): CampaignOffer {
  return { offer: '', price: '', date: '' };
}

/** El aviso corresponde a una revisión concreta, aunque no cambie la lista de canales. */
export function campaignDiscardWarning(review: CampaignReview, profile: BrandProfile, nextProfileId: string,
  before: CampaignOffer, after: CampaignOffer, nextLaunch = review.brief.launch) {
  if (nextProfileId === review.profileId) {
    // La fecha de inicio solo mueve el calendario. El lanzamiento cambia el texto generado.
    if (!nextLaunch.trim() || nextLaunch.trim() === review.brief.launch.trim()) return null;
    const pending = review.campaign.pieces.map(piece => piece.channel)
      .filter(channel => review.proposals[channel]?.offerChanges?.length);
    return pending.length ? { review, nextProfileId, edited: [], pending, hasOffer: false } : null;
  }
  const edited = editedChannels(review, profile);
  const pending = review.campaign.pieces.filter(piece => review.proposals[piece.channel]).map(piece => piece.channel);
  const hasOffer = [...Object.values(before), ...Object.values(after)].some(Boolean);
  return edited.length || pending.length || hasOffer ? { review, nextProfileId, edited, pending, hasOffer } : null;
}

/** Estado de una pieza tras proponer un cambio de oferta, tal como se enseña en la pantalla. */
export type OfferPieceStatus = PieceOfferStatus | 'pending_proposal' | 'outdated';

export interface OfferPieceResult { channel: CampaignChannel; status: OfferPieceStatus; changes: OfferChange[] }

export interface OfferProposalResult {
  review: CampaignReview;
  report: OfferChangeReport;
  pieces: OfferPieceResult[];
}

/**
 * Conecta proposeOfferChanges con la revisión: el original es lo que genera la ficha con el
 * encargo vigente y las ediciones son las piezas cuyo texto difiere. Las piezas afectadas
 * reciben una propuesta pendiente; ningún texto cambia hasta que la persona la acepta.
 * Una pieza que ya tiene una propuesta sin resolver no se toca (`pending_proposal`).
 */
export function proposeCampaignOfferChanges(review: CampaignReview, profile: BrandProfile, before: CampaignOffer, after: CampaignOffer): OfferProposalResult {
  const original = profile.id === review.profileId ? buildBrandCampaign(profile, review.brief).pieces : review.campaign.pieces;
  const edits: Record<string, PieceText> = {};
  for (const piece of review.campaign.pieces) {
    const generated = original.find(item => item.id === piece.id);
    if (!generated || !sameText(piece, generated)) edits[piece.id] = { title: piece.title, body: piece.body };
  }
  const report = proposeOfferChanges(original, edits, before, after);
  const proposals = { ...review.proposals };
  const pieces = report.pieces.flatMap((proposal): OfferPieceResult[] => {
    const piece = review.campaign.pieces.find(item => item.id === proposal.pieceId);
    if (!piece) return [];
    if (proposal.status !== 'unaffected' && review.proposals[piece.channel]) {
      return [{ channel: piece.channel, status: 'pending_proposal', changes: proposal.changes }];
    }
    if (proposal.status === 'proposed' && proposal.proposed) {
      proposals[piece.channel] = { ...proposal.proposed, offerChanges: proposal.changes.map(change => ({ ...change })) };
    }
    return [{ channel: piece.channel, status: proposal.status, changes: proposal.changes }];
  });
  return { review: { ...review, proposals }, report, pieces };
}

export function describeOfferChange(change: OfferChange): string {
  return `${OFFER_FIELD_LABELS[change.field]}: «${change.before}» → «${change.after}»`;
}

/** Sustituye el texto de la pieza por la propuesta pendiente y la retira. */
export function acceptProposal(review: CampaignReview, profile: BrandProfile, channel: CampaignChannel): CampaignReview {
  const proposal = review.proposals[channel];
  if (!proposal || profile.id !== review.profileId) return review;
  const pieces = review.campaign.pieces.map(piece => {
    if (piece.channel !== channel) return piece;
    const updated = { ...piece, title: proposal.title, body: proposal.body };
    return { ...updated, review: pieceReviewFlags(updated, profile, review.brief.launch) };
  });
  const offerVersions = { ...review.offerVersions };
  const acceptedPrices = { ...review.acceptedPrices };
  const offerNeedsReview = { ...review.offerNeedsReview };
  if (proposal.offerChanges?.length) {
    offerVersions[channel] = (offerVersions[channel] ?? 1) + 1;
    const price = proposal.offerChanges.find(change => change.field === 'price');
    if (price?.after) acceptedPrices[channel] = price.after;
    else if (price || offerNeedsReview[channel]) delete acceptedPrices[channel];
    delete offerNeedsReview[channel];
  } else if (offerVersions[channel]) {
    offerNeedsReview[channel] = true;
  }
  return { ...review, campaign: { ...review.campaign, pieces }, offerVersions, acceptedPrices, offerNeedsReview, proposals: withoutProposal(review.proposals, channel) };
}

/** Retira la propuesta pendiente y deja el texto de la persona como está. */
export function dismissProposal(review: CampaignReview, channel: CampaignChannel): CampaignReview {
  if (!review.proposals[channel]) return review;
  return { ...review, proposals: withoutProposal(review.proposals, channel) };
}

function withoutProposal(proposals: CampaignReview['proposals'], channel: CampaignChannel): CampaignReview['proposals'] {
  const rest = { ...proposals };
  delete rest[channel];
  return rest;
}

/**
 * Recalcula los avisos de una pieza editada: las cifras de la ficha sin fuente se mantienen, y los
 * metadatos, las cifras escritas en el texto y los términos prohibidos se revisan sobre el texto vigente.
 */
export function pieceReviewFlags(piece: CampaignPiece, profile: BrandProfile, launch: string): ReviewFlag[] {
  const unsourced = piece.review.filter(flag => flag.kind === 'unsourced_fact');
  return [...unsourced, ...pieceContentFlags(piece, profile, launch)];
}

/**
 * Una propuesta de oferta sale del texto que había al pedirla: si la pieza cambia después, se
 * retira, porque aceptarla borraría lo escrito desde entonces. Las del encargo se conservan.
 */
export function editCampaignPiece(review: CampaignReview, profile: BrandProfile, pieceId: string, field: EditableField, value: string): CampaignReview {
  if (profile.id !== review.profileId || !review.campaign.pieces.some(piece => piece.id === pieceId)) return review;
  const proposals = { ...review.proposals };
  const offerNeedsReview = { ...review.offerNeedsReview };
  const pieces = review.campaign.pieces.map(piece => {
    if (piece.id !== pieceId) return piece;
    if (piece[field] !== value && proposals[piece.channel]?.offerChanges?.length) delete proposals[piece.channel];
    const edited = { ...piece, [field]: value };
    const price = review.acceptedPrices[piece.channel];
    if (price && !mentions(edited, price)) offerNeedsReview[piece.channel] = true;
    return { ...edited, review: pieceReviewFlags(edited, profile, review.brief.launch) };
  });
  return { ...review, campaign: { ...review.campaign, pieces }, proposals, offerNeedsReview };
}

export const METADATA_LABELS: Record<PieceMetadataField, string> = {
  audience: 'Audiencia', cta: 'Llamada a la acción', destinationUrl: 'Destino',
};

export function describeFlag(flag: ReviewFlag): string {
  switch (flag.kind) {
    case 'unsourced_fact':
      return `Cifra sin fuente en la ficha: «${flag.text}». No se afirma en el borrador; confírmala antes de usarla.`;
    case 'unsourced_figure':
      return `Cifra sin fuente en el texto: «${flag.figure}». No viene de ninguna cifra con fuente de la ficha; confírmala o quítala antes de publicar.`;
    case 'missing_metadata':
      return flag.field === 'destinationUrl'
        ? 'Falta el destino: la pieza necesita un enlace web válido (http o https).'
        : `Falta la ${METADATA_LABELS[flag.field].toLowerCase()} de la pieza: complétala en la ficha antes de usarla.`;
    case 'banned_term':
      return `Término prohibido por la ficha: «${flag.term}». Cámbialo antes de usar la pieza.`;
  }
}

/** Texto que se copia al portapapeles: solo el contenido de la pieza, sin los avisos internos. */
export function pieceClipboardText(piece: CampaignPiece): string {
  return `${piece.title}\n\n${piece.body}`;
}

/** Aviso tras copiar: el texto copiado no lleva los avisos, así que se recuerdan aquí. */
export function pieceCopyNotice(piece: CampaignPiece): string {
  const copied = `${CHANNEL_LABELS[piece.channel]} copiado al portapapeles. No se ha enviado ni publicado nada.`;
  const figures = piece.review.flatMap(flag => flag.kind === 'unsourced_figure' ? [`«${flag.figure}»`] : []);
  const missing = piece.review.flatMap(flag => flag.kind === 'missing_metadata' ? [METADATA_LABELS[flag.field].toLowerCase()] : []);
  const pending = [
    ...(figures.length ? [`cifras sin fuente ${figures.join(', ')}`] : []),
    ...(missing.length ? [`falta ${missing.join(', ')}`] : []),
  ];
  return pending.length ? `${copied} Pendiente de revisión antes de publicar: ${pending.join('; ')}.` : copied;
}

function isFlag(value: unknown): value is ReviewFlag {
  const flag = value as Partial<Record<string, unknown>> | null;
  if (!flag || typeof flag !== 'object') return false;
  if (flag.kind === 'banned_term') return typeof flag.term === 'string';
  if (flag.kind === 'unsourced_figure') return typeof flag.figure === 'string';
  if (flag.kind === 'missing_metadata') return typeof flag.field === 'string' && Object.hasOwn(METADATA_LABELS, flag.field);
  return flag.kind === 'unsourced_fact' && typeof flag.factId === 'string' && typeof flag.text === 'string';
}

function isOfferChange(value: unknown): value is OfferChange {
  const change = value as Partial<Record<string, unknown>> | null;
  return !!change && typeof change === 'object' && typeof change.field === 'string' && Object.hasOwn(OFFER_FIELD_LABELS, change.field)
    && typeof change.before === 'string' && typeof change.after === 'string';
}

/**
 * Restaura el borrador guardado solo si sigue correspondiendo a la misma ficha y versión:
 * si la ficha ha cambiado, se parte de cero para no mezclar textos de otra versión.
 */
export function restoreCampaignReview(raw: string | null, profiles: BrandProfile[] = sampleBrandProfiles()): CampaignReview | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw) as Partial<CampaignReview>;
    const profile = typeof value?.profileId === 'string' ? findProfile(value.profileId, profiles) : undefined;
    const brief = value?.brief;
    if (!profile || !brief || typeof brief.launch !== 'string' || typeof brief.startDate !== 'string') return null;
    const fresh = createCampaignReview(profile, brief);
    const saved = value.campaign?.pieces;
    if (value.campaign?.campaignId !== fresh.campaign.campaignId || !Array.isArray(saved)) return null;
    const pieces = fresh.campaign.pieces.map(piece => {
      const stored = saved.find(item => item?.id === piece.id);
      if (!stored || typeof stored.title !== 'string' || typeof stored.body !== 'string' || !Array.isArray(stored.review) || !stored.review.every(isFlag)) return piece;
      const edited = { ...piece, title: stored.title, body: stored.body };
      return { ...edited, review: pieceReviewFlags(edited, profile, brief.launch) };
    });
    const proposals: CampaignReview['proposals'] = {};
    const storedProposals = (value.proposals ?? {}) as Partial<Record<string, unknown>>;
    for (const piece of pieces) {
      const assetId = value.assets?.[piece.channel];
      if (assetId && campaignAssets(profile.id).some(asset => asset.id === assetId)) fresh.assets[piece.channel] = assetId;
      const version = value.offerVersions?.[piece.channel];
      if (version && Number.isSafeInteger(version) && version > 1) {
        fresh.offerVersions[piece.channel] = version;
        const price = value.acceptedPrices?.[piece.channel];
        if (typeof price === 'string' && price) fresh.acceptedPrices[piece.channel] = price;
        if (value.offerNeedsReview?.[piece.channel] === true) fresh.offerNeedsReview[piece.channel] = true;
      }
      const proposal = storedProposals[piece.channel] as Partial<PieceProposal> | undefined;
      if (proposal && typeof proposal.title === 'string' && typeof proposal.body === 'string') {
        const offerChanges = Array.isArray(proposal.offerChanges) ? proposal.offerChanges.filter(isOfferChange) : [];
        proposals[piece.channel] = offerChanges.length
          ? { title: proposal.title, body: proposal.body, offerChanges: offerChanges.map(({ field, before, after }) => ({ field, before, after })) }
          : { title: proposal.title, body: proposal.body };
      }
    }
    return { ...fresh, campaign: { ...fresh.campaign, pieces }, proposals };
  } catch {
    return null;
  }
}
