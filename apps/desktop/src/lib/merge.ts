// «PR listo» (#82): cuándo se puede pulsar «Aprobar merge» y cómo se ve el estado del PR.

import type { MergeCi, MergeReadiness } from './types';

/** La CI en castellano (como `MergeCi::label` del daemon). */
export const CI_LABELS: Record<MergeCi, string> = {
  success: 'en verde',
  pending: 'en curso',
  failure: 'en rojo',
  no_checks: 'sin checks',
  unknown: 'desconocida',
};

export const CI_COLORS: Record<MergeCi, string> = {
  success: 'var(--green)',
  pending: 'var(--yellow)',
  failure: 'var(--red)',
  no_checks: 'var(--muted)',
  unknown: 'var(--muted)',
};

/** Siete primeros caracteres de un SHA. */
export function shortSha(sha: string): string {
  return sha.slice(0, 7);
}

/**
 * Los conflictos, en el panel. Que no consten (`conflicts_known: false`) no es que no los haya:
 * se dice en ámbar, con el texto de la tarjeta «PR listo». Un daemon anterior no manda el campo:
 * entonces solo cuenta `conflicts`. Informa; si se puede fusionar lo decide el daemon.
 */
export function conflictsFact(r: MergeReadiness): { text: string; tone: 'ok' | 'warn' | 'bad' } {
  if (r.conflicts) return { text: 'Con conflictos', tone: 'bad' };
  if (r.conflicts_known === false) return { text: 'Conflictos: sin datos', tone: 'warn' };
  return { text: 'Sin conflictos', tone: 'ok' };
}

/** Aviso de que el PR ya no es el que se estaba mirando. */
export function headMoved(from: string, to: string): string {
  return `La cabecera ha cambiado de ${shortSha(from)} a ${shortSha(to)} mientras mirabas: revisa los cambios nuevos antes de aprobar.`;
}

/**
 * ¿Se puede aprobar? Solo si el PR está listo y su cabecera es la que la persona tiene
 * delante (`reviewedSha`): si cambia mientras mira, el botón se desactiva hasta que diga que
 * ha visto la nueva. `reason` explica por qué no.
 */
export function approveGate(
  r: MergeReadiness | null,
  reviewedSha: string | null,
  busy: boolean,
): { enabled: boolean; moved: boolean; reason: string | null } {
  if (!r) return { enabled: false, moved: false, reason: null };
  if (r.merged) return { enabled: false, moved: false, reason: 'Ya está fusionado.' };
  const moved = !!reviewedSha && reviewedSha !== r.head_sha;
  if (moved) {
    return {
      enabled: false,
      moved,
      reason: headMoved(reviewedSha!, r.head_sha),
    };
  }
  if (!r.ready) return { enabled: false, moved, reason: `No está listo: ${(r.blockers ?? []).join(', ')}.` };
  if (busy) return { enabled: false, moved, reason: null };
  return { enabled: true, moved, reason: null };
}
