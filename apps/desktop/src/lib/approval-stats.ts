import type { DailyApprovalStats } from './types';

export type ApprovalStatsView =
  | { kind: 'loading' }
  | { kind: 'unsupported' }
  | { kind: 'error'; message: string }
  | { kind: 'ready'; days: DailyApprovalStats[] };

export function approvalStatsView(error: unknown): ApprovalStatsView {
  const message = String(error);
  if (/unknown request|unknown variant|unsupported request|not supported|no compatible request/i.test(message)) {
    return { kind: 'unsupported' };
  }
  return { kind: 'error', message: `No se pudo leer el resumen de aprobaciones: ${message}` };
}

export function approvalDayLabel(date: string): string {
  const [year, month, day] = date.split('-').map(Number);
  const parsed = new Date(year, month - 1, day);
  return new Intl.DateTimeFormat('es', { weekday: 'short', day: 'numeric', month: 'short' }).format(parsed);
}

export function automaticResolved(day: DailyApprovalStats): number {
  return day.automatic_allowed + day.automatic_denied;
}

export function humanTargetLabel(day: DailyApprovalStats, today = false): string {
  if (!day.has_data) return 'Sin datos';
  if (day.incomplete) {
    return day.human_received < 5
      ? 'Puede faltar alguna; no se sabe si se cumplió'
      : 'Objetivo no cumplido';
  }
  if (today) return day.human_received < 5 ? 'De momento, dentro del objetivo' : 'Objetivo no cumplido';
  return day.human_received < 5 ? 'Objetivo cumplido' : 'Objetivo no cumplido';
}

export function humanTargetMet(day: DailyApprovalStats, today = false): boolean {
  return day.has_data && !day.incomplete && !today && day.human_received < 5;
}

export function humanDetail(day: DailyApprovalStats, front = 'tu bot principal'): string {
  const coordinatorAnswered = day.human_coordinator_allowed + day.human_coordinator_denied;
  return `Permitidas ${day.human_allowed} · Denegadas ${day.human_denied} · Caducadas ${day.human_expired} · Pendientes ${day.human_pending} · Respondidas por ${front} ${coordinatorAnswered}`;
}
