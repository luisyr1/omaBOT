import assert from 'node:assert/strict';
import test from 'node:test';
import { canApplyBotSnapshot, mergeCreatedBot, overlayConfirmedBots, reconcileConfirmedBots } from '../src/lib/team-guide.ts';
import { canSelectEngine, engineRecheckSummary, onboardingEngines } from '../src/lib/onboarding.ts';
import type { Bot, EngineEntry } from '../src/lib/types.ts';

const coordi = { id: 'coordi', name: 'Coordi', engine: 'default', is_front: true } satisfies Bot;
const writer = { id: 'writer', name: 'Redactor', engine: 'claude', is_front: false } satisfies Bot;

test('el alta confirmada sobrevive a una lista anterior y se concilia con la lectura siguiente', () => {
  const confirmed = mergeCreatedBot([], writer, 'reply');
  assert.deepEqual(mergeCreatedBot(confirmed, writer, 'event'), confirmed, 'evento duplicado');
  assert.deepEqual(overlayConfirmedBots([coordi], confirmed), [coordi, writer]);

  const pending = [{ bot: writer, revision: 3 }];
  assert.deepEqual(reconcileConfirmedBots([], pending, 2), { confirmed: pending, removedIds: [] });
  assert.deepEqual(reconcileConfirmedBots([coordi, writer], pending, 4), {
    confirmed: [{ bot: writer, revision: 4 }], removedIds: [],
  });
  assert.deepEqual(reconcileConfirmedBots([coordi], pending, 4), {
    confirmed: [], removedIds: ['writer'],
  });
});

test('una respuesta de reconexión obsoleta no reemplaza la lista actual', () => {
  const before = [coordi];
  assert.equal(canApplyBotSnapshot(before, before, 7, 7, true), true);
  assert.equal(canApplyBotSnapshot(before, [coordi, writer], 7, 7, true), false);
  assert.equal(canApplyBotSnapshot(before, before, 7, 8, true), false);
  assert.equal(canApplyBotSnapshot(before, before, 7, 7, false), false);
});

test('Ollama no se puede elegir hasta que el catálogo incluya un modelo', () => {
  const ollama: EngineEntry = {
    id: 'ollama', display_name: 'Ollama', kind: 'api', available: true,
    status: { state: 'ready' }, models: [], needs_api_key: false, has_api_key: false,
  };
  const empty = onboardingEngines([ollama], 'ollama');
  assert.deepEqual(empty, [ollama]);
  assert.equal(canSelectEngine(empty[0]), false);

  const withModel: EngineEntry = { ...ollama, models: [{ id: 'qwen3:8b', display_name: 'Qwen 3 8B' }] };
  const ready = onboardingEngines([withModel], 'ollama');
  assert.equal(ready[0].models[0].id, 'qwen3:8b');
  assert.equal(canSelectEngine(ready[0]), true);
  assert.equal(engineRecheckSummary([ollama], [withModel]), 'Ollama ya se puede elegir.');
  // Sin cambios, el aviso de «Volver a comprobar» dice que sigue faltando el modelo.
  assert.equal(engineRecheckSummary([ollama], [ollama]),
    'Comprobación terminada. Ollama sigue sin modelos: descarga uno con «ollama pull» y vuelve a comprobar.');
  assert.equal(engineRecheckSummary([ollama], [ollama], true), '');
  assert.equal(engineRecheckSummary([withModel], [withModel]), 'Comprobación terminada. No ha cambiado el estado de los motores.');
});
