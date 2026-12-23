// Dibujo de las mascotas (#544): formas, ojos, cejas, estilo y expresión por estado.
//
// Todo es geometría pura sobre un viewBox de 100×100 (sin filtros ni imágenes), para que se
// pueda probar sin DOM. El rasgo de cada una está en mascotTraits.ts; la postura, en
// mascotRig.ts; y mascotDraw.ts lo lleva todo al SVG de Mascot.svelte.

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
  /** Suelo: donde apoya. */
  foot: number;
  /** Altura del contorno por arriba en x = 20, 26… 80: ahí nace el rasgo. */
  top: readonly number[];
}

/** Altura del contorno por arriba en `x`. */
export function topAt(shape: ShapeDef, x: number): number {
  const i = Math.max(0, Math.min(9.999, (x - 20) / 6));
  const a = Math.floor(i);
  return shape.top[a] + (shape.top[a + 1] - shape.top[a]) * (i - a);
}

/** Las 16 formas, cada una con el centro de sus ojos. */
export const SHAPES: Record<MascotKind, ShapeDef> = {
  circulo: { d: 'M12 52A38 38 0 1 1 88 52A38 38 0 1 1 12 52Z', eye: [50, 48], gap: 10, foot: 90, top: [28, 22, 18, 16, 14, 14, 14, 16, 18, 22, 28] },
  cuadrado: { d: roundedPolygon(square(36), 18), eye: [50, 48], gap: 10, foot: 86, top: [17, 14, 14, 14, 14, 14, 14, 14, 14, 14, 17] },
  pastilla: { d: 'M36 24H64A27 27 0 0 1 64 78H36A27 27 0 0 1 36 24Z', eye: [50, 50], gap: 10, foot: 78, top: [29, 26, 24, 24, 24, 24, 24, 24, 24, 26, 29] },
  gota: { d: 'M50 8C50 8 17 44 17 63A33 33 0 0 0 83 63C83 44 50 8 50 8Z', eye: [50, 64], gap: 10, foot: 96, top: [50, 39, 30, 22, 14, 8, 14, 22, 30, 39, 50] },
  rombo: { d: roundedPolygon(regular(4, 44), 9), eye: [50, 51], gap: 9, foot: 91, top: [35, 29, 23, 17, 12, 9, 12, 17, 23, 29, 35] },
  triangulo: { d: roundedPolygon(regular(3, 50, 0, 50, 60), 12), eye: [50, 66], gap: 9, foot: 85, top: [61, 51, 40, 30, 19, 15, 19, 30, 40, 51, 61] },
  hexagono: { d: roundedPolygon(regular(6, 42), 8), eye: [50, 50], gap: 10, foot: 90, top: [25, 22, 18, 15, 11, 10, 11, 15, 18, 22, 25] },
  // Ancha y de base recta, con lóbulos desiguales y el alto a un lado: en pisos y con cúspide,
  // al aplastarse no parecería una nube.
  nube: {
    d: 'M18.5 80A14.5 14.5 0 1 1 20.7 51.2A20.5 20.5 0 0 1 60 40.2A16 16 0 0 1 81.9 53A13.5 13.5 0 1 1 82.5 80Z',
    eye: [48, 60],
    gap: 10,
    foot: 80, top: [45, 33, 29, 27, 27, 29, 33, 39, 39, 41, 46],
  },
  estrella: { d: roundedPolygon(star(4, 46, 22), 7), eye: [50, 50], gap: 8, foot: 93, top: [42, 38, 35, 26, 15, 7, 15, 26, 35, 38, 42] },
  flor: { d: flower(5, 24, 17), eye: [50, 53], gap: 9, foot: 92, top: [26, 26, 29, 11, 7, 6, 7, 11, 29, 26, 26] },
  alubia: {
    d: 'M30 20C48 12 62 25 72 20C88 13 95 40 88 58C80 84 52 88 34 84C14 80 7 58 14 40C17 30 22 24 30 20Z',
    eye: [50, 50],
    gap: 10,
    foot: 85, top: [27, 22, 19, 18, 17, 18, 19, 21, 21, 19, 19],
  },
  arco: { d: 'M16 84V50A34 34 0 0 1 84 50V84Q84 88 80 88H20Q16 88 16 84Z', eye: [50, 56], gap: 10, foot: 88, top: [33, 25, 21, 18, 16, 16, 16, 18, 21, 25, 33] },
  escudo: { d: 'M50 10L82 19Q86 20 86 24V48C86 70 68 84 50 92C32 84 14 70 14 48V24Q14 20 18 19Z', eye: [50, 45], gap: 10, foot: 92, top: [18, 17, 15, 13, 12, 10, 12, 13, 15, 17, 18] },
  octogono: { d: roundedPolygon(regular(8, 42, 22.5), 6), eye: [50, 50], gap: 10, foot: 89, top: [25, 19, 13, 11, 11, 11, 11, 11, 13, 19, 25] },
  hoja: { d: 'M18 84C13 50 32 18 86 13C90 60 66 89 18 84Z', eye: [54, 51], gap: 9, foot: 85, top: [54, 42, 35, 29, 25, 22, 19, 17, 16, 15, 14] },
  baldosa: { d: roundedPolygon(rotate(square(32), 14), 16), eye: [50, 50], gap: 10, foot: 86, top: [36, 19, 15, 14, 15, 17, 18, 20, 21, 23, 25] },
};

