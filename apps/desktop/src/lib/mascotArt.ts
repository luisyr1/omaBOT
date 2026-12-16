// Dibujo de las mascotas (#544): formas, ojos, estilo y expresión por estado.
//
// Todo es geometría pura sobre un viewBox de 100×100 (sin filtros ni imágenes), para que se
// pueda probar sin DOM. Mascot.svelte lo pinta en SVG y le pone la única animación CSS.

import type { BotState } from './types';
import type { MascotEyes, MascotKind, MascotMaterial } from './mascot';
import { EYE_INK } from './mascotPalette.ts';

export type Pt = [number, number];

const f = (n: number) => String(Math.round(n * 10) / 10);

/** Polígono con las esquinas suavizadas (radio `r`, limitado a media arista). */
export function roundedPolygon(points: Pt[], r: number): string {
  const n = points.length;
  let d = '';
  for (let i = 0; i < n; i++) {
    const p = points[i];
    const a = points[(i + n - 1) % n];
    const b = points[(i + 1) % n];
    const la = Math.hypot(a[0] - p[0], a[1] - p[1]);
    const lb = Math.hypot(b[0] - p[0], b[1] - p[1]);
    const rr = Math.min(r, la / 2, lb / 2);
    const p1: Pt = [p[0] + ((a[0] - p[0]) / la) * rr, p[1] + ((a[1] - p[1]) / la) * rr];
    const p2: Pt = [p[0] + ((b[0] - p[0]) / lb) * rr, p[1] + ((b[1] - p[1]) / lb) * rr];
    d += `${i === 0 ? 'M' : 'L'}${f(p1[0])} ${f(p1[1])}Q${f(p[0])} ${f(p[1])} ${f(p2[0])} ${f(p2[1])}`;
  }
  return d + 'Z';
}

/** Vértices de un polígono regular (el primero, arriba si `rot` es 0). */
function regular(n: number, radius: number, rot = 0, cx = 50, cy = 50): Pt[] {
  return Array.from({ length: n }, (_, i) => {
    const a = ((rot - 90 + (360 * i) / n) * Math.PI) / 180;
    return [cx + radius * Math.cos(a), cy + radius * Math.sin(a)] as Pt;
  });
}

/** Estrella de `n` puntas, alternando radio exterior e interior. */
function star(n: number, outer: number, inner: number): Pt[] {
  return regular(n * 2, 1).map(([x, y], i) => {
    const r = i % 2 ? inner : outer;
    return [50 + (x - 50) * r, 50 + (y - 50) * r] as Pt;
  });
}

/** Flor de `n` lóbulos: arcos grandes entre valles sobre un círculo. */
function flower(n: number, valley: number, lobe: number, cy = 52): string {
  const pts = regular(n, valley, 180 / n, 50, cy);
  let d = `M${f(pts[0][0])} ${f(pts[0][1])}`;
  for (let i = 1; i <= n; i++) {
    const p = pts[i % n];
    d += `A${lobe} ${lobe} 0 1 1 ${f(p[0])} ${f(p[1])}`;
  }
  return d + 'Z';
}

function rotate(points: Pt[], deg: number, cx = 50, cy = 50): Pt[] {
  const a = (deg * Math.PI) / 180;
  const [c, s] = [Math.cos(a), Math.sin(a)];
  return points.map(([x, y]) => [cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c] as Pt);
}

const square = (half: number): Pt[] => [
  [50 - half, 50 - half],
  [50 + half, 50 - half],
  [50 + half, 50 + half],
  [50 - half, 50 + half],
];

export interface ShapeDef {
  /** Contorno (path SVG) en el viewBox 0..100. */
  d: string;
  /** Centro de los ojos. */
  eye: Pt;
  /** Distancia del centro a cada ojo. */
  gap: number;
}

