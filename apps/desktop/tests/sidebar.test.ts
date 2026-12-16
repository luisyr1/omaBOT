import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { nowLine } from '../src/lib/pet.ts';
import {
  channelLabel, channelPreviewText, clusterLayout, countOpenTasks, lastMatching, loadChannelPreviews, railLabel, RAIL_ORDER, turnRing,
} from '../src/lib/sidebar.ts';
import type { ChannelPreview } from '../src/lib/sidebar.ts';
import type { TaskState } from '../src/lib/types.ts';

test('el carril conserva los destinos en orden natural de Tab y expone contadores completos', () => {
  assert.deepEqual(RAIL_ORDER, ['chat', 'inbox', 'tasks', 'routines', 'pages', 'settings']);
  const file = readFileSync(new URL('../src/lib/Sidebar.svelte', import.meta.url), 'utf8');
  const rail = file.slice(file.indexOf('<nav class="rail"'), file.indexOf('<nav class="column"'));
  assert.match(rail, /\{#each RAIL_ORDER as entry/);
  assert.match(rail, /<button/);
  assert.doesNotMatch(rail, /tabindex|\border\s*:/);
  const states: TaskState[] = ['merged', 'cancelled', 'failed', 'pr_open'];
  assert.equal(countOpenTasks(states.map((state) => ({ state }))), 1);
  assert.equal(railLabel('Tareas', 1), 'Tareas: 1 pendiente');
  assert.equal(railLabel('Te necesita', 123), 'Te necesita: 123 pendientes');
  assert.equal(channelLabel('General', 5, 2), 'Canal General, 5 bots, 2 sin leer');
});

test('el estado no inventa progreso y solo usa los pasos de un plan activo', () => {
  const plan = [{ text: 'Primero', status: 'completed' }, { text: 'Segundo', status: 'in_progress' }] as const;
  assert.deepEqual(turnRing(true, 'working', plan), { state: 'active', progress: { done: 1, total: 2 } });
  assert.deepEqual(turnRing(true, 'working'), { state: 'active', progress: undefined });
  assert.deepEqual(turnRing(true, 'waiting_approval', plan), { state: 'waiting' });
  assert.deepEqual(turnRing(true, 'idle', plan), { state: 'idle' });
  assert.deepEqual(turnRing(false, 'working', plan), { state: 'offline' });
  assert.equal(nowLine(true, 'idle', 'Actividad antigua'), 'En reposo');
  assert.equal(nowLine(true, 'working', 'Consultando archivos'), 'Consultando archivos');
  assert.equal(nowLine(true, 'waiting_approval'), 'Espera tu decisión');
});

test('el racimo mantiene el orden y reserva una celda para los bots restantes', () => {
  assert.deepEqual([0, 1, 2, 3, 4].map(clusterLayout), [0, 1, 2, 3, 4].map((n) => ({
    visible: n, extra: 0, cells: n,
  })));
  assert.deepEqual(clusterLayout(5), { visible: 3, extra: 2, cells: 4 });
  assert.equal(lastMatching(['humano', 'bot', 'sistema'], (kind) => kind !== 'sistema'), 'bot');
});

test('un fallo de vista previa no equivale a vacío ni se reintenta hasta abrir el canal', async () => {
  const cache = new Map<string, ChannelPreview>();
  const requests: string[] = [];
  await loadChannelPreviews(['con-fallo', 'vacío'], () => true, (id) => cache.has(id), async (id) => {
    requests.push(id);
    if (id === 'con-fallo') throw new Error('Fallo temporal');
    return [];
  }, (id, value) => cache.set(id, value));
  assert.deepEqual(requests, ['con-fallo', 'vacío']);
  assert.equal(cache.has('con-fallo'), false);
  assert.equal(cache.get('vacío')?.text, '');
  const botName = () => 'Lupa';
  assert.equal(channelPreviewText([], cache.get('con-fallo'), botName), '');

  // El historial de store.open tiene la misma forma que la entrada de la proyección.
  const history = [{ bot_id: 'bot-prueba', created_at_ms: 10, text: 'PR revisado', streaming: false, attachments: [] }];
  assert.equal(channelPreviewText(history, cache.get('con-fallo'), botName), 'Lupa: PR revisado');
  assert.deepEqual(requests, ['con-fallo', 'vacío']);
});
