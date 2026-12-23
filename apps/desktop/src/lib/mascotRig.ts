// El cuerpo de las mascotas (#544): su peso, sus gestos y su reacción a la persona.
//
// Física pura, sin DOM: cada parte (cuerpo, ojos, cejas, rasgo) persigue su postura con un
// muelle propio. Un estado, un gesto o la mano de la persona solo cambian a dónde quiere ir
// cada parte, así que cualquier cambio sale encadenado y sin saltos. El reloj lo pone anim.ts
// y el dibujo, mascotDraw.ts.
//
// Unidades: las del lienzo de 100×100 (mascotArt.ts), segundos y grados. `y` crece hacia abajo.

import type { BotState } from './types';

/** Lo que se mueve, con la fuerza (rad/s) y el freno (1 = sin rebote) de su muelle. */
const SPRINGS = {
  /** Inclinación: cuánto se va la cabeza hacia un lado con los pies quietos. */
  lean: [15, 0.36],
  /** Estirado (+) o aplastado (−), en fracción de la altura. */
  stretch: [18, 0.36],
  /** Pies: desplazamiento desde su sitio. En el aire manda la gravedad. */
  x: [19, 0.62],
  y: [22, 0.8],
  /** Giro sobre los pies. */
  roll: [12, 0.5],
  /** Ojos, a saltos como los de verdad. */
  ex: [34, 0.85],
  ey: [34, 0.85],
  /** Párpado de arriba: 0 abierto, 1 cerrado. Con `tilt`, la línea cae hacia fuera (−) o dentro (+). */
  lid: [20, 0.95],
  tilt: [16, 0.9],
  /** Diferencia entre los dos párpados (+: el derecho más cerrado). */
  squint: [18, 0.9],
  /** Ojos más grandes (+), por sorpresa o atención. */
  wide: [22, 0.55],
  /** Paso a ojos redondos (atenta a tu respuesta). */
  round: [20, 0.8],
  /** Paso a ojos en arco (contenta) o cerrados (dormida). */
  joy: [22, 0.9],
  shut: [13, 1],
  /** Cejas: si se ven, altura, ceño (+) o pena (−) y cuál sube. */
  brow: [18, 0.95],
  browY: [18, 0.5],
  browTilt: [18, 0.7],
  browOdd: [15, 0.6],
  /** Rasgo: balanceo y ánimo (+ tieso, − caído). */
  sway: [13, 0.2],
  perk: [13, 0.35],
  /** Gafas resbaladas por la cara. */
  slip: [9, 0.7],
} as const satisfies Record<string, readonly [number, number]>;

export type Channel = keyof typeof SPRINGS;
export type Pose = Record<Channel, number> & {
  /** Parpadeo: 0 abierto, 1 cerrado. No lleva muelle: es demasiado rápido. */
  blink: number;
  /** Mareo: 0 a 1; los ojos giran cada uno por su lado con `spin`. */
  dizzy: number;
  spin: number;
};

const CHANNELS = Object.keys(SPRINGS) as Channel[];
const ZERO = Object.fromEntries(CHANNELS.map((c) => [c, 0])) as Record<Channel, number>;

/** Carácter de cada bot: sale de su semilla y no cambia. */
export interface Temper {
  name: 'tranquila' | 'curiosa' | 'inquieta' | 'seca';
  /** Ritmo al respirar y entre gestos (1 = normal). */
  pace: number;
  /** Tamaño de los gestos. */
  vigor: number;
  /** Párpado en reposo. */
  lid: number;
  gestures: readonly Gesture[];
}

export type Gesture = 'mirar' | 'estirarse' | 'suspirar' | 'ladear' | 'saltito' | 'sacudirse' | 'reojo' | 'rasgo';

const TEMPERS: readonly Temper[] = [
  { name: 'tranquila', pace: 0.85, vigor: 0.85, lid: 0.12, gestures: ['suspirar', 'estirarse', 'mirar', 'ladear', 'rasgo'] },
  { name: 'curiosa', pace: 1, vigor: 1, lid: 0, gestures: ['ladear', 'mirar', 'rasgo', 'ladear', 'saltito', 'estirarse'] },
  { name: 'inquieta', pace: 1.3, vigor: 1.15, lid: 0, gestures: ['saltito', 'sacudirse', 'mirar', 'rasgo', 'mirar', 'reojo'] },
  { name: 'seca', pace: 0.9, vigor: 0.8, lid: 0.27, gestures: ['reojo', 'suspirar', 'mirar', 'reojo', 'sacudirse', 'rasgo'] },
];

