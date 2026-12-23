// Sistema de mascotas de omaBOT (#544): forma × color × estilo × ojos, con el mismo
// movimiento para todas. Aquí van los valores y su traducción desde la familia anterior
// (#117); el dibujo está en mascotArt.ts y la paleta en mascotPalette.ts.

import type { BotState } from './types';

export type MascotKind =
  | 'circulo'
  | 'cuadrado'
  | 'pastilla'
  | 'gota'
  | 'rombo'
  | 'triangulo'
  | 'hexagono'
  | 'nube'
  | 'estrella'
  | 'flor'
  | 'alubia'
  | 'arco'
  | 'escudo'
  | 'octogono'
  | 'hoja'
  | 'baldosa';
/** Estilo (en el protocolo, `material`). */
export type MascotMaterial = 'trazo' | 'solido' | 'mixto';
export type MascotEyes = 'pastillas' | 'puntos' | 'rendija' | 'uno' | 'contento';
export type MascotGaze = 'frente' | 'lado';
/** Lo que lleva puesto; `none` (o nada) es el rasgo de serie de su forma (mascotTraits.ts). */
export type MascotAccessory = 'none' | 'headset' | 'beanie' | 'glasses' | 'bow';

export const KIND_LABELS: Record<MascotKind, string> = {
  circulo: 'Círculo',
  cuadrado: 'Cuadrado',
  pastilla: 'Pastilla',
  gota: 'Gota',
  rombo: 'Rombo',
  triangulo: 'Triángulo',
  hexagono: 'Hexágono',
  nube: 'Nube',
  estrella: 'Estrella',
  flor: 'Flor',
  alubia: 'Alubia',
  arco: 'Arco',
  escudo: 'Escudo',
  octogono: 'Octógono',
  hoja: 'Hoja',
  baldosa: 'Baldosa',
};
export const KINDS = Object.keys(KIND_LABELS) as MascotKind[];

export const MATERIAL_LABELS: Record<MascotMaterial, string> = { trazo: 'Trazo', solido: 'Sólido', mixto: 'Mixto' };
export const MATERIALS = Object.keys(MATERIAL_LABELS) as MascotMaterial[];

export const EYES_LABELS: Record<MascotEyes, string> = {
  pastillas: 'Pastillas',
  puntos: 'Puntos',
  rendija: 'Rendija',
  uno: 'Uno solo',
  contento: 'Contento',
};
export const EYES = Object.keys(EYES_LABELS) as MascotEyes[];

export const GAZE_LABELS: Record<MascotGaze, string> = { frente: 'Al frente', lado: 'De lado' };
export const GAZES = Object.keys(GAZE_LABELS) as MascotGaze[];

export const ACCESSORY_LABELS: Record<MascotAccessory, string> = {
  none: 'De serie',
  headset: 'Cascos',
  beanie: 'Gorro',
  glasses: 'Gafas',
  bow: 'Pajarita',
};
export const ACCESSORIES = Object.keys(ACCESSORY_LABELS) as MascotAccessory[];

/** Equivalentes de la familia anterior (#117); los mismos que `MascotLook::normalized`. */
const LEGACY_KINDS: Record<string, MascotKind> = {
  pompon: 'nube',
  bollito: 'alubia',
  peluche: 'pastilla',
  mochi: 'arco',
  pixel: 'cuadrado',
};
const LEGACY_MATERIALS: Record<string, MascotMaterial> = {
  fur: 'solido',
  felt: 'solido',
  clay: 'solido',
  gummy: 'mixto',
  flat: 'trazo',
};

function pick<T extends string>(value: string | undefined, valid: readonly T[], legacy: Record<string, T>, fallback: T): T {
  if (value && (valid as readonly string[]).includes(value)) return value as T;
  return (value && legacy[value]) || fallback;
}

export interface MascotShape {
  kind: MascotKind;
  material: MascotMaterial;
  eyes: MascotEyes;
  gaze: MascotGaze;
  /** Solo si lleva algo puesto. */
  accessory?: MascotAccessory;
}

/** Lo que llega del protocolo: `shape` y `style` mandan sobre `kind` y `material`. */
export interface MascotInput {
  kind?: string;
  material?: string;
  shape?: string;
  style?: string;
  eyes?: string;
  gaze?: string;
  accessory?: string;
}

/** Traduce lo que venga (actual, de #117 o desconocido) a valores del sistema nuevo. */
export function normalizeShape(m: MascotInput): MascotShape {
  const worn = pick(m.accessory, ACCESSORIES, {}, 'none');
  return {
    kind: pick(m.shape ?? m.kind, KINDS, LEGACY_KINDS, 'nube'),
    material: pick(m.style ?? m.material, MATERIALS, LEGACY_MATERIALS, 'solido'),
    eyes: pick(m.eyes, EYES, {}, 'pastillas'),
    gaze: pick(m.gaze, GAZES, {}, 'frente'),
    ...(worn === 'none' ? {} : { accessory: worn }),
  };
}

/** Etiquetas largas (accesibilidad), como en el diseño. */
export const STATE_LABELS: Record<BotState, string> = {
  idle: 'en reposo',
  listening: 'escuchando',
  thinking: 'pensando',
  working: 'trabajando',
  waiting_approval: 'esperando tu aprobación',
  blocked: 'bloqueado',
  error: 'con un error',
  celebrating: 'celebrando',
  sleeping: 'durmiendo',
  patrolling: 'de ronda',
};

/** Etiquetas cortas para listas (barra lateral). */
export const STATE_SHORT: Record<BotState, string> = {
  ...STATE_LABELS,
  idle: 'en reposo',
  waiting_approval: 'espera tu ok',
  error: 'error',
};

/** Color de la etiqueta de estado (paleta Tokyo Night). */
export const STATE_COLORS: Record<BotState, string> = {
  idle: 'var(--muted)',
  listening: 'var(--green)',
  thinking: 'var(--cyan)',
  working: 'var(--purple)',
  waiting_approval: 'var(--yellow)',
  blocked: 'var(--orange)',
  error: 'var(--red)',
  celebrating: 'var(--yellow)',
  sleeping: 'var(--muted)',
  patrolling: 'var(--teal)',
};
