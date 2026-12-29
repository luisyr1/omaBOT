import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { filterPublishedItems, groupPublishedItems, publishedDate, safePublishedUrl, PublishedWorkLoader, type PublishedItem, type PublishedSource, type PublishedInbox } from '../src/lib/published-work.ts';
import { createServer } from './vite-server.ts';

test('filtra 63 tareas por estado, grupo y texto', () => {
  const items: PublishedItem[] = Array.from({ length: 63 }, (_, index) => ({ id: String(index), title: `Tarea ${index}`, state: index % 2 ? 'waiting' : 'pending', priority: 'normal', group: index === 4 ? 'Proyecto especial' : 'Otro' }));
  assert.equal(filterPublishedItems(items, 'pending', '').length, 32);
  assert.deepEqual(filterPublishedItems(items, 'pending', 'ESPECIAL').map((item) => item.id), ['4']);
  assert.equal(filterPublishedItems(items, 'waiting', 'especial').length, 0);
});

test('descarta respuestas antiguas y recarga al reconectar sin duplicar bots', async () => {
  const pending: Array<(sources: PublishedSource[]) => void> = [];
  const updates: Array<Record<string, PublishedInbox>> = [];
  const list = () => new Promise<PublishedSource[]>((resolve) => pending.push(resolve));
  const get = async (id: string): Promise<PublishedInbox> => ({ bot_id: id, revision: 2, updated_at_ms: 0, items: [] });
  const loader = new PublishedWorkLoader(list, get, (_sources, inboxes) => updates.push(inboxes));
  const source = (bot_id: string): PublishedSource => ({ bot_id, revision: 2, updated_at_ms: 0, count: 0 });
  loader.setConnected(true);
  const newer = loader.refresh();
  pending[1]([source('a'), source('b')]);
  await newer;
  pending[0]([source('a')]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(updates.length, 1);
  assert.deepEqual(Object.keys(updates[0]), ['a', 'b']);
  loader.setConnected(false);
  loader.setConnected(true);
  pending[2]([source('b')]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(Object.keys(updates[1]), ['b']);
  loader.dispose();
});

test('solo ofrece enlaces HTTP(S) sin credenciales y enseña el dominio real', () => {
  assert.deepEqual(safePublishedUrl('https://ejemplo.test:8443/ruta'), { url: 'https://ejemplo.test:8443/ruta', domain: 'ejemplo.test:8443' });
  for (const value of ['javascript:alert(1)', 'data:text/html,<script>alert(1)</script>', 'file:///tmp/a', 'https://ejemplo.test@malicioso.test/', '//malicioso.test/', '/relativa']) assert.equal(safePublishedUrl(value), null);
  assert.equal(safePublishedUrl('https://ejemplo.test.malicioso.test/a')?.domain, 'ejemplo.test.malicioso.test');
  assert.equal(safePublishedUrl('https://пример.test/')?.domain, 'xn--e1afmkfd.test');
});

test('la vista escapa texto hostil y no interpreta HTML en ningún campo', async () => {
  const { readFile } = await import('node:fs/promises');
  const { parse } = await import('svelte/compiler');
  const source = await readFile(new URL('../src/lib/PublishedWorkView.svelte', import.meta.url), 'utf8');
  const { fragment } = parse(source, { modern: true });
  function visit(value: unknown): void {
    if (Array.isArray(value)) return value.forEach(visit);
    if (!value || typeof value !== 'object') return;
    if ('type' in value) assert.notEqual(value.type, 'HtmlTag');
    Object.values(value).forEach(visit);
  }
  visit(fragment);
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { default: View } = await vite.ssrLoadModule('/src/lib/PublishedWorkView.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const hostile = '<img src=x onerror=alert(1)>';
    const inbox: PublishedInbox = { bot_id: 'a', revision: 1, updated_at_ms: 0, items: [{ id: '1', title: hostile, group: hostile, detail: hostile, date: hostile, state: 'pending', priority: 'normal' }] };
    const body = render(View, { props: { inbox, botName: hostile } }).body;
    assert.doesNotMatch(body, /<img\b/i);
    assert.match(body, /&lt;img/);
  } finally { await vite.close(); }
});

test('mantiene la vista ante daemon antiguo y ante revisiones aún obsoletas', async () => {
  let mode: 'old' | 'stale' | 'current' = 'old';
  const updates: Array<{ error: boolean; data: Record<string, PublishedInbox> }> = [];
  const source: PublishedSource = { bot_id: 'a', revision: 1, updated_at_ms: 0, count: 1 };
  const loader = new PublishedWorkLoader(
    async () => { if (mode === 'old') throw new Error('petición desconocida'); return [{ ...source, revision: mode === 'stale' ? 1 : 2 }]; },
    async () => ({ bot_id: 'a', revision: 2, updated_at_ms: 0, items: [] }),
    (_sources, data, error) => updates.push({ error, data }),
  );
  loader.setConnected(true);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(updates.at(-1)?.error, true);
  mode = 'stale';
  loader.updated('a', 2);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(updates.at(-1)?.error, true);
  mode = 'current';
  await loader.refresh();
  assert.equal(updates.at(-1)?.data.a.revision, 2);
  assert.equal(updates.at(-1)?.error, false);
  loader.dispose();
});

test('descarta la carga que termina después de desconectar y acepta una fuente ausente', async () => {
  let resolveGet!: (value: PublishedInbox | null) => void;
  const source: PublishedSource = { bot_id: 'a', revision: 1, updated_at_ms: 0, count: 0 };
  const calls: Record<string, PublishedInbox>[] = [];
  const loader = new PublishedWorkLoader(async () => [source], () => new Promise((resolve) => { resolveGet = resolve; }), (_sources, data) => calls.push(data));
  loader.setConnected(true);
  await Promise.resolve();
  loader.setConnected(false);
  resolveGet({ bot_id: 'a', revision: 1, updated_at_ms: 0, items: [] });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.length, 0);
  loader.setConnected(true);
  await Promise.resolve();
  resolveGet(null);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(calls, [{}]);
  loader.dispose();
});

test('una actualización durante get invalida la respuesta anterior sin vaciar la vista', async () => {
  const pending: Array<(value: PublishedInbox | null) => void> = [];
  const visible: PublishedInbox[] = [];
  let revision = 1;
  const loader = new PublishedWorkLoader(
    async () => [{ bot_id: 'a', revision, updated_at_ms: 0, count: 1 }],
    () => new Promise((resolve) => pending.push(resolve)),
    (_sources, data, error) => { if (!error && data.a) visible.push(data.a); },
  );
  const inbox = (rev: number): PublishedInbox => ({ bot_id: 'a', revision: rev, updated_at_ms: 0, items: [] });
  loader.setConnected(true);
  await Promise.resolve();
  pending[0](inbox(1));
  await new Promise((resolve) => setTimeout(resolve, 0));
  const old = loader.refresh();
  await Promise.resolve();
  revision = 2;
  loader.updated('a', 2);
  await Promise.resolve();
  pending[1](inbox(1));
  await old;
  assert.deepEqual(visible.map((item) => item.revision), [1]);
  pending[2](inbox(2));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(visible.map((item) => item.revision), [1, 2]);
  loader.dispose();
});

test('agrupa sin mezclar y pone primero lo prioritario', () => {
  const item = (id: string, priority: PublishedItem['priority'], group?: string): PublishedItem => ({ id, title: id, state: 'pending', priority, group });
  const groups = groupPublishedItems([item('1', 'normal', 'Casa'), item('2', 'low', 'Tienda'), item('3', 'high', 'Tienda'), item('4', 'normal')], 'pending', '');
  assert.deepEqual(groups.map(([name, items]) => [name, items.map(({ id }) => id)]), [['Tienda', ['3', '2']], ['Casa', ['1']], ['', ['4']]]);
  assert.equal(publishedDate('2026-12-28'), '28 de diciembre de 2026');
  assert.equal(publishedDate('mañana'), 'mañana');
});

test('un daemon anterior no es un fallo, y borrar un bot no bloquea a los demás', async () => {
  const updates: Array<{ ids: string[]; error: boolean }> = [];
  let answer: () => Promise<PublishedSource[]> = async () => { throw 'unknown variant `work_inbox_list`'; };
  const loader = new PublishedWorkLoader(() => answer(), async (id) => ({ bot_id: id, revision: 2, updated_at_ms: 0, items: [] }),
    (_sources, data, error) => updates.push({ ids: Object.keys(data), error }));
  const turn = () => new Promise((resolve) => setTimeout(resolve, 0));
  loader.setConnected(true);
  await turn();
  assert.deepEqual(updates.at(-1), { ids: [], error: false });
  // «a» publica y se borra antes de que se lea la lista: «b» se sigue actualizando.
  answer = async () => [{ bot_id: 'b', revision: 2, updated_at_ms: 0, count: 0 }];
  loader.updated('a', 5);
  await turn();
  assert.equal(updates.at(-1)?.error, true);
  loader.removed('a');
  loader.updated('b', 2);
  await turn();
  assert.deepEqual(updates.at(-1), { ids: ['b'], error: false });
  assert.equal(publishedDate('2026-02-30'), '2026-02-30');
  loader.dispose();
});
