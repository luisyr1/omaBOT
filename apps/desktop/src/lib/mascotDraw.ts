// De la postura (mascotRig.ts) al SVG (#544). Cada fotograma escribe solo lo que se va a notar
// en pantalla: respirando son unos pocos por segundo, y los ojos se redibujan solo al cambiar de
// forma. En WebKitGTK cada escritura repinta, así que lo que no se escribe es lo que se ahorra.

import { EYE_SIZES, SHAPES, SIDE_GAZE, browPath, eyePath, eyeScale, type EyeSize, type Pt } from './mascotArt.ts';
import type { MascotShape } from './mascot';
import type { Pose } from './mascotRig.ts';
import { traitFor, traitParts, traitTop, type TraitPart } from './mascotTraits.ts';

/** Lo que no cambia de un fotograma a otro: forma, tamaño, ojos y rasgo. */
export interface Figure {
  d: string;
  foot: number;
  height: number;
  /** Encogido para que el rasgo quepa en el lienzo. */
  fit: number;
  eye: Pt;
  gap: number;
  eyes: EyeSize;
  single: boolean;
  happy: boolean;
  /** Escala de los ojos según el tamaño en px. */
  k: number;
  parts: TraitPart[];
  /** Con gafas las cejas van por encima de la montura. */
  glasses: boolean;
  shadow: boolean;
  glint: boolean;
  /** Px de pantalla por unidad del dibujo. */
  px: number;
}

/** Un cambio menor que esto (px) no se ve: no merece repintar la ventana. */
const LEAST_PX = 0.2;

/** Por debajo de este lado (px) el rasgo sería una mancha: se quita. */
export const TRAIT_MIN = 26;
/** Lo que va junto a los ojos pide más: antes de esto se confunde con ellos. */
export const FACE_TRAIT_MIN = 36;
/** Y por debajo de este, sobran los detalles. */
export const DETAIL_MIN = 44;

export function figure(look: MascotShape, size: number): Figure {
  const shape = SHAPES[look.kind];
  const trait = traitFor(look.kind, look.accessory);
  const shown = size >= (trait === 'gafas' || trait === 'pajarita' ? FACE_TRAIT_MIN : TRAIT_MIN);
  const k = eyeScale(size);
  const single = look.eyes === 'uno';
  const eye: Pt = look.gaze === 'lado' ? [shape.eye[0] + SIDE_GAZE[0], shape.eye[1] + SIDE_GAZE[1]] : shape.eye;
  const gap = shape.gap * Math.min(k, 1.2);
  const top = shown ? traitTop(trait, look.kind) : 0;
  return {
    d: shape.d,
    foot: shape.foot,
    height: shape.foot - Math.min(...shape.top),
    fit: Math.min(1, (shape.foot + 7) / (shape.foot - top)),
    eye,
    gap,
    eyes: EYE_SIZES[look.eyes],
    single,
    happy: look.eyes === 'contento',
    k,
    parts: shown
      ? traitParts(trait, look.kind, eye, single ? 0 : gap).map((part) =>
          size >= DETAIL_MIN ? part : { ...part, strokes: part.strokes.filter((s) => !s.fine) })
      : [],
    glasses: shown && trait === 'gafas',
    shadow: size >= 40,
    glint: size >= 72,
    px: size / 116,
  };
}

const r3 = (v: number) => Math.round(v * 1000) / 1000;
const r2 = (v: number) => Math.round(v * 100) / 100;
const RAD = Math.PI / 180;

/** Matriz del cuerpo: se estira y se inclina con los pies en su sitio y conserva el volumen. */
export function bodyMatrix(f: Figure, p: Pose): string {
  const sy = (1 + p.stretch) * f.fit;
  const sx = (1 + p.stretch) ** -0.6 * f.fit;
  const skew = (-p.lean / f.height) * f.fit;
  const [c, s] = [Math.cos(p.roll * RAD), Math.sin(p.roll * RAD)];
  const [a, b] = [c * sx, s * sx];
  const [m, d] = [c * skew - s * sy, s * skew + c * sy];
  const e = 50 + p.x - a * 50 - m * f.foot;
  const g = f.foot + p.y - b * 50 - d * f.foot;
  return `matrix(${r3(a)} ${r3(b)} ${r3(m)} ${r3(d)} ${r2(e)} ${r2(g)})`;
}

