// Galería de «Te necesita» para el descarte y la limpieza de avisos (#1193, corte 2). Monta la bandeja
// real con un daemon de mentira en la página: `attention` sale de su lista, y `dismiss_attention`,
// `clear_attention` y `restore_attention` cambian esa lista como el daemon. Con `?daemon=antiguo`
// responde «unknown request», como un omabotd anterior. Con `?solo=informativos` solo hay avisos
// informativos (para probar el foco al quedar la bandeja vacía). La prueba del navegador
// (tests/inbox-dismiss.browser.ts) lo maneja con WebDriver.
import { mount, tick } from 'svelte';
import InboxView from '../src/lib/InboxView.svelte';
import { api } from '../src/lib/api';
import { store } from '../src/lib/store.svelte';
import type { AttentionItem } from '../src/lib/types';

const params = new URLSearchParams(location.search);
const oldDaemon = params.get('daemon') === 'antiguo';
const onlyInformative = params.get('solo') === 'informativos';

const BOT = 'bot-galeria';
const now = Date.now();

const informative: AttentionItem[] = [
  { key: 'error:bot-galeria', kind: 'bot_error', title: 'Bot caído: no responde desde hace 2 h', bot_id: BOT, urgency: 'normal', created_at_ms: now - 60_000 },
  { key: 'task_failed:tarea-galeria:1:1', kind: 'task_failed', title: 'Tarea fallida: Resumir la reunión de ayer', bot_id: BOT, task_id: 'tarea-galeria', ref_id: 'tarea-galeria', urgency: 'normal', created_at_ms: now - 50_000 },
  { key: 'disk_low', kind: 'disk_low', title: 'Poco disco en la carpeta de datos', urgency: 'normal', created_at_ms: now - 40_000 },
];
const others: AttentionItem[] = [
  { key: 'question:q1', kind: 'question', title: '¿Permitir publicar el resumen?', bot_id: BOT, ref_id: 'q1', urgency: 'normal', options: ['Sí', 'No'], created_at_ms: now - 30_000 },
  { key: 'pr_ready:tarea-galeria:abc1234', kind: 'pr_ready', title: 'Resumen de la reunión', bot_id: BOT, task_id: 'tarea-galeria', head_sha: 'abc1234', pr_number: 7, urgency: 'normal', created_at_ms: now - 20_000 },
  { key: 'proposal:r1', kind: 'proposal', source: 'routine', title: 'Rutina propuesta: resumen diario', bot_id: BOT, ref_id: 'r1', urgency: 'normal', created_at_ms: now - 10_000 },
];

const daemon = {
  items: onlyInformative ? informative : [...others.slice(0, 1), ...informative, ...others.slice(1)],
  dismissed: new Set<string>(),
  cleared: new Set<string>(),
};
const calls: { type: string; keys?: string[] }[] = [];
const unknown = (type: string) => new Error(`unknown request \`${type}\``);

const visible = () => daemon.items.filter((item) => !daemon.dismissed.has(item.key));
const isInformativeKind = (kind: string) => informative.some((item) => item.kind === kind);

store.connection = { state: 'connected', socket: 'galeria' };
store.notify.enabled = false;
store.bots = [{ id: BOT, name: 'Luna', channel_id: 'canal-galeria' } as never];
store.questions = [];
store.openBot = async () => {};
store.loadTaskDispatches = async () => false;
store.loadAttention = async () => {
  store.attention = visible();
  store.attentionLoad = { kind: 'ready' };
};

// Un daemon anterior no conoce estas peticiones: lo que se quita o se deshace no cambia nada.
api.attention = async () => ({ count: visible().length, items: visible(), unread: [] });
api.dismissAttention = async (key: string) => {
  calls.push({ type: 'dismiss_attention', keys: [key] });
  if (oldDaemon) throw unknown('dismiss_attention');
  if (!daemon.items.some((item) => item.key === key && isInformativeKind(item.kind))) {
    throw new Error('ese aviso informativo ya no está en la bandeja');
  }
  daemon.dismissed.add(key);
};
api.clearAttention = async () => {
  calls.push({ type: 'clear_attention' });
  if (oldDaemon) throw unknown('clear_attention');
  const keys = visible().filter((item) => isInformativeKind(item.kind)).map((item) => item.key);
  for (const key of keys) {
    daemon.dismissed.add(key);
    daemon.cleared.add(key);
  }
  // Como `api.clearAttention`: las claves del `attention_cleared`, no la respuesta entera.
  return keys;
};
api.restoreAttention = async (keys: string[]) => {
  calls.push({ type: 'restore_attention', keys });
  if (oldDaemon) throw unknown('restore_attention');
  for (const key of keys) {
    if (daemon.cleared.has(key)) {
      daemon.dismissed.delete(key);
      daemon.cleared.delete(key);
    }
  }
  return { type: 'attention', count: visible().length };
};
api.mergeReadiness = async () => {
  throw new Error('galería: sin estado de fusión');
};
api.taskDiff = async () => {
  throw new Error('galería: sin diff');
};
api.listDrafts = async () => [];
api.rejectRoutineProposal = async () => {
  calls.push({ type: 'reject_routine_proposal' });
};

(window as unknown as Record<string, unknown>).__inboxDismiss = {
  calls,
  visibleKeys: () => visible().map((item) => item.key),
};

await store.loadAttention();
mount(InboxView, { target: document.querySelector('#app')! });
await tick();