/** Desplazamiento de los ojos con la mirada «de lado» (arriba a la derecha). */
export const SIDE_GAZE: Pt = [5, -4];

/** Expresiones a las que pueden pasar unos ojos. */
export type EyeForm = MascotEyes | 'cerrados' | 'redondos';

/** Escala de los ojos según el tamaño en px: a 16 px se agrandan para seguir leyéndose. */
export function eyeScale(size: number): number {
  if (size <= 16) return 1.45;
  if (size <= 20) return 1.3;
  if (size <= 24) return 1.15;
  return 1;
}

/** Medidas de un ojo: ancho, alto y arco (+ contento, − cerrado). */
export interface EyeSize {
  w: number;
  h: number;
  bend: number;
}

export const EYE_SIZES: Record<EyeForm, EyeSize> = {
  pastillas: { w: 7.2, h: 15, bend: 0 },
  puntos: { w: 9, h: 9, bend: 0 },
  redondos: { w: 11, h: 13.5, bend: 0 },
  rendija: { w: 10.5, h: 4.4, bend: 0 },
  uno: { w: 11, h: 17, bend: 0 },
  contento: { w: 10, h: 3.4, bend: 5.5 },
  cerrados: { w: 10, h: 3, bend: -3.4 },
};

/** Cómo está un ojo ahora mismo. */
export interface EyeLook extends EyeSize {
  /** Párpado de arriba: fracción tapada, de 0 a 1. */
  lid: number;
  /** Caída del párpado hacia la derecha (unidades por unidad). */
  slope: number;
}

const COS = Array.from({ length: 11 }, (_, i) => -Math.cos((i * Math.PI) / 10));
const f2 = (n: number) => String(Math.round(n * 100) / 100);

/**
 * Contorno de un ojo centrado en (cx, cy): una pastilla que se curva en arco y a la que el
 * párpado corta por arriba. Cambia de una expresión a otra sin saltos, y nunca desaparece del
 * todo: cerrado queda una línea.
 */
export function eyePath(cx: number, cy: number, e: EyeLook, least = 2.4): string {
  const hw = e.w / 2;
  const hh = Math.max(e.h, least) / 2;
  const r = Math.min(hw, hh);
  const cut = -hh + e.lid * hh * 2;
  let over = '';
  let under = '';
  for (const c of COS) {
    const x = c * hw;
    const past = Math.max(0, Math.abs(x) - (hw - r));
    const half = hh - r + Math.sqrt(Math.max(0, r * r - past * past));
    const mid = e.bend * ((x / hw) ** 2 - 0.5);
    const low = mid + half;
    // El párpado baja en línea recta, pero deja siempre una rendija.
    const top = Math.max(mid - half, Math.min(low - Math.min(least, half * 2), mid + cut + e.slope * x));
    over += `${over ? 'L' : 'M'}${f2(cx + x)} ${f2(cy + top)}`;
    under = `L${f2(cx + x)} ${f2(cy + low)}${under}`;
  }
  return over + under + 'Z';
}

/** Una ceja sobre (cx, cy): trazo corto. `frown` inclina hacia el centro (`side` −1 o 1). */
export function browPath(cx: number, cy: number, side: number, frown: number, k = 1): string {
  const half = 4.8 * k;
  const drop = 2.4 * k * frown * side;
  return `M${f2(cx - half)} ${f2(cy + drop)}Q${f2(cx)} ${f2(cy - 0.9 * k)} ${f2(cx + half)} ${f2(cy - drop)}`;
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

/** Movimiento de cada estado: la clase que lleva la mascota, para estilos y pruebas. */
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
