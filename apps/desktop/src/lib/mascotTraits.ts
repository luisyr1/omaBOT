// El rasgo de cada mascota (#544): lo que la distingue de otra con su misma forma.
//
// Lo decide el campo `accessory` que ya viaja en el protocolo. Sin valor (o con uno que no se
// conoce) cada forma trae el suyo de serie: no depende de la semilla para que el editor, las
// plantillas y el chat enseñen siempre la misma. Mismo trazo que el cuerpo y sin recursos.

import { SHAPES, topAt, type Pt } from './mascotArt.ts';
import type { MascotAccessory, MascotKind } from './mascot';

/** De serie, según la forma. */
export type NaturalTrait = 'antena' | 'mechon' | 'cresta' | 'cuernos';
/** Elegidos por la persona o la plantilla. */
export type WornTrait = 'cascos' | 'gorro' | 'gafas' | 'pajarita';
export type MascotTrait = NaturalTrait | WornTrait;

const WORN: Record<Exclude<MascotAccessory, 'none'>, WornTrait> = {
  headset: 'cascos',
  beanie: 'gorro',
  glasses: 'gafas',
  bow: 'pajarita',
};

export const NATURAL: Record<MascotKind, NaturalTrait> = {
  circulo: 'mechon',
  cuadrado: 'antena',
  pastilla: 'cuernos',
  gota: 'mechon',
  rombo: 'cuernos',
  triangulo: 'antena',
  hexagono: 'cresta',
  nube: 'antena',
  estrella: 'antena',
  flor: 'mechon',
  alubia: 'cresta',
  arco: 'cuernos',
  escudo: 'cresta',
  octogono: 'antena',
  hoja: 'antena',
  baldosa: 'mechon',
};

export function traitFor(kind: MascotKind, accessory?: string): MascotTrait {
  return WORN[accessory as keyof typeof WORN] ?? NATURAL[kind];
}

/**
 * Cómo se pinta un trazo: con el color del cuerpo (`body`), el de los ojos (`eye`), como un corte
 * siempre oscuro (`cut`) o como una prenda: `gear` se separa del fondo y del cuerpo, `pad` es
 * siempre clara y `cloth` es la tela (el color del cuerpo; en macizo, más oscura).
 */
export type Tone = 'body' | 'eye' | 'cut' | 'gear' | 'pad' | 'cloth';

export interface TraitStroke {
  d: string;
  /** Relleno (sin valor, hueco). */
  fill?: Tone;
  /** Como el cuerpo: con el relleno y el contorno de su estilo. */
  skin?: boolean;
  /** Contorno (sin valor, sin él) y su grosor. */
  stroke?: Tone;
  width?: number;
  /** Detalle que solo se pinta en grande: en pequeño emborrona. */
  fine?: boolean;
}

export interface TraitPart {
  strokes: TraitStroke[];
  /** Punto por el que se une al cuerpo: gira alrededor de él. */
  pivot: Pt;
  /** Media anchura de la raíz: en macizo, tapa la junta con el cuerpo cuando gira. */
  root?: number;
  /** Cuánto lo mueve el balanceo, y cuánto cae con el ánimo. */
  sway: number;
  droop: number;
  /** Por delante de la cara o por detrás del cuerpo. */
  front?: boolean;
  /** Va con los ojos y resbala con `slip`. */
  face?: boolean;
}

const n = (v: number) => String(Math.round(v * 10) / 10);
/** Path con números sueltos: `p('M', x, y, 'l', dx, dy)`. */
const p = (...parts: (string | number)[]) => parts.map((x) => (typeof x === 'number' ? n(x) + ' ' : x)).join('').trim();

/** Punto más alto del rasgo, para encoger lo justo la mascota y que quepa. */
export function traitTop(trait: MascotTrait, kind: MascotKind): number {
  const s = SHAPES[kind];
  const top = topAt(s, anchorX(kind));
  switch (trait) {
    case 'antena':
      return top - 21;
    case 'mechon':
      return top - 15;
    case 'cresta':
      return top - 14;
    case 'cuernos':
      return Math.min(topAt(s, 32), topAt(s, 68)) - 15;
    case 'cascos':
      return Math.min(HEADSETS[kind][2] - 4, ...s.top);
    case 'gorro':
      return hatTop(kind);
    default:
      return Math.min(...s.top);
  }
}

/** Dónde nacen antena, mechón y cresta: casi siempre en medio; en la nube, en un lóbulo bajo. */
const ANCHORS: Partial<Record<MascotKind, number>> = { hoja: 78, alubia: 46, nube: 69, baldosa: 42 };
const anchorX = (kind: MascotKind) => ANCHORS[kind] ?? 50;

/** Pajarita donde no cabe la normal: centro y escala, para que no se salga del cuerpo. */
const BOWS: Partial<Record<MascotKind, [number, number, number]>> = {
  triangulo: [50, 78, 0.62],
  estrella: [50, 65, 0.65],
  hoja: [44, 70, 0.8],
  nube: [48, 73, 0.7],
  pastilla: [50, 68, 0.85],
  rombo: [50, 72, 0.75],
  flor: [50, 70.5, 0.72],
  baldosa: [52, 70, 0.85],
};