export function temperOf(seed?: number): Temper {
  if (seed === undefined) return TEMPERS[1];
  // Mezcla los bits: semillas seguidas no deben dar caracteres seguidos.
  return TEMPERS[(Math.imul(seed ^ 0x9e37, 0x9e3779b1) >>> 27) % TEMPERS.length];
}

/** Azar propio y repetible (mulberry32): dos bots nunca van a la vez, y las pruebas sí. */
function randomFrom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Postura de cada estado en quieto: la que se ve sin movimiento y de la que parte todo. */
export function restPose(state: BotState, temper: Temper = TEMPERS[1]): Pose {
  const p: Pose = { ...ZERO, blink: 0, dizzy: 0, spin: 0 };
  switch (state) {
    case 'idle':
      p.lid = temper.lid;
      break;
    case 'listening':
      Object.assign(p, { roll: 4, lean: 3, stretch: 0.04, wide: 0.14, brow: 1, browY: -1.5, perk: 1 });
      break;
    case 'thinking':
      Object.assign(p, { roll: -4, ex: 3.4, ey: -4.2, lid: 0.08, brow: 1, browOdd: 1, perk: 0.2 });
      break;
    case 'working':
      Object.assign(p, { lean: 3, stretch: -0.035, ey: 2.6, lid: 0.32, tilt: 0.16, slip: 0.35 });
      break;
    case 'waiting_approval':
      Object.assign(p, { stretch: 0.07, round: 1, brow: 1, browY: -1.5, browTilt: -0.55, perk: 1 });
      break;
    case 'blocked':
      Object.assign(p, { stretch: -0.07, roll: -2, ex: 3.2, ey: 0.6, lid: 0.5, brow: 1, browY: 2.4, browTilt: 0.12, perk: -0.6, slip: 1 });
      break;
    case 'error':
      Object.assign(p, { stretch: -0.05, roll: 6, lid: 0.18, tilt: 0.3, squint: 0.3, brow: 1, browTilt: 1, perk: -1, slip: 0.8 });
      break;
    case 'celebrating':
      Object.assign(p, { stretch: 0.05, joy: 1, perk: 1 });
      break;
    case 'sleeping':
      Object.assign(p, { stretch: -0.13, lean: 2.5, shut: 1, ey: 2.2, perk: -1, slip: 1.2 });
      break;
    case 'patrolling':
      Object.assign(p, { ex: 2.6, lid: 0.2, perk: 0.5 });
      break;
  }
  return p;
}

const GRAVITY = 720;
/** Altura del cuerpo de referencia para repartir un tirón entre estirarse e irse detrás. */
const BODY = 76;
const TAU = Math.PI * 2;
const clamp = (n: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, n));
/** Goma: cuanto más se tira, más cuesta. Nunca pasa de `max`. */
export const rubber = (d: number, max: number) => (d * max) / (max + Math.abs(d));
/** Sube de 0 a 1 entre `a` y `b` y baja a 0 entre `c` y `d`. */
const bump = (t: number, a: number, b: number, c: number, d: number) =>
  clamp(Math.min((t - a) / (b - a), (d - t) / (d - c)), 0, 1);

/** Sin que nadie la mire ni pase nada, a este tiempo (s) empieza a dar cabezadas. */
export const BORED_S = 80;
/** Lo que dura el mareo (s). */
export const DIZZY_S = 2.8;

export class MascotRig {
  readonly temper: Temper;
  /** Quieta: no hace nada por su cuenta, solo responde. */
  quiet: boolean;
  pose: Pose;
  private v: Record<Channel, number> = { ...ZERO };
  private to: Pose;
  private random: () => number;
  private state: BotState;
  /** Reloj propio (s) y momento en que empezó el estado. */
  private t = 0;
  private since = -9;
  private last: number | undefined;
  /** Desfase para que dos mascotas no respiren a la vez. */
  private shift: number;