/** Las 16 formas, cada una con el centro de sus ojos. */
export const SHAPES: Record<MascotKind, ShapeDef> = {
  circulo: { d: 'M12 52A38 38 0 1 1 88 52A38 38 0 1 1 12 52Z', eye: [50, 48], gap: 10 },
  cuadrado: { d: roundedPolygon(square(36), 18), eye: [50, 48], gap: 10 },
  pastilla: { d: 'M36 24H64A27 27 0 0 1 64 78H36A27 27 0 0 1 36 24Z', eye: [50, 50], gap: 10 },
  gota: { d: 'M50 8C50 8 17 44 17 63A33 33 0 0 0 83 63C83 44 50 8 50 8Z', eye: [50, 64], gap: 10 },
  rombo: { d: roundedPolygon(regular(4, 44), 9), eye: [50, 51], gap: 9 },
  triangulo: { d: roundedPolygon(regular(3, 50, 0, 50, 60), 12), eye: [50, 66], gap: 9 },
  hexagono: { d: roundedPolygon(regular(6, 42), 8), eye: [50, 50], gap: 10 },
  nube: {
    d: 'M26 82A16 16 0 0 1 20 52A18 18 0 0 1 40 30A16 16 0 0 1 66 28A18 18 0 0 1 80 52A16 16 0 0 1 74 82Z',
    eye: [50, 58],
    gap: 10,
  },
  estrella: { d: roundedPolygon(star(4, 46, 22), 7), eye: [50, 50], gap: 8 },
  flor: { d: flower(5, 24, 17), eye: [50, 53], gap: 9 },
  alubia: {
    d: 'M30 20C48 12 62 25 72 20C88 13 95 40 88 58C80 84 52 88 34 84C14 80 7 58 14 40C17 30 22 24 30 20Z',
    eye: [50, 50],
    gap: 10,
  },
  arco: { d: 'M16 84V50A34 34 0 0 1 84 50V84Q84 88 80 88H20Q16 88 16 84Z', eye: [50, 56], gap: 10 },
  escudo: { d: 'M50 10L82 19Q86 20 86 24V48C86 70 68 84 50 92C32 84 14 70 14 48V24Q14 20 18 19Z', eye: [50, 45], gap: 10 },
  octogono: { d: roundedPolygon(regular(8, 42, 22.5), 6), eye: [50, 50], gap: 10 },
  hoja: { d: 'M18 84C13 50 32 18 86 13C90 60 66 89 18 84Z', eye: [54, 51], gap: 9 },
  baldosa: { d: roundedPolygon(rotate(square(32), 14), 16), eye: [50, 50], gap: 10 },
};

/** Desplazamiento de los ojos con la mirada «de lado» (arriba a la derecha). */
export const SIDE_GAZE: Pt = [5, -4];

/** Ojos que se pintan: los elegidos o los que impone el estado. */
export type EyeForm = MascotEyes | 'cerrados' | 'redondos';

/** Expresión: el estado manda sobre los ojos elegidos; al pulsar, contentos un momento. */
export function expression(eyes: MascotEyes, state: BotState, pressed = false): EyeForm {
  if (pressed) return eyes === 'contento' ? 'redondos' : 'contento';
  if (state === 'sleeping') return 'cerrados';
  if (state === 'celebrating') return 'contento';
  if (state === 'waiting_approval') return 'redondos';
  return eyes;
}

/** Ceño (cejas inclinadas hacia dentro) en error y bloqueado. */
export function frowns(state: BotState): boolean {
  return state === 'error' || state === 'blocked';
}

export type EyeEl =
  | { t: 'rect'; x: number; y: number; w: number; h: number; r: number }
  | { t: 'circle'; cx: number; cy: number; r: number }
  | { t: 'path'; d: string };

/** Escala de los ojos según el tamaño en px: a 16 px se agrandan para seguir leyéndose. */
export function eyeScale(size: number): number {
  if (size <= 16) return 1.45;
  if (size <= 20) return 1.3;
  if (size <= 24) return 1.15;
  return 1;
}

function pill(cx: number, cy: number, w: number, h: number, r: number): EyeEl {
  return { t: 'rect', x: cx - w / 2, y: cy - h / 2, w, h, r };
}