/** El dibujo del rasgo sobre una forma, con los ojos en `eye` y separados `gap` (0: uno solo). */
export function traitParts(trait: MascotTrait, kind: MascotKind, eye: Pt, gap: number): TraitPart[] {
  const s = SHAPES[kind];
  const x = anchorX(kind);
  const y = topAt(s, x);
  switch (trait) {
    case 'antena':
      return [
        {
          pivot: [x, y],
          sway: 1,
          droop: 34,
          strokes: [
            { d: p('M', x, y, 'c', -1, -6, 1, -11, 5, -14), stroke: 'body', width: 4 },
            { d: p('M', x + 1.4, y - 16, 'a', 4.6, 4.6, '0 1 1 ', 9.2, 0, 'a', 4.6, 4.6, '0 1 1 ', -9.2, 0, 'Z'), fill: 'body' },
          ],
        },
      ];
    case 'mechon':
      // Dos mechas peinadas hacia un lado, la de detrás más corta.
      return [
        {
          pivot: [x, y],
          sway: 0.8,
          droop: 20,
          strokes: [
            { d: p('M', x - 5, topAt(s, x - 5) + 1, 'c', -1, -9, 5, -15, 15, -14), stroke: 'body', width: 5 },
            { d: p('M', x + 3, topAt(s, x + 3) + 1, 'c', 1, -5, 5, -7, 10, -6), stroke: 'body', width: 5 },
          ],
        },
      ];
    case 'cresta':
      // Una aleta echada hacia atrás, de una pieza.
      return [
        {
          pivot: [x, y],
          root: 11,
          sway: 0.6,
          droop: 7,
          strokes: [
            {
              d: p('M', x - 13, topAt(s, x - 13), 'Q', x - 5, y - 15, x + 13, y - 14, 'Q', x + 6, y - 8, x + 9, topAt(s, x + 9)),
              skin: true,
            },
          ],
        },
      ];
    case 'cuernos':
      return [-1, 1].map((side) => {
        const at = (dx: number) => 50 + side * dx;
        const from = topAt(s, at(18));
        return {
          pivot: [at(18), from] as Pt,
          sway: 0.3,
          droop: 12 * side,
          strokes: [{ d: p('M', at(18), from, 'c', side * 7, -1, side * 9, -6, side * 6, -13), stroke: 'body' as const, width: 6 }],
        };
      });
    case 'cascos': {
      // Una sola curva de lado a lado, por encima de la cabeza y sin seguir su silueta. El corte
      // oscuro que lleva debajo la separa del cuerpo sea cual sea su color.
      const [l, r, apex, bulge] = HEADSETS[kind];
      const cy = eye[1] - 1;
      const pull = cy - (cy - apex) / 0.75;
      const band = p('M', l, cy, 'C', l - bulge, pull, r + bulge, pull, r, cy);
      const pad = (cx: number) => p('M', cx - 5, cy - 4, 'a', 5, 5, '0 0 1 ', 10, 0, 'v', 9, 'a', 5, 5, '0 0 1 ', -10, 0, 'Z');
      const mic = p('M', l + 1, cy + 9, 'q', 1, 6, 9, 6);
      return [
        {
          pivot: [50, cy],
          sway: 0.1,
          droop: 0,
          front: true,
          strokes: [
            { d: band, stroke: 'cut', width: 8.4 },
            { d: band, stroke: 'gear', width: 4.8 },
            { d: mic, stroke: 'cut', width: 5.4, fine: true },
            { d: mic, stroke: 'gear', width: 2.6, fine: true },
            { d: p('M', l + 11, cy + 15, 'h', 3), stroke: 'cut', width: 8, fine: true },
            { d: p('M', l + 11, cy + 15, 'h', 3), stroke: 'gear', width: 5, fine: true },
            { d: pad(l) + pad(r), fill: 'pad', stroke: 'cut', width: 2 },
          ],
        },
      ];
    }
    case 'gorro': {
      // Calado, no apoyado: la vuelta abraza la cabeza y la tela tapa lo que queda por encima.
      const [cx, base, half, rise, tilt] = HATS[kind];
      const [c, k] = [Math.cos(tilt), Math.sin(tilt)];
      const at = (u: number, v: number) => [cx + u * c - v * k, base + u * k + v * c] as const;
      const w = half - 1;
      const rib = (u: number) => p('M', ...at(u, -2.4), 'L', ...at(u, 2.4));
      return [
        {
          pivot: [cx, base],
          sway: 0.16,
          droop: 0,
          front: true,
          strokes: [
            {
              // La copa cae hacia un lado: así se lee como lana y no como tapa.
              d: p('M', ...at(-w, 0), 'C', ...at(-w, -rise * 0.75), ...at(-w * 0.45, -rise), ...at(w * 0.15, -rise), 'C', ...at(w * 0.75, -rise * 1.02), ...at(w * 1.02, -rise * 0.6), ...at(w, 0), 'Z'),
              fill: 'cloth',
            },
            { d: p('M', ...at(-half, 0), 'L', ...at(half, 0)), stroke: 'cut', width: 12.4 },
            { d: p('M', ...at(-half, 0), 'L', ...at(half, 0)), stroke: 'gear', width: 9.4 },
            { d: [-0.6, -0.2, 0.2, 0.6].map((u) => rib(u * half)).join(''), stroke: 'cut', width: 1.5, fine: true },
          ],
        },
      ];
    }
    case 'gafas': {
      const [l, r] = SIDES[kind];
      const cy = eye[1];
      const lens = gap ? 10.4 : 13;
      const xs = gap ? [eye[0] - gap - 1.6, eye[0] + gap + 1.6] : [eye[0]];
      const ring = (cx: number) => p('M', cx - lens, cy, 'a', lens, lens, '0 1 1 ', lens * 2, 0, 'a', lens, lens, '0 1 1 ', -lens * 2, 0, 'Z');
      return [
        {
          pivot: [eye[0], cy],
          sway: 0.05,
          droop: 0,
          front: true,
          face: true,
          strokes: [
            { d: xs.map(ring).join(''), stroke: 'eye', width: 3 },
            // Patillas hasta el borde; con un solo ojo, el cordón del monóculo.
            gap
              ? { d: p('M', xs[0] - lens, cy - 2, 'L', l + 5, cy - 5, 'M', xs[1] + lens, cy - 2, 'L', r - 5, cy - 5), stroke: 'eye', width: 2.6 }
              : { d: p('M', eye[0] + lens, cy + 3, 'q', 5, 10, 1, Math.min(20, s.foot - cy - 9)), stroke: 'eye', width: 2.2 },
          ],
        },
      ];
    }
    case 'pajarita': {
      const [cx, cy, k] = BOWS[kind] ?? [50 + (eye[0] - 50) * 0.4, Math.min(s.foot - 11, eye[1] + 24), 1];
      return [
        {
          pivot: [cx, cy],
          sway: 0.35,
          droop: 0,
          front: true,
          strokes: [
            {
              d: p('M', cx, cy, 'L', cx - 11 * k, cy - 6 * k, 'V', cy + 6 * k, 'Z', 'M', cx, cy, 'L', cx + 11 * k, cy - 6 * k, 'V', cy + 6 * k, 'Z'),
              fill: 'eye',
              stroke: 'eye',
              width: 3 * k,
            },
          ],
        },
      ];
    }
  }
}