  private gesture: Gesture | undefined;
  private gestureAt = 0;
  /** El gesto acaba de empezar: aún no ha dado su golpe. */
  private fresh = false;
  private nextGesture: number;
  private nextBlink: number;
  private blinkAt = -9;
  private nextLook = 0;
  private look: [number, number] = [0, 0];
  private side: 1 | -1 = 1;
  /** Siguiente golpe del compás de cada estado. */
  private nextBeat = 0;
  private beat = 0;
  private flying = false;
  private crouchUntil = -1;
  private leap = 0;

  // Lo que hace la persona.
  private pointer: [number, number] | undefined;
  private pointerAt = 0;
  private hovered = false;
  private pressed = false;
  private held: [number, number] | undefined;
  private pokes: number[] = [];
  private annoyedUntil = -1;
  private dizzyUntil = -1;
  private startledUntil = -1;
  private pleasedUntil = -1;
  private turns: number[] = [];
  private heading = 0;
  private lastX = 0;
  private touchedAt = -9;
  private attendedAt = 0;

  constructor(seed?: number, state: BotState = 'idle', quiet = false) {
    this.quiet = quiet;
    this.random = randomFrom((seed ?? 0) ^ 0x5bd1e995);
    this.temper = temperOf(seed);
    this.state = state;
    this.pose = restPose(state, this.temper);
    this.to = { ...this.pose };
    this.shift = this.random() * 10;
    this.side = this.random() < 0.5 ? -1 : 1;
    this.nextGesture = 2 + this.random() * 7;
    this.nextBlink = 0.8 + this.random() * 4;
  }

  /** Entre `a` y `b`, según su azar. */
  private between(a: number, b: number) {
    return a + this.random() * (b - a);
  }

  /** ¿Merece más fotogramas? Mientras la persona la toca y hasta que se asienta. */
  get lively() {
    return this.pressed || !!this.held || this.flying || this.t - this.touchedAt < 0.9;
  }

  /** Quieta del todo en su postura: una mascota repetida puede soltar el reloj. */
  get settled() {
    if (!this.quiet || this.hovered || this.lively || this.t < this.dizzyUntil || this.t < this.annoyedUntil) return false;
    if (this.t - this.since < 0.5 || this.t < this.startledUntil) return false;
    return CHANNELS.every((c) => Math.abs(this.v[c]) < 0.5 && Math.abs(this.pose[c] - this.to[c]) < 0.05);
  }

  /** La deja en la postura del estado, sin movimiento. */
  snap() {
    this.pose = restPose(this.state, this.temper);
    this.to = { ...this.pose };
    this.v = { ...ZERO };
    this.flying = false;
    this.crouchUntil = -1;
    this.gesture = undefined;
    this.last = undefined;
    this.pressed = this.hovered = false;
    this.held = this.pointer = undefined;
    this.dizzyUntil = this.annoyedUntil = this.startledUntil = this.pleasedUntil = this.touchedAt = this.blinkAt = -9;
  }

  /** Suelta el reloj sin perder la postura: al volver no recupera el tiempo parado. */
  pause() {
    this.last = undefined;
  }

  /** Cambia de estado. Devuelve si de verdad ha cambiado. */
  setState(state: BotState): boolean {
    if (state === this.state) return false;
    const from = this.state;
    this.state = state;
    this.since = this.t;
    this.attendedAt = this.t;
    this.gesture = undefined;
    this.nextGesture = this.t + this.between(4, 9);
    this.beat = 0;
    this.to = restPose(state, this.temper);
    this.nextLook = this.t;
    this.nextBeat = this.t + 0.7;
    // Un parpadeo tapa el cambio de mirada, como en las personas.
    if (state !== 'sleeping' && from !== 'sleeping') this.blinkAt = this.t;
    switch (state) {
      case 'listening':
        this.v.stretch += 1.1;
        break;
      case 'waiting_approval':
      case 'celebrating':
        this.jump(state === 'celebrating' ? 15 : 8);
        break;
      case 'error':
        // Un calambre: el cuerpo se va de golpe y el rasgo lo sigue tarde.
        this.v.lean -= 210 * this.side;
        this.v.stretch -= 2.2;
        break;
      case 'blocked':
        this.v.stretch -= 1.2;
        break;
      case 'working':
        this.v.stretch -= 1;
        break;
    }
    if (from === 'sleeping') {
      this.v.stretch += 2.4;
      this.startledUntil = this.t + 0.6;
    }
    return true;
  }

