// Aspecto de cada bot: el que eligió la persona (`bot.mascot`) o, si no hay, el que sugiere su
// plantilla o, en último caso, uno derivado de forma determinista de su `mascot_seed`.

import { templateById } from './templates.svelte';
import { UNNAMED } from './bot-name';
import type { Bot } from './types';
import { EYES, normalizeShape, type MascotAccessory, type MascotEyes, type MascotGaze, type MascotKind, type MascotMaterial } from './mascot';

/** Colores de bot de la paleta Tokyo Night del diseño; el primero es el del bot principal. */
export const BOT_COLORS = ['#7aa2f7', '#bb9af7', '#9ece6a', '#e0af68', '#f7768e', '#7dcfff', '#ff9e64', '#f5a9c8'];

export interface Look {
  kind: MascotKind;
  material: MascotMaterial;
  eyes: MascotEyes;
  gaze: MascotGaze;
  /** Lo que lleva puesto; falta si va con el rasgo de su forma. */
  accessory?: MascotAccessory;
  color: string;
  accent: string;
  /** Desfase del reloj de la mascota (ver Mascot.svelte). */
  seed?: number;
}

export const ACCENT = '#7dcfff';

export function lookFor(bot: Bot | undefined): Look {
  const seed = bot ? bot.mascot_seed >>> 0 : undefined;
  const m = bot?.mascot ?? templateById(bot?.template)?.mascot;
  if (m) return { ...normalizeShape(m), color: m.color, accent: ACCENT, seed };
  const base: Look = { ...normalizeShape({}), color: BOT_COLORS[0], accent: ACCENT, seed };
  if (seed === undefined) return base;
  // No depende de la posición: el aspecto no cambia al pasar a ser (o dejar de ser) principal.
  return { ...base, color: BOT_COLORS[1 + (seed % 4)], eyes: EYES[(seed >>> 8) % EYES.length] };
}

/** Nombre a mostrar (sin bot todavía, «tu asistente»: no se inventa uno). */
export function nameOf(bot: Bot | undefined): string {
  return bot?.name ?? UNNAMED;
}
