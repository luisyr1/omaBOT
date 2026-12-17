import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const panel = readFileSync(new URL('../src/lib/GoalPanel.svelte', import.meta.url), 'utf8');
const tasks = readFileSync(new URL('../src/lib/tasks.ts', import.meta.url), 'utf8');

test('la columna de integración usa español y no «Esperando merge»', () => {
  assert.match(tasks, /Espera tu aprobación/);
  assert.doesNotMatch(tasks, /Esperando merge/);
  assert.doesNotMatch(tasks, /Esperando que se integre/);
});

test('el bloque de objetivo explica en lenguaje llano qué se comprueba', () => {
  assert.match(panel, /Cómo comprobar que está hecho/);
  assert.doesNotMatch(panel, /Criterios de hecho/);
  assert.match(panel, /Última revisión: \{goal\.verdict \? 'ya está hecho' : 'aún no está hecho'\}/);
  assert.doesNotMatch(panel, /Último veredicto/);
  assert.match(panel, /otra IA revisa la evidencia/);
});