  // ── Lo que hace la persona ──

  /** Mirada hacia el puntero (unidades del lienzo), o `undefined` si no hay. */
  gaze(x: number, y: number) {
    const near = x !== 0 || y !== 0;
    if (near && this.drowsy) this.startle();
    if (near) this.attendedAt = this.pointerAt = this.t;
    this.pointer = near ? [x, y] : undefined;
  }

  hover(on: boolean) {
    if (on === this.hovered) return;
    this.hovered = on;
    this.attendedAt = this.t;
    this.touchedAt = this.t;
    if (!on) return;
    if (this.state !== 'sleeping') {
      this.v.stretch += 1.3;
      this.v.perk += 6;
    }
    this.startledUntil = this.t + 0.45;
  }

  press(on: boolean) {
    if (on === this.pressed) return;
    this.pressed = on;
    this.touchedAt = this.attendedAt = this.t;
    if (!on) return;
    this.gesture = undefined;
    this.v.stretch -= 2.6;
    this.v.sway += this.between(-160, 160);
    this.pokes = [...this.pokes.filter((at) => this.t - at < 2.4), this.t];
    // A la cuarta seguida, ya no tiene gracia.
    if (this.pokes.length >= 4) this.annoyedUntil = this.t + 2.6;
  }

  /** La lleva cogida: distancia (unidades del lienzo) desde donde se cogió; sin valor, suelta. */
  drag(offset: [number, number] | undefined) {
    this.touchedAt = this.attendedAt = this.t;
    if (offset) {
      this.turn(offset[0], 9);
      this.gesture = undefined;
      this.crouchUntil = -1;
      this.flying = false;
    } else if (this.held) {
      if (this.pose.y < -2) this.flying = true;
      this.v.y = Math.min(this.v.y, 0);
      this.startledUntil = this.t + 0.5;
    }
    this.held = offset;
  }

  /** Cuenta los cambios de sentido: varios seguidos la marean. */
  private turn(x: number, least: number) {
    const d = x - this.lastX;
    if (Math.abs(d) < least) return;
    this.lastX = x;
    const heading = Math.sign(d);
    if (heading === this.heading) return;
    this.heading = heading;
    this.turns = [...this.turns.filter((at) => this.t - at < 1.3), this.t];
    if (this.turns.length < 6) return;
    this.turns = [];
    this.dizzyUntil = this.t + DIZZY_S;
  }

  get dizzy() {
    return this.t < this.dizzyUntil;
  }

  /** Aburrida: nadie la mira y no tiene nada que hacer. No es el estado «durmiendo». */
  get drowsy() {
    return this.state === 'idle' && !this.quiet && this.t - this.attendedAt > BORED_S;
  }

  /** Un respingo. */
  startle() {
    this.attendedAt = this.touchedAt = this.t;
    this.startledUntil = this.t + 0.8;
    this.jump(5);
  }

  /** Ha cambiado de aspecto: se encoge y brota ya con el nuevo. */
  pop() {
    this.v.stretch -= 3.4;
    this.v.sway += 130 * this.side;
    this.blinkAt = this.touchedAt = this.attendedAt = this.t;
  }

  /** Una caricia sin puntero (teclado): se encoge de gusto. */
  pat() {
    this.press(true);
    this.pressed = false;
    this.pleasedUntil = this.t + 0.6;
  }

  /** Salta `height` unidades: primero se agacha. */
  jump(height: number) {
    if (this.flying || this.crouchUntil > this.t || this.held) return;
    this.crouchUntil = this.t + 0.15;
    this.leap = Math.sqrt(2 * GRAVITY * height);
  }

  // ── El paso del tiempo ──

  /** Avanza hasta `now` (s, creciente). */
  step(now: number) {
    const dt = this.last === undefined ? 0 : clamp(now - this.last, 0, 0.1);
    this.last = now;
    if (!dt) return;
    this.t += dt;
    Object.assign(this.to, restPose(this.state, this.temper));
    if (!this.quiet) {
      if (this.drowsy) this.nod();
      else this.live();
    }
    this.attend();
    this.move(dt);
  }

