import type { CampaignChannel } from './brand-campaign.ts';
import type { CampaignReview } from './campaign-review.ts';

export interface CampaignAsset {
  id: string;
  label: string;
  variant: 'image' | 'video';
  alt?: string;
}

// Referencias ficticias. Nunca se leen ni se transfieren archivos multimedia.
export function campaignAssets(brandId: string): CampaignAsset[] {
  const name = brandId === 'marca-norte' ? 'Norte Legal' : brandId === 'marca-sur' ? 'Sur Snacks' : null;
  if (!name) return [];
  return [
    { id: `${brandId}-logo`, label: `Logotipo de ${name}`, variant: 'image', alt: name },
    { id: `${brandId}-image`, label: `Imagen de lanzamiento de ${name}`, variant: 'image' },
    { id: `${brandId}-video`, label: `Vídeo de lanzamiento de ${name}`, variant: 'video' },
  ];
}

const videoRequirements: Record<CampaignChannel, string> = {
  email: 'Faltan una miniatura con texto alternativo y un enlace al vídeo.',
  post: 'Faltan los subtítulos y la portada del vídeo.',
  landing: 'Faltan los subtítulos y la transcripción del vídeo.',
};

export function assetRequirements(channel: CampaignChannel, asset?: CampaignAsset): string[] {
  if (!asset) return [];
  if (asset.variant === 'video') return [videoRequirements[channel]];
  return asset.alt?.trim() ? [] : ['Falta el texto alternativo de la imagen.'];
}

export function selectCampaignAsset(review: CampaignReview, channel: CampaignChannel, id: string): CampaignReview {
  if (id && !campaignAssets(review.profileId).some(asset => asset.id === id)) return review;
  const assets = { ...review.assets };
  if (id) assets[channel] = id;
  else delete assets[channel];
  return { ...review, assets };
}

export function exportCampaignPiece(review: CampaignReview, channel: CampaignChannel): string {
  const { brand, pieces, campaignId } = review.campaign;
  const piece = pieces.find(item => item.channel === channel);
  if (!piece || brand.id !== review.profileId || piece.campaignId !== campaignId || piece.id !== `${campaignId}-${channel}`) {
    throw new Error('La pieza no pertenece a la ficha activa.');
  }
  const asset = campaignAssets(brand.id).find(item => item.id === review.assets[channel]);
  return JSON.stringify({
    brand, piece, offerVersion: review.offerNeedsReview[channel] ? null : review.offerVersions[channel] ?? 1,
    offerNeedsReview: review.offerNeedsReview[channel] ?? false,
    asset: asset ?? null, requirements: assetRequirements(channel, asset),
  }, null, 2);
}