/** Geometría de los ojos centrados en (cx, cy), con `gap` a cada lado y escala `k`. */
export function eyeShapes(form: EyeForm, [cx, cy]: Pt, gap: number, k = 1): EyeEl[] {
  const g = gap * Math.min(k, 1.2);
  const xs = [cx - g, cx + g];
  switch (form) {
    case 'pastillas':
      return xs.map((x) => pill(x, cy, 6 * k, 13 * k, 3 * k));
    case 'puntos':
      return xs.map((x) => ({ t: 'circle', cx: x, cy, r: 4 * k }));
    case 'redondos':
      return xs.map((x) => ({ t: 'circle', cx: x, cy, r: 5 * k }));
    case 'rendija':
      return xs.map((x) => pill(x, cy, 9 * k, 3.5 * k, 1.75 * k));
    case 'uno':
      return [pill(cx, cy, 8 * k, 15 * k, 4 * k)];
    case 'contento':
      return xs.map((x) => ({ t: 'path', d: `M${f(x - 4 * k)} ${f(cy + 2 * k)}Q${f(x)} ${f(cy - 5 * k)} ${f(x + 4 * k)} ${f(cy + 2 * k)}` }));
    case 'cerrados':
      return xs.map((x) => ({ t: 'path', d: `M${f(x - 4 * k)} ${f(cy)}Q${f(x)} ${f(cy + 4 * k)} ${f(x + 4 * k)} ${f(cy)}` }));
  }
}

/** Cejas del ceño, inclinadas hacia el centro. */
export function browPaths([cx, cy]: Pt, gap: number, k = 1): string[] {
  const g = gap * Math.min(k, 1.2);
  const y = cy - 11 * k;
  return [
    `M${f(cx - g - 5 * k)} ${f(y - 2 * k)}L${f(cx - g + 4 * k)} ${f(y + 2 * k)}`,
    `M${f(cx + g + 5 * k)} ${f(y - 2 * k)}L${f(cx + g - 4 * k)} ${f(y + 2 * k)}`,
  ];
}

export interface Paint {
  fill: string;
  fillOpacity: number;
  stroke: string;
  strokeWidth: number;
  eye: string;
}

/**
 * Estilo: trazo (contorno y ojos en el color, relleno al 10 %), mixto (igual, con relleno al
 * 35 %) o sólido (relleno pleno sin contorno, ojos oscuros).
 */
export function paint(material: MascotMaterial, color: string): Paint {
  switch (material) {
    case 'trazo':
      return { fill: color, fillOpacity: 0.1, stroke: color, strokeWidth: 5, eye: color };
    case 'mixto':
      // Ojos en el color: los oscuros no llegan a 3:1 sobre un relleno al 35 % en las pieles.
      return { fill: color, fillOpacity: 0.35, stroke: color, strokeWidth: 5, eye: color };
    case 'solido':
      return { fill: color, fillOpacity: 1, stroke: 'none', strokeWidth: 0, eye: EYE_INK };
  }
}

/** Movimiento de cada estado: el nombre de la única animación CSS de la mascota. */
export const MOTION: Record<BotState, string> = {
  idle: 'breathe',
  listening: 'breathe',
  thinking: 'think',
  working: 'work',
  waiting_approval: 'pulse',
  blocked: 'breathe',
  error: 'breathe',
  celebrating: 'hop',
  sleeping: 'sleep',
  patrolling: 'patrol',
};

/** Desfase (s) del reloj de cada bot, para que no respiren ni parpadeen a la vez. */
export function phase(seed: number | undefined): number {
  if (seed === undefined) return 0;
  return (((seed >>> 0) % 997) / 997) * 5;
}

/**
 * Hacia dónde miran los ojos con el puntero a (dx, dy) px del centro: hasta `max` unidades
 * del viewBox, y nada más allá de `radius` px (se apaga en el último cuarto).
 */
export function gazeOffset(dx: number, dy: number, radius = 400, max = 3.5): Pt {
  const d = Math.hypot(dx, dy);
  if (d < 1 || d >= radius) return [0, 0];
  const fade = Math.min(1, (radius - d) / (radius / 4));
  const s = (max * fade) / d;
  return [Math.round(dx * s * 10) / 10, Math.round(dy * s * 10) / 10];
}