  /** Lo que hace por su cuenta en cada estado. */
  private live() {
    const { to, temper } = this;
    const age = this.t - this.since;
    const clock = this.t + this.shift;
    // Respira con los pies en el suelo: coge aire despacio y lo suelta un poco más rápido.
    const breath = (period: number, size: number) => {
      const u = ((clock * temper.pace) / period) % 1;
      to.stretch += size * (u < 0.55 ? Math.sin((u / 0.55 - 0.5) * Math.PI) : Math.cos(((u - 0.55) / 0.45) * Math.PI));
    };
    switch (this.state) {
      case 'idle':
        breath(4.4, 0.017);
        to.lean += Math.sin(clock * 0.43) * 1.1;
        this.glance(1.2, 4.6, 3.2, 1.8);
        this.fidget();
        break;
      case 'listening':
        breath(3.6, 0.012);
        // Asiente de vez en cuando y cambia el lado de la cabeza.
        if (this.onBeat(1.5, 3.2)) {
          if (this.beat % 3 === 0) this.side = -this.side as 1 | -1;
          this.v.stretch -= 1.15;
          to.ey += 1;
        }
        to.roll *= this.side;
        to.lean *= this.side;
        break;
      case 'thinking': {
        breath(4.8, 0.012);
        // Mira arriba a un lado, sostiene, y lo piensa mejor hacia el otro.
        if (this.onBeat(1.7, 3.1)) {
          this.side = -this.side as 1 | -1;
          this.blinkAt = this.t;
        }
        const doubt = Math.sin(clock * 1.9);
        to.ex *= this.side;
        to.roll *= -this.side;
        to.browOdd *= this.side;
        to.lean += this.side * 2 + doubt;
        to.ey += doubt * 0.5;
        to.sway += Math.sin(clock * 2.6) * 7;
        // Cada tanto entorna los ojos: casi lo tiene.
        if (this.beat % 3 === 2) {
          to.lid += 0.32;
          to.squint += 0.12 * this.side;
        }
        break;
      }
      case 'working': {
        // Lee a saltos de izquierda a derecha y vuelve; el cuerpo lleva el compás.
        const line = (clock * 0.72 * temper.pace) % 1;
        const paused = this.beat % 11 >= 9;
        to.ex = paused ? 0 : line < 0.86 ? -3.2 + Math.floor(line / 0.172) * 1.6 : -3.2;
        if (this.onBeat(0.3, 0.38)) {
          if (!paused) this.v.stretch -= this.beat % 2 ? 0.62 : 0.4;
          if (!paused) this.v.lean += this.beat % 2 ? 9 : -9;
        }
        if (paused) {
          // Levanta la vista un momento, comprueba y sigue.
          to.ey = -1;
          to.lid = 0.08;
          to.stretch += 0.04;
          to.brow = 1;
          to.browOdd = this.side;
        }
        break;
      }
      case 'waiting_approval': {
        breath(3, 0.012);
        // «Ejem»: un saltito, mira a un lado como si nada, y vuelve a mirarte.
        if (this.onBeat(2.9, 4.2)) this.jump(this.beat % 2 ? 9 : 5);
        const u = this.nextBeat - this.t;
        if (this.beat && u > 0.9 && u < 1.7) {
          to.ex = 3.4 * (this.beat % 2 ? 1 : -1);
          to.browOdd = 0.8;
        }
        to.roll += Math.sin(clock * 1.7) * 1.6;
        break;
      }
      case 'blocked': {
        breath(5.4, 0.02);
        if (this.onBeat(3.6, 6)) {
          this.v.stretch -= 0.5;
          if (this.beat % 2) this.side = -this.side as 1 | -1;
        }
        to.ex *= this.side;
        to.roll *= this.side;
        // Pone los ojos en blanco: un arco lento por arriba.
        const u = this.nextBeat - this.t;
        if (this.beat % 2 === 0 && this.beat && u > 0.4 && u < 1.7) {
          const a = ((1.7 - u) / 1.3) * Math.PI;
          to.ex = Math.cos(a) * 3.6 * this.side;
          to.ey = -Math.sin(a) * 4.4;
          to.lid = 0.22;
        }
        break;
      }
      case 'error':
        breath(3.8, 0.016);
        if (this.onBeat(2.4, 4.4)) {
          // Tic: un calambre corto y un ojo que no obedece.
          this.v.lean += this.between(-95, 95);
          this.v.stretch -= 0.9;
          this.v.squint += 5;
          this.v.perk += 5;
        }
        break;
      case 'celebrating': {
        // Dos saltos, un meneo y un respiro: contento, no un bucle.
        const u = age % 3.6;
        if (u < 1.5 && this.onBeat(0.62, 0.66)) {
          this.jump(12 * temper.vigor);
          this.side = -this.side as 1 | -1;
        }
        if (u < 1.5) to.roll += 7 * this.side;
        else if (u < 2.5) to.lean += Math.sin((u - 1.5) * 15) * 6;
        else {
          to.stretch += 0.05;
          to.roll += 3 * this.side;
        }
        break;
      }
      case 'sleeping': {
        const u = ((clock * temper.pace) / 6.4) % 1;
        // Coge aire hondo y lo suelta despacio.
        const air = u < 0.38 ? 0.5 - 0.5 * Math.cos((u / 0.38) * Math.PI) : 0.5 + 0.5 * Math.cos(((u - 0.38) / 0.62) * Math.PI);
        to.stretch += air * 0.075;
        to.perk += air * 0.25;
        to.lean += air * -1.2;
        if (this.onBeat(8, 15)) this.v.sway += this.between(-90, 90);
        // No se desploma: se le van cerrando los ojos y luego se vence.
        if (age < 1.3) {
          const k = clamp((age - 0.35) / 0.8, 0, 1);
          to.stretch *= k;
          to.lean *= k;
          to.perk *= k;
          to.shut = age < 0.75 ? 0 : 1;
          to.lid = 0.62;
        }
        break;
      }
      case 'patrolling': {
        // Anda a pasitos hacia un lado, se para a mirar y vuelve.
        const u = (clock * 0.19 * temper.pace) % 1;
        const way = u < 0.5 ? 1 : -1;
        const walk = clamp(((u % 0.5) * 2) / 0.68, 0, 1);
        const moving = walk < 1;
        to.x = way * (walk * 2 - 1) * 8;
        to.ex = moving ? way * 3 : Math.sin(clock * 3.4) > 0 ? 3.4 : -3.4;
        if (moving) {
          const steps = walk * 5 * Math.PI;
          to.roll = Math.sin(steps) * 5;
          to.stretch += Math.abs(Math.sin(steps)) * 0.05;
          to.lean = way * 2.5;
        }
        break;
      }
    }
    this.blink();
  }

