// Corte sintético de #915: de una ficha de marca versionada salen tres borradores
// (correo, publicación y página) con un identificador de campaña compartido.
// Todo es local y en memoria: no hay red, credenciales ni proveedores, y nada se publica.

export type CampaignChannel = 'email' | 'post' | 'landing';
export type BrandTone = 'formal' | 'cercano';

export interface BrandSource { id: string; label: string }
export interface BrandFact { id: string; text: string; sourceId?: string }

export interface BrandProfile {
  id: string;
  version: number;
  name: string;
  audience: string;
  tone: BrandTone;
  approvedExamples: string[];
  bannedTerms: string[];
  sources: BrandSource[];
  facts: BrandFact[];
  objective: string;
  cta: string;
  landingUrl: string;
}

export interface CampaignBrief { launch: string; startDate: string }

/** Metadatos que toda pieza debe llevar rellenos antes de usarse. */
export type PieceMetadataField = 'audience' | 'cta' | 'destinationUrl';

export type ReviewFlag =
  | { kind: 'unsourced_fact'; factId: string; text: string }
  | { kind: 'unsourced_figure'; figure: string }
  | { kind: 'missing_metadata'; field: PieceMetadataField }
  | { kind: 'banned_term'; term: string };

export interface CampaignPiece {
  id: string;
  campaignId: string;
  channel: CampaignChannel;
  proposedDate: string;
  audience: string;
  cta: string;
  destinationUrl: string;
  title: string;
  body: string;
  review: ReviewFlag[];
}

export interface BrandCampaign {
  campaignId: string;
  brand: { id: string; name: string; version: number };
  calendar: { channel: CampaignChannel; date: string }[];
  pieces: CampaignPiece[];
}

// Orden y desfase (en días desde el inicio) de cada pieza en el calendario.
const PLAN: { channel: CampaignChannel; offset: number }[] = [
  { channel: 'landing', offset: 0 },
  { channel: 'email', offset: 1 },
  { channel: 'post', offset: 2 },
];

const OPENINGS: Record<BrandTone, Record<CampaignChannel, (launch: string) => string>> = {
  formal: {
    email: launch => `Le presentamos ${launch}.`,
    post: launch => `Presentamos ${launch}.`,
    landing: launch => `${launch}: información completa.`,
  },
  cercano: {
    email: launch => `¡Te contamos lo nuevo: ${launch}!`,
    post: launch => `¡Ya está aquí ${launch}!`,
    landing: launch => `Todo sobre ${launch}, sin rodeos.`,
  },
};

export class BrandCampaignError extends Error {}

function slug(text: string): string {
  return text.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
}

function addDays(isoDate: string, days: number): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(isoDate);
  const date = match ? new Date(Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3]))) : null;
  if (!match || !date || date.toISOString().slice(0, 10) !== isoDate) throw new BrandCampaignError(`Fecha de inicio no válida: ${isoDate}`);
  date.setUTCDate(date.getUTCDate() + days);
  return date.toISOString().slice(0, 10);
}

export function findBannedTerms(text: string, terms: string[]): ReviewFlag[] {
  const lower = text.toLocaleLowerCase('es');
  return terms.filter(term => term.trim() && lower.includes(term.toLocaleLowerCase('es'))).map(term => ({ kind: 'banned_term', term }));
}

/** Cifras de la ficha que se pueden afirmar: las que tienen su fuente en esa misma ficha. */
function sourcedFacts(profile: BrandProfile): BrandFact[] {
  const ids = new Set(profile.sources.map(source => source.id));
  return profile.facts.filter(fact => fact.sourceId !== undefined && ids.has(fact.sourceId));
}

/** Fuentes de la ficha cuya cifra aparece tal cual en el texto de la pieza. */
export function citedSources(piece: Pick<CampaignPiece, 'title' | 'body'>, profile: BrandProfile): BrandSource[] {
  const text = `${piece.title}\n${piece.body}`;
  const ids = new Set(sourcedFacts(profile).filter(fact => text.includes(fact.text)).map(fact => fact.sourceId));
  return profile.sources.filter(source => ids.has(source.id));
}

const MONTHS = 'enero|febrero|marzo|abril|mayo|junio|julio|agosto|septiembre|setiembre|octubre|noviembre|diciembre';
// Lo que no se trata como cifra que afirmar: enlaces, fechas e importes. Precio y fecha los
// gestiona el cambio de oferta; las fechas y los precios los fija la propia campaña.
const NOT_FIGURES: RegExp[] = [
  /https?:\/\/\S+/giu,
  /\b\d{4}-\d{2}-\d{2}\b/gu,
  /\b\d{1,2}\/\d{1,2}(?:\/\d{2,4})?\b/gu,
  new RegExp(`\\b\\d{1,2}\\s+de\\s+(?:${MONTHS})(?:\\s+de\\s+\\d{4})?`, 'giu'),
  /[€$£]\s?\d+(?:[.,]\d+)*|\d+(?:[.,]\d+)*\s?(?:€|\$|£|eur\b|euros?\b)/giu,
];
const FIGURE = /\d+(?:[.,]\d+)*(?:\s?%)?/gu;

/**
 * Cifras del texto que no vienen de una cifra con fuente de la ficha: se señalan para revisión
 * en vez de darse por buenas. Lo citado con su fuente («… (fuente: …)»), los enlaces, las fechas
 * y los importes no cuentan, ni los nombres que pone la persona (el lanzamiento del encargo
 * vigente y el nombre de la marca) cuando aparecen completos tal cual.
 */
