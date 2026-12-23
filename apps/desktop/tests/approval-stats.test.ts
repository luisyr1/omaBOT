import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { approvalDayLabel, approvalStatsView, automaticResolved, humanDetail, humanTargetLabel, humanTargetMet } from '../src/lib/approval-stats.ts';
import type { DailyApprovalStats } from '../src/lib/types.ts';

const component = readFileSync(new URL('../src/lib/ApprovalStats.svelte', import.meta.url), 'utf8');
const day = (patch: Partial<DailyApprovalStats> = {}): DailyApprovalStats => ({
  date: '2026-12-10', has_data: true, incomplete: false,
  human_received: 0, human_allowed: 0, human_denied: 0, human_expired: 0, human_pending: 0,
  human_coordinator_allowed: 0, human_coordinator_denied: 0,
  automatic_allowed: 0, automatic_denied: 0,
  coordinator_received: 0, coordinator_allowed: 0, coordinator_denied: 0,
  coordinator_expired: 0, coordinator_pending: 0,
  ...patch,
});

test('distingue un día con cero peticiones de un día sin datos', () => {
  const zero = day();
  assert.equal(zero.has_data, true);
  assert.equal(zero.human_received, 0);
  assert.equal(humanTargetLabel(zero), 'Objetivo cumplido');
  const missing = day({ has_data: false, human_received: 0 });
  assert.equal(humanTargetLabel(missing), 'Sin datos');
  assert.doesNotMatch(component, /else\s*\{[\s\S]{0,100}human_received/);
  assert.match(component, /Sin datos de ese día/);
});

test('expresa el objetivo en texto y suma las dos resoluciones automáticas', () => {
  assert.equal(humanTargetLabel(day({ human_received: 4 })), 'Objetivo cumplido');
  assert.equal(humanTargetLabel(day({ human_received: 5 })), 'Objetivo no cumplido');
  assert.equal(automaticResolved(day({ automatic_allowed: 2, automatic_denied: 1 })), 3);
  assert.match(component, /Objetivo: que te lleguen menos de 5 peticiones al día/);
});

test('distingue el objetivo incompleto, el día actual y los días pasados', () => {
  const incompleteFour = day({ human_received: 4, incomplete: true });
  const incompleteFive = day({ human_received: 5, incomplete: true });
  assert.equal(humanTargetLabel(incompleteFour), 'Puede faltar alguna; no se sabe si se cumplió');
  assert.equal(humanTargetMet(incompleteFour), false);
  assert.equal(humanTargetLabel(incompleteFive), 'Objetivo no cumplido');
  assert.equal(humanTargetMet(incompleteFive), false);

  const todayFour = day({ human_received: 4 });
  const todayFive = day({ human_received: 5 });
  assert.equal(humanTargetLabel(todayFour, true), 'De momento, dentro del objetivo');
  assert.equal(humanTargetMet(todayFour, true), false);
  assert.equal(humanTargetLabel(todayFive, true), 'Objetivo no cumplido');
  assert.equal(humanTargetMet(todayFive, true), false);

  const pastFour = day({ human_received: 4 });
  const pastFive = day({ human_received: 5 });
  assert.equal(humanTargetLabel(pastFour, false), 'Objetivo cumplido');
  assert.equal(humanTargetMet(pastFour, false), true);
  assert.equal(humanTargetLabel(pastFive, false), 'Objetivo no cumplido');
  assert.equal(humanTargetMet(pastFive, false), false);
  assert.match(component, /Aprobaciones de todos los bots/);
  assert.match(component, /humanTargetMet\(day, today\)/);
});

test('el desglose incluye estados humanos y respuestas del bot principal, con su nombre', () => {
  assert.equal(humanDetail(day({
    human_allowed: 1, human_denied: 2, human_expired: 3, human_pending: 4,
    human_coordinator_allowed: 5, human_coordinator_denied: 6,
  }), 'Bruma'), 'Permitidas 1 · Denegadas 2 · Caducadas 3 · Pendientes 4 · Respondidas por Bruma 11');
  assert.match(component, /<th scope="col"[^>]*>Día<\/th>/);
  assert.match(component, /<th scope="row"[^>]*>/);
});

test('marca la cobertura incompleta y tiene estados de carga, error y daemon antiguo', () => {
  assert.equal(approvalStatsView(undefined).kind, 'error');
  assert.equal(approvalStatsView('unknown request type get_approval_stats').kind, 'unsupported');
  assert.equal(approvalStatsView('unknown variant `get_approval_stats`').kind, 'unsupported');
  assert.match(component, /Leyendo el resumen de aprobaciones/);
  assert.match(component, /role="alert"/);
  assert.match(component, /Este servicio de omaBOT no ofrece el resumen/);
  assert.match(component, /Puede faltar alguna petición/);
});

test('formatea fechas ISO sin depender de que el navegador parsee una zona horaria', () => {
  assert.match(approvalDayLabel('2026-12-10'), /10/);
});