  /** ¿Toca ya el siguiente golpe? Lo apunta entre `a` y `b` segundos después. */
  private onBeat(a: number, b: number) {
    if (this.t < this.nextBeat) return false;
    this.nextBeat = this.t + this.between(a, b) / this.temper.pace;
    this.beat++;
    return true;
  }

  /** Deja caer la vista por ahí y la sostiene un rato. */
  private glance(a: number, b: number, dx: number, dy: number) {
    if (this.t >= this.nextLook) {
      this.nextLook = this.t + this.between(a, b);
      const away = this.random() < 0.55;
      this.look = away ? [this.between(-dx, dx), this.between(-dy, dy)] : [0, 0];
    }
    this.to.ex += this.look[0];
    this.to.ey += this.look[1];
  }

  private blink() {
    if (this.t < this.nextBlink) return;
    this.blinkAt = this.t;
    // A veces, doble.
    this.nextBlink = this.t + (this.random() < 0.2 ? 0.26 : this.between(2.2, 6.5));
  }

  /** Pequeños gestos en reposo, espaciados y según su carácter. */
  private fidget() {
    const { to, temper } = this;
    if (!this.gesture) {
      if (this.t < this.nextGesture) return;
      this.play(temper.gestures[Math.floor(this.random() * temper.gestures.length)]);
    }
    const u = this.t - this.gestureAt;
    const k = temper.vigor;
    const s = this.side;
    const { fresh } = this;
    this.fresh = false;
    let length = 0;
    switch (this.gesture) {
      case 'mirar': {
        length = 2.9;
        const left = bump(u, 0.1, 0.2, 1.1, 1.25);
        const right = bump(u, 1.35, 1.5, 2.5, 2.7);
        to.ex = (right - left) * 4 * s;
        to.lean += (right - left) * 4 * s * k;
        to.roll += (right - left) * 2 * s;
        to.stretch += Math.max(left, right) * 0.04;
        break;
      }
      case 'estirarse': {
        length = 2.3;
        const crouch = bump(u, 0, 0.25, 0.35, 0.5);
        const up = bump(u, 0.45, 0.8, 1.45, 1.6);
        to.stretch += up * 0.17 * k - crouch * 0.1;
        to.lean += up * 5 * s;
        to.shut = up;
        to.perk += up;
        break;
      }
      case 'suspirar': {
        length = 3;
        const inhale = bump(u, 0, 1, 1.1, 1.5);
        const out = bump(u, 1.3, 1.8, 2.4, 3);
        to.stretch += inhale * 0.07 - out * 0.08;
        to.lid += out * 0.35;
        to.ey += out * 1.6 - inhale * 1.2;
        to.perk -= out * 0.8;
        break;
      }
      case 'ladear': {
        length = 2.4;
        const tilt = bump(u, 0, 0.12, 1.9, 2.1);
        to.roll += tilt * 9 * s * k;
        to.brow = tilt;
        to.browOdd = tilt * s;
        to.wide += tilt * 0.08;
        to.ex += tilt * -1.5 * s;
        break;
      }
      case 'saltito':
        length = 1;
        if (fresh) this.jump(9 * k);
        break;
      case 'sacudirse': {
        length = 1.3;
        const shake = bump(u, 0.15, 0.25, 0.6, 0.85);
        to.lean += Math.sin(u * 27) * 17 * shake * k;
        to.shut = shake;
        break;
      }
      case 'reojo': {
        length = 2.8;
        const aside = bump(u, 0, 0.1, 2.2, 2.35);
        to.ex += (4.4 * s - to.ex) * aside;
        to.ey *= 1 - aside;
        to.lid += (0.46 - to.lid) * aside;
        to.brow = aside;
        to.browOdd = aside * 0.7 * s;
        to.roll -= aside * 2 * s;
        break;
      }
      case 'rasgo': {
        length = 2.2;
        // Algo le hace cosquillas arriba: el rasgo salta y ella mira.
        if (fresh) this.v.sway += 260 * s;
        const up = bump(u, 0.25, 0.35, 1.5, 1.7);
        to.ey -= up * 4;
        to.ex *= 1 - up;
        to.stretch -= up * 0.03;
        to.brow = up;
        to.browY = -1.5 * up;
        break;
      }
    }
    if (u > length) {
      this.gesture = undefined;
      this.nextGesture = this.t + this.between(6, 14) / temper.pace;
      this.side = this.random() < 0.5 ? -1 : 1;
    }
  }

