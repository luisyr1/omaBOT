import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { taskBoardColumn, taskStatus } from '../src/lib/tasks.ts';

const panel = readFileSync(new URL('../src/lib/GoalPanel.svelte', import.meta.url), 'utf8');
const tasks = readFileSync(new URL('../src/lib/tasks.ts', import.meta.url), 'utf8');

test('la columna de integración usa español y no «Esperando merge»', () => {
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  assert.equal(taskBoardColumn('awaiting_merge'), 'merge');
  assert.equal(es['tasks.column.merge'], 'Lista para aprobar');
  assert.equal(taskStatus('awaiting_merge').label, 'espera tu aprobación');
  assert.doesNotMatch(tasks, /Esperando merge/);
  assert.doesNotMatch(tasks, /Esperando que se integre/);
});

test('el bloque de objetivo explica en lenguaje llano qué se comprueba', () => {
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  for (const key of ['criteria', 'complete', 'incomplete', 'help']) {
    assert.ok(panel.includes(`t('tasks.goal.${key}', {}, $language)`), key);
    assert.doesNotMatch(panel + es[`tasks.goal.${key}`], /Criterios de hecho|Último veredicto/);
  }
  assert.equal(es['tasks.goal.criteria'], 'Cómo comprobar que está hecho');
  assert.match(panel, /goal\.verdict \? t\('tasks\.goal\.complete'.* : t\('tasks\.goal\.incomplete'/);
  assert.equal(es['tasks.goal.complete'], 'Última revisión: ya está hecho.');
  assert.equal(es['tasks.goal.incomplete'], 'Última revisión: aún no está hecho.');
  assert.match(es['tasks.goal.help'], /otra IA revisa la evidencia/);
});