/** Cascos a la medida: dónde van las almohadillas, altura de la diadema y cuánto se abre. */
const HEADSETS: Record<MascotKind, [number, number, number, number]> = {
  circulo: [11, 89, 5, 6],
  cuadrado: [13, 87, 4, 8],
  pastilla: [9, 91, 13, 6],
  gota: [18, 82, 27, 2],
  rombo: [15, 85, 21, 2],
  triangulo: [24, 76, 32, 0],
  hexagono: [13, 87, 3, 7],
  nube: [8, 91, 16, 2],
  estrella: [25, 75, 17, 2],
  flor: [11, 88, 12, 4],
  alubia: [11, 90, 8, 8],
  arco: [15, 85, 7, 6],
  escudo: [13, 87, 2, 8],
  octogono: [10, 90, 2, 7],
  hoja: [23, 82, 22, 3],
  baldosa: [16, 84, 6, 6],
};

/** Gorro a la medida: centro, altura de la vuelta, media anchura, copa e inclinación (rad). */
const HATS: Record<MascotKind, [number, number, number, number, number]> = {
  circulo: [50, 22, 27, 23, 0],
  cuadrado: [50, 20, 36, 21, 0],
  pastilla: [50, 28.5, 30, 20, 0],
  gota: [50, 42, 26, 44, 0],
  rombo: [50, 28, 24, 30, 0],
  triangulo: [50, 45, 21, 41, 0],
  hexagono: [50, 23, 29, 25, 0],
  nube: [40.5, 38, 19, 23, -0.08],
  estrella: [50, 29, 14, 32, 0],
  flor: [50, 27, 18, 32, 0],
  alubia: [54, 25, 33, 21, 0],
  arco: [50, 30, 28, 25, 0],
  escudo: [50, 19, 35, 22, 0],
  octogono: [50, 23, 29, 23, 0],
  hoja: [64, 29, 25, 27, 0.2],
  baldosa: [53, 24, 31, 23, 0.244],
};
/** Punto más alto del gorro. */
function hatTop(kind: MascotKind): number {
  const [, base, half, rise, tilt] = HATS[kind];
  return base - rise * Math.cos(tilt) - half * 0.3 * Math.abs(Math.sin(tilt));
}

/** Bordes izquierdo y derecho a la altura de los ojos. */
const SIDES: Record<MascotKind, Pt> = {
  circulo: [12, 88],
  cuadrado: [14, 86],
  pastilla: [9, 91],
  gota: [17, 83],
  rombo: [9, 91],
  triangulo: [18, 82],
  hexagono: [14, 86],
  nube: [5, 94],
  estrella: [9, 91],
  flor: [8, 92],
  alubia: [12, 90],
  arco: [16, 84],
  escudo: [14, 86],
  octogono: [11, 89],
  hoja: [21, 82],
  baldosa: [17, 83],
};