  /** Empieza un gesto ya (la galería y «probar» del editor). */
  play(gesture: Gesture) {
    this.gesture = gesture;
    this.gestureAt = this.t;
    this.fresh = true;
  }

  /** Cabezadas: se le cierran los ojos, se vence, y se endereza de golpe. */
  private nod() {
    const u = ((this.t + this.shift) % 7.5) / 7.5;
    const { to } = this;
    const fall = u < 0.82 ? (u / 0.82) ** 2 : 0;
    to.lid = u < 0.82 ? 0.45 + fall * 0.4 : 0.2;
    to.ey = 1 + fall * 2;
    to.lean = fall * 7 * this.side;
    to.stretch = -0.03 - fall * 0.09;
    to.perk = -0.3 - fall * 0.7;
    to.slip = fall;
  }

  /** Lo que pide la persona manda sobre lo que estuviera haciendo. */
  private attend() {
    const { to } = this;
    const asleep = this.state === 'sleeping';
    // Un puntero parado deja de tener interés a los pocos segundos.
    if (this.pointer && !asleep && !this.drowsy && (this.hovered || this.t - this.pointerAt < 5)) {
      // Mira al puntero con los ojos y, un poco, con el cuerpo.
      const share = this.gesture || this.state === 'working' || this.state === 'thinking' ? 0.35 : 1;
      to.ex += (this.pointer[0] * 1.15 - to.ex) * share;
      to.ey += (this.pointer[1] * 1.05 - to.ey) * share;
      to.lean += this.pointer[0] * 0.8 * share;
    }
    if (this.hovered || this.t < this.startledUntil) {
      if (asleep) {
        // Abre un ojo, a ver quién es.
        to.shut = 0.4;
        to.lid = 0.55;
        to.squint = 0.7;
        to.ey = 0;
      } else {
        to.perk = Math.max(to.perk, 0.8);
        to.stretch += 0.035;
        to.lid *= 0.4;
      }
    }
    if (this.t < this.startledUntil && !asleep) {
      to.wide += 0.2;
      to.joy = 0;
      to.brow = 1;
      to.browY -= 2.5;
    }
    if (this.t < this.annoyedUntil) {
      const left = Math.min(1, this.annoyedUntil - this.t);
      to.lid = 0.5;
      to.shut = to.joy = 0;
      to.brow = 1;
      to.browTilt = 0.75 * left;
      to.browY = 2;
      to.wide = 0;
      if (this.pressed && this.t - this.touchedAt < 0.14) to.stretch -= 0.12;
    } else if ((this.pressed || this.t < this.pleasedUntil) && !this.held) {
      if (this.t - this.touchedAt < 0.14) to.stretch -= 0.16;
      to.joy = 1;
      to.shut = to.lid = to.squint = 0;
    }
    if (this.held) {
      const [dx, dy] = [rubber(this.held[0], 62), rubber(this.held[1], 62)];
      to.x = dx * 0.42;
      to.lean = dx * 0.85;
      to.roll = dx * 0.12;
      // Hacia arriba se estira y al final se despega; hacia abajo se aplasta.
      to.stretch = dy < 0 ? (-dy * 0.62) / BODY : (-dy * 0.5) / BODY;
      to.y = dy < 0 ? dy * 0.45 : 0;
      to.wide += 0.22;
      to.joy = to.shut = 0;
      to.lid = 0;
      to.brow = 1;
      to.browY = -2.5;
      to.browTilt = -0.4;
      to.ex = dx * 0.07;
      to.ey = dy * 0.07;
    }
    if (this.dizzy) {
      const left = clamp((this.dizzyUntil - this.t) / 0.7, 0, 1);
      to.dizzy = left;
      to.ex = to.ey = 0;
      to.joy = to.shut = 0;
      to.lid = 0.12;
      to.wide = 0.12;
      to.brow = 0;
      if (!this.held) {
        to.lean += Math.sin(this.t * 7) * 8 * left;
        to.roll += Math.cos(this.t * 7) * 5 * left;
      }
    } else to.dizzy = 0;
  }

