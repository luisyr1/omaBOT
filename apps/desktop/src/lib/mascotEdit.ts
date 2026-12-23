// Lo que hace el editor de mascotas (#544) sin pintar: «Sorpréndeme», describir el aspecto y
// decidir qué se guarda.

import {
  ACCESSORIES,
  ACCESSORY_LABELS,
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

/** Lo editable de un aspecto, con lo que lleva puesto. */
export function editable({ kind, material, eyes, gaze, color, accessory }: EditedLook): EditedLook {
  return { kind, material, eyes, gaze, color, ...(accessory ? { accessory } : {}) };
}

/** Lista cerrada: un campo nuevo sin comparar no compila. */
const FIELDS: Record<keyof EditedLook, true> = { kind: true, material: true, eyes: true, gaze: true, color: true, accessory: true };

/** ¿Son el mismo aspecto? */
export function sameLook(a: EditedLook, b: EditedLook): boolean {
  return (Object.keys(FIELDS) as (keyof EditedLook)[]).every((field) => a[field] === b[field]);
}

function pick<T>(values: readonly T[], random: () => number): T {
  return values[Math.floor(random() * values.length)];
}

/** Aspecto al azar («Sorpréndeme»): siempre con otra forma y otro color que el de ahora. */
export function surprise(now: EditedLook, random: () => number = Math.random): EditedLook {
  const color = nearestColor(now.color).id;
  // La mitad de las veces, con su rasgo de serie.
  const worn = random() < 0.5 ? 'none' : pick(ACCESSORIES.slice(1), random);
  return {
    kind: pick(KINDS.filter((k) => k !== now.kind), random),
    material: pick(MATERIALS, random),
    eyes: pick(EYES, random),
    gaze: pick(GAZES, random),
    color: pick(MASCOT_COLORS.filter((c) => c.id !== color), random).hex,
    ...(worn === 'none' ? {} : { accessory: worn }),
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
  if (l.accessory) parts.push(`con ${ACCESSORY_LABELS[l.accessory]}`);
  return parts.join(', ').toLowerCase();
}

/** Lo que se comenta al salir una al azar. Sin repetir la anterior. */
const REMARKS = [
  'Con esta cara no se discuten los plazos.',
  'Tiene pinta de leerse los contratos.',
  'Llega puntual y lo hace notar.',
  'Esta ya venía con opinión propia.',
  'Parece de fiar. Lo parece.',
  'Dice que en su otro equipo lo hacían distinto.',
  'Ha visto reuniones que no creerías.',
  'Seria para lo importante. Para lo demás, ya veremos.',
];

export function remark(last = '', random: () => number = Math.random): string {
  return pick(REMARKS.filter((r) => r !== last), random);
}

/**
 * Qué se manda de la mascota al guardar. Sin cambios desde que se abrió el editor
 * (`opened`), `keep_mascot`: el daemon no toca la guardada, aunque otro cliente la haya
 * cambiado entre medias. Va también la leída, para que un daemon que no conozca
 * `keep_mascot` no la borre. Con cambios, la nueva; si se le quita lo que llevaba puesto, se
 * dice con `none`.
 */
export function mascotToSave(
  saved: MascotLook | null | undefined,
  opened: EditedLook | undefined,
  now: EditedLook,
): Pick<BotSpec, 'mascot' | 'keep_mascot'> {
  if (opened && sameLook(opened, now)) return { mascot: saved ?? undefined, keep_mascot: true };
  const { accessory, ...rest } = now;
  const worn = accessory ?? (saved?.accessory ? 'none' : undefined);
  return { mascot: { ...rest, ...(worn ? { accessory: worn } : {}) } };
}