const mix = (a: number, b: number, t: number) => a + (b - a) * t;
function toward(e: EyeSize, form: EyeSize, t: number): EyeSize {
  if (t <= 0.01) return e;
  // Primero se aplana y luego se curva: a la vez, un ojo alto pasaría por forma de corazón.
  return { w: mix(e.w, form.w, t), h: mix(e.h, form.h, unit(t * 1.7)), bend: mix(e.bend, form.bend, unit((t - 0.5) * 2)) };
}
const unit = (v: number) => Math.max(0, Math.min(1, v));

export interface EyesDrawing {
  /** Los ojos, en un solo path. */
  eyes: string;
  glint: string;
  /** Las cejas, o cadena vacía si no se ven. */
  brows: string;
}

/** Ojos y cejas de una postura. */
export function drawEyes(f: Figure, p: Pose): EyesDrawing {
  let form = f.eyes;
  let lid = unit(p.lid);
  if (f.happy) {
    // Los ojos en arco no tienen párpado: se abren con la sorpresa y se aplanan con el sueño.
    form = toward(form, EYE_SIZES.pastillas, unit(p.wide * 4));
    form = toward(form, EYE_SIZES.rendija, unit(lid * 1.8));
    lid = 0;
  }
  form = toward(form, EYE_SIZES.redondos, unit(p.round));
  form = toward(form, EYE_SIZES.puntos, unit(p.dizzy));
  form = toward(form, EYE_SIZES.contento, unit(p.joy));
  form = toward(form, EYE_SIZES.cerrados, unit(p.shut));
  // Un solo ojo cerrado en arco parecería una boca: casi recto y más ancho.
  if (f.single) form = { ...form, bend: form.bend * (1 - 0.7 * unit(p.shut)) };
  const arc = Math.max(p.joy, p.shut);
  const big = (f.single && (arc > 0.01 || p.round > 0.01) ? mix(1, 1.35, unit(Math.max(arc, p.round))) : 1) * f.k;
  const wide = Math.max(-0.3, p.wide);
  const open = 1 - unit(p.blink) * 0.96;
  const h = (form.h * (1 + wide * 0.5) + (form.h < 8 ? unit(wide) * 14 * (1 - unit(arc)) : 0)) * open * big;
  const w = form.w * (1 + wide * 0.35) * big;
  // La cara gira con la mirada: el ojo del lado al que mira se estrecha.
  const turn = Math.max(-1, Math.min(1, (p.ex + p.lean * 0.12) / 6));
  let eyes = '';
  let glint = '';
  let brows = '';
  for (const side of f.single ? [0] : [-1, 1]) {
    const near = 1 - 0.22 * Math.max(0, side * turn);
    let cx = f.eye[0] + side * f.gap * (1 - 0.12 * Math.abs(turn));
    let cy = f.eye[1];
    if (p.dizzy > 0) {
      const a = p.spin + (side > 0 ? 2.4 : 0);
      cx += Math.cos(a) * 4.2 * p.dizzy;
      cy += Math.sin(a) * 4.2 * p.dizzy * (side || 1);
    }
    const own = unit(lid + p.squint * side * 0.5 + (p.squint > 0 ? p.squint * 0.5 : 0)) * (1 - unit(arc) * 0.9);
    eyes += eyePath(cx, cy, { w: w * near, h, bend: form.bend * big, lid: own, slope: p.tilt * -(side || 0) * -1 }, 2.6 * f.k);
    if (f.glint && h > 8 && own < 0.3 && arc < 0.3) {
      const r = Math.min(1.7, w * 0.19);
      const [gx, gy] = [cx + w * near * 0.14 - turn * 0.5, cy - h * 0.24 + own * h * 0.5];
      glint += `M${r2(gx - r)} ${r2(gy)}a${r2(r)} ${r2(r)} 0 1 1 ${r2(r * 2)} 0a${r2(r)} ${r2(r)} 0 1 1 ${r2(-r * 2)} 0Z`;
    }
    // Con un solo ojo, el párpado caído lleva siempre su ceja: sin ella parecería una boca.
    // Sobre ojos contentos sobran: se leerían como pena.
    const seen = (f.single ? Math.max(p.brow, unit(lid * 5), unit(p.shut)) : p.brow) * (1 - unit(p.joy));
    if (seen > 0.15) {
      const lift = f.glasses ? 15.5 : 6 * f.k + Math.max(form.h, 9) * f.k * 0.5;
      const odd = p.browOdd * (side || 1);
      const y = cy - lift + p.browY - Math.max(0, odd) * 3.2 + Math.max(0, -odd) * 0.8 + (1 - unit(seen)) * 3;
      brows += browPath(cx, y, side || 1, p.browTilt * (side ? 1 : 0.5) - Math.max(0, odd) * 0.35, f.k * unit(seen) * (side ? 1 : 1.3));
    }
  }
  return { eyes, glint, brows };
}