  private move(dt: number) {
    const { pose, v, to } = this;
    if (this.crouchUntil > 0) {
      if (this.t < this.crouchUntil) to.stretch -= 0.17;
      else {
        this.crouchUntil = -1;
        this.flying = true;
        v.y = -this.leap;
        v.stretch += 2.6;
      }
    }
    const steps = Math.max(1, Math.ceil(dt * 120));
    const h = dt / steps;
    for (let i = 0; i < steps; i++) {
      const pull = v.lean + v.x;
      for (const c of CHANNELS) {
        if (c === 'y' && this.flying) continue;
        const [w, z] = SPRINGS[c];
        v[c] += (w * w * (to[c] - pose[c]) - 2 * z * w * v[c]) * h;
        pose[c] += v[c] * h;
      }
      // El rasgo va siempre por detrás del cuerpo.
      v.sway -= (v.lean + v.x - pull) * 1.5;
      if (this.flying) {
        v.y += GRAVITY * h;
        pose.y += v.y * h;
        if (pose.y >= 0 && v.y > 0) {
          // Al caer, el golpe se lo lleva el cuerpo: cuanto más alto, más se aplasta.
          v.stretch -= clamp(v.y * 0.024, 0, 6);
          v.perk -= clamp(v.y * 0.05, 0, 9);
          pose.y = 0;
          v.y = 0;
          this.flying = false;
        }
      }
    }
    pose.stretch = clamp(pose.stretch, -0.42, 0.6);
    pose.sway = clamp(pose.sway, -38, 38);
    pose.y = Math.min(pose.y, 0);
    pose.dizzy = to.dizzy;
    pose.spin = (this.t * 9) % TAU;
    // Baja en 70 ms y sube en 110.
    const b = this.t - this.blinkAt;
    pose.blink = b < 0.07 ? b / 0.07 : clamp(1 - (b - 0.09) / 0.11, 0, 1);
  }
}