export function findUnsourcedFigures(text: string, profile: BrandProfile, launch = ''): ReviewFlag[] {
  let rest = text;
  for (const name of [launch.trim(), profile.name.trim()]) if (name) rest = rest.split(name).join(' ');
  for (const source of profile.sources) rest = rest.split(`(fuente: ${source.label})`).join(' ');
  for (const fact of sourcedFacts(profile)) rest = rest.split(fact.text).join(' ');
  for (const pattern of NOT_FIGURES) rest = rest.replace(pattern, ' ');
  const figures = new Set((rest.match(FIGURE) ?? []).map(figure => figure.replace(/\s+/gu, ' ')));
  return [...figures].map(figure => ({ kind: 'unsourced_figure', figure }));
}

function isWebUrl(value: string): boolean {
  try {
    const url = new URL(value.trim());
    return (url.protocol === 'https:' || url.protocol === 'http:') && !!url.hostname;
  } catch {
    return false;
  }
}

/** Metadatos vacíos o no válidos de la pieza: sin ellos la pieza no está lista para usarse. */
export function findMissingMetadata(piece: Pick<CampaignPiece, PieceMetadataField>): ReviewFlag[] {
  const missing: PieceMetadataField[] = [];
  if (!piece.audience.trim()) missing.push('audience');
  if (!piece.cta.trim()) missing.push('cta');
  if (!isWebUrl(piece.destinationUrl)) missing.push('destinationUrl');
  return missing.map(field => ({ kind: 'missing_metadata', field }));
}

/** Avisos que dependen del texto vigente de la pieza; se recalculan al editarla. */
export function pieceContentFlags(piece: Pick<CampaignPiece, 'title' | 'body' | PieceMetadataField>, profile: BrandProfile, launch: string): ReviewFlag[] {
  const text = [piece.title, piece.body, piece.audience, piece.cta, piece.destinationUrl].join('\n');
  return [...findMissingMetadata(piece), ...findUnsourcedFigures(text, profile, launch), ...findBannedTerms(text, profile.bannedTerms)];
}

/** Prepara los tres borradores de una marca. Solo lee la ficha que recibe. */
export function buildBrandCampaign(profile: BrandProfile, brief: CampaignBrief): BrandCampaign {
  const launch = brief.launch.trim();
  if (!launch) throw new BrandCampaignError('Falta el nombre del lanzamiento.');
  if (!Number.isSafeInteger(profile.version) || profile.version < 1) throw new BrandCampaignError('La ficha de marca necesita una versión positiva.');
  const campaignId = `cmp-${slug(profile.id)}-v${profile.version}-${slug(launch)}-${brief.startDate}`;
  const sourceLabels = new Map(profile.sources.map(source => [source.id, source.label]));
  // Una cifra solo se afirma si su fuente está en esta misma ficha; si no, queda para revisión.
  const sourced = sourcedFacts(profile);
  const unsourced: ReviewFlag[] = profile.facts
    .filter(fact => !sourced.includes(fact))
    .map(fact => ({ kind: 'unsourced_fact', factId: fact.id, text: fact.text }));
  const factLines = sourced.map(fact => `${fact.text} (fuente: ${sourceLabels.get(fact.sourceId ?? '')})`);

  const pieces = PLAN.map(({ channel, offset }) => {
    const title = channel === 'email' ? `Asunto: ${launch}` : channel === 'post' ? `${profile.name} · ${launch}` : `${launch} | ${profile.name}`;
    const body = [OPENINGS[profile.tone][channel](launch), profile.objective, ...factLines, `${profile.cta}: ${profile.landingUrl}`].join('\n');
    const piece = {
      id: `${campaignId}-${channel}`,
      campaignId,
      channel,
      proposedDate: addDays(brief.startDate, offset),
      audience: profile.audience,
      cta: profile.cta,
      destinationUrl: profile.landingUrl,
      title,
      body,
    };
    // Se revisan todos los campos de texto visibles de la pieza, no solo el cuerpo.
    return { ...piece, review: [...unsourced, ...pieceContentFlags(piece, profile, launch)] };
  });

  return {
    campaignId,
    brand: { id: profile.id, name: profile.name, version: profile.version },
    calendar: pieces.map(piece => ({ channel: piece.channel, date: piece.proposedDate })),
    pieces,
  };
}

/** Dos marcas ficticias de tonos opuestos para la demo y las pruebas. */
export function sampleBrandProfiles(): BrandProfile[] {
  return [
    {
      id: 'marca-norte', version: 3, name: 'Norte Legal (ficticia)', audience: 'Despachos pequeños', tone: 'formal',
      approvedExamples: ['Le informamos de las novedades del trimestre.'], bannedTerms: ['gratis', 'garantizado'],
      sources: [{ id: 'n-encuesta', label: 'Encuesta interna ficticia 2026' }],
      facts: [
        { id: 'n-ahorro', text: 'Reduce un 20 % el tiempo de archivo', sourceId: 'n-encuesta' },
        { id: 'n-clientes', text: 'Más de 500 despachos lo usan' },
      ],
      objective: 'Solicitar una demostración.', cta: 'Solicite una demostración', landingUrl: 'https://example.com/norte/demo',
    },
    {
      id: 'marca-sur', version: 1, name: 'Sur Snacks (ficticia)', audience: 'Estudiantes', tone: 'cercano',
      approvedExamples: ['¡Pruébalo y nos cuentas!'], bannedTerms: ['milagro'],
      sources: [{ id: 's-cata', label: 'Cata ficticia de enero' }],
      facts: [{ id: 's-cata', text: '9 de cada 10 lo repetirían', sourceId: 's-cata' }],
      objective: 'Probar el nuevo sabor en la tienda.', cta: 'Pide tu muestra', landingUrl: 'https://example.com/sur/muestra',
    },
  ];
}