export interface Canvas {
  body: Element;
  face: Element;
  eyes: Element;
  brows: Element;
  glint?: Element;
  shadow?: Element;
  parts: (Element | undefined)[];
}

/** Escribe posturas en el SVG de una mascota y recuerda lo ya escrito. */
export class Painter {
  private was = new Map<string, string>();
  private eyesKey = '';
  /** Últimos valores escritos de cada parte, para saber si se han movido lo bastante. */
  private at = new Map<string, number[]>();

  private canvas: Canvas;
  private f: Figure;

  constructor(canvas: Canvas, f: Figure) {
    this.canvas = canvas;
    this.f = f;
  }

  private put(key: string, el: Element | undefined, name: string, value: string) {
    if (!el || this.was.get(key) === value) return;
    this.was.set(key, value);
    el.setAttribute(name, value);
  }

  /** ¿Se ha movido `key` lo suficiente para verse? `now`, en unidades del dibujo. */
  private moved(key: string, now: number[]) {
    const was = this.at.get(key);
    if (was && now.every((v, i) => Math.abs(v - was[i]) * this.f.px < LEAST_PX)) return false;
    this.at.set(key, now);
    return true;
  }

  paint(p: Pose) {
    const { canvas: c, f } = this;
    if (this.moved('body', [p.stretch * f.height, p.lean, p.x, p.y, p.roll * RAD * f.height])) {
      this.put('body', c.body, 'transform', bodyMatrix(f, p));
    }
    // La cara se adelanta un poco a donde se inclina el cuerpo.
    const [fx, fy] = [p.ex + p.lean * 0.1, p.ey];
    if (this.moved('face', [fx, fy])) this.put('face', c.face, 'transform', `translate(${r2(fx)} ${r2(fy)})`);
    // Sombra de contacto: al saltar encoge y se aclara.
    const up = unit(-p.y / 34);
    if (c.shadow && this.moved('shadow', [p.x, p.stretch * 9, up * 30])) {
      const w = (1 + p.stretch) ** -0.6 * (1 - up * 0.45) * f.fit;
      this.put('shadow', c.shadow, 'transform', `translate(${r2(50 + p.x)} ${f.foot + 2.5}) scale(${r3(w)} ${r3(1 - up * 0.4)})`);
      this.put('shade', c.shadow, 'opacity', String(r2(1 - up * 0.65)));
    }
    f.parts.forEach((part, i) => {
      const angle = p.sway * part.sway - Math.min(0, p.perk) * part.droop - Math.max(0, p.perk) * part.droop * 0.12;
      if (!this.moved('part' + i, [angle * RAD * 22, part.face ? fx * 0.45 : 0, part.face ? p.slip * 4.5 + fy * 0.3 : 0])) return;
      const [x, y] = part.pivot;
      const slide = part.face ? `translate(${r2(fx * 0.45)} ${r2(fy * 0.3 + p.slip * 4.5)}) ` : '';
      this.put('part' + i, c.parts[i], 'transform', `${slide}rotate(${r2(angle)} ${r2(x)} ${r2(y)})`);
    });
    // Los ojos solo se recalculan si cambia algo que se note.
    const key = [p.lid, p.tilt, p.squint, p.wide, p.round, p.joy, p.shut, p.brow, p.browTilt, p.blink, p.dizzy]
      .map((v) => Math.round(v * 40))
      .concat(Math.round((p.ex + p.lean * 0.12) * 4), Math.round(p.browY * 6), Math.round(p.browOdd * 20), p.dizzy > 0 ? Math.round(p.spin * 20) : 0)
      .join();
    if (key === this.eyesKey) return;
    this.eyesKey = key;
    const eyes = drawEyes(f, p);
    this.put('eyes', c.eyes, 'd', eyes.eyes);
    this.put('glint', c.glint, 'd', eyes.glint);
    this.put('brows', c.brows, 'd', eyes.brows);
  }
}
