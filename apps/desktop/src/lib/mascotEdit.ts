// Lo que hace el editor de mascotas (#544) sin pintar: «Sorpréndeme», describir el aspecto y
// decidir qué se guarda.

import {
  EYES,
  EYES_LABELS,
  GAZES,
  GAZE_LABELS,
  KINDS,
  KIND_LABELS,
  MATERIALS,
  MATERIAL_LABELS,
  type MascotShape,
} from './mascot.ts';
import { MASCOT_COLORS, nearestColor } from './mascotPalette.ts';
import type { BotSpec, MascotLook } from './types';

/** El aspecto que se edita. */
export interface EditedLook extends MascotShape {
  /** `#rrggbb`: se conserva tal cual aunque no sea de la paleta, hasta que se elija otro. */
  color: string;
}

function pick<T>(values: readonly T[], random: () => number): T {
  return values[Math.floor(random() * values.length)];
}

/** Aspecto al azar («Sorpréndeme»): siempre con otra forma y otro color que el de ahora. */
export function surprise(now: EditedLook, random: () => number = Math.random): EditedLook {
  const color = nearestColor(now.color).id;
  return {
    kind: pick(KINDS.filter((k) => k !== now.kind), random),
    material: pick(MATERIALS, random),
    eyes: pick(EYES, random),
    gaze: pick(GAZES, random),
    color: pick(MASCOT_COLORS.filter((c) => c.id !== color), random).hex,
  };
}

/** El aspecto en una línea, para quien no ve la vista previa. */
export function describeLook(l: EditedLook): string {
  const parts = [
    KIND_LABELS[l.kind],
    `color ${nearestColor(l.color).name}`,
    `estilo ${MATERIAL_LABELS[l.material]}`,
    `ojos ${EYES_LABELS[l.eyes]}`,
    `mirada ${GAZE_LABELS[l.gaze]}`,
  ];
  return parts.join(', ').toLowerCase();
}

/**
 * Qué se manda de la mascota al guardar. Sin cambios desde que se abrió el editor
 * (`opened`), `keep_mascot`: el daemon no toca la guardada, aunque otro cliente la haya
 * cambiado entre medias. Va también la leída, para que un daemon que no conozca
 * `keep_mascot` no la borre. Con cambios, la nueva con el accesorio heredado de #117, que
 * aún pintan los clientes antiguos.
 */
export function mascotToSave(
  saved: MascotLook | null | undefined,
  opened: EditedLook | undefined,
  now: EditedLook,
): Pick<BotSpec, 'mascot' | 'keep_mascot'> {
  const untouched =
    opened &&
    opened.kind === now.kind &&
    opened.material === now.material &&
    opened.eyes === now.eyes &&
    opened.gaze === now.gaze &&
    opened.color === now.color;
  if (untouched) return { mascot: saved ?? undefined, keep_mascot: true };
  return { mascot: { ...now, ...(saved?.accessory ? { accessory: saved.accessory } : {}) } };
}
