// Línea de tiempo por bot o tarea (#84), sin interfaz: filtro, páginas, turnos y ventana
// virtual con 5 000 entradas. `npm run test:unit` (node --test con los tipos borrados).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  CATEGORIES,
  TimelineSync,
  anchorAt,
  applyLive,
  categoriesOf,
  countByCategory,
  entriesForTarget,
  estimateHeight,
  filterEntries,
  isLong,
  layout,
  mergeOlder,
  scrollForAnchor,
  startsTurn,
  turnDurations,
  upsertEntry,
  visibleWindow,
  type TimelineCategory,
} from '../src/lib/timeline-view.ts';
import type { TimelineEntry } from '../src/lib/types.ts';

const TOTAL = 5000;
const PAGE = 100;

/** Entrada ficticia número `id`; el tipo rota para tener de todo. */
function entry(id: number): TimelineEntry {
  const base = { id, ts_ms: 1_000_000 + id * 250, bot_id: 'bot-1', turn_id: `t${Math.floor(id / 10)}` };
  switch (id % 7) {
    case 0:
      return { ...base, kind: 'message', message_id: `m${id}`, channel_id: 'c', author: { kind: 'human' }, text: `hola ${id}` } as TimelineEntry;
    case 1:
    case 2:
      return { ...base, kind: 'tool', tool: 'Bash', source: 'engine', args: 'ls', result: 'ok', duration_ms: 120 };
    case 3:
      return { ...base, kind: 'tool', tool: 'Bash', source: 'engine', args: 'false', result: 'mal', is_error: true };
    case 4:
      return { ...base, kind: 'state', state: 'working' } as TimelineEntry;
    case 5:
      return { ...base, kind: 'note', text: 'nota' };
    default:
      return { ...base, kind: 'error', message: 'falló' };
  }
}

const all = Array.from({ length: TOTAL }, (_, i) => entry(i + 1));

test('cambiar de bot oculta la actividad anterior antes de cargar el nuevo destino', () => {
  const previous = [entry(10)];
  assert.deepEqual(entriesForTarget(previous, 'bot:old', 'bot:new'), []);
  assert.equal(entriesForTarget(previous, 'bot:old', 'bot:old'), previous);
  assert.deepEqual(entriesForTarget([], 'bot:new', 'bot:new'), []);
});

/** Servidor falso: las últimas `limit` anteriores a `before`, como `bot_timeline`. */
function page(before?: number, limit = PAGE): { entries: TimelineEntry[]; next_before?: number } {
  const older = all.filter((e) => before === undefined || e.id < before);
  const entries = older.slice(-limit);
  return { entries, next_before: older.length > limit ? entries[0].id : undefined };
}

test('pagina hacia atrás hasta 5 000 entradas ordenadas y sin duplicados', () => {
  let p = page();
  let entries = p.entries;
  let pages = 1;
  while (p.next_before !== undefined) {
    p = page(p.next_before);
    entries = mergeOlder(p.entries, entries);
    pages++;
  }
  assert.equal(pages, TOTAL / PAGE);
  assert.equal(entries.length, TOTAL);
  for (let i = 1; i < entries.length; i++) assert.ok(entries[i - 1].id < entries[i].id);
  // Una página que se solapa con lo cargado no duplica nada.
  assert.equal(mergeOlder(page(4000).entries, entries).length, TOTAL);
});

test('una herramienta que termina en vivo durante la petición no pierde su resultado', () => {
  const pendingTool = (id: number): TimelineEntry => ({
    id,
    ts_ms: id,
    kind: 'tool',
    tool: 'Bash',
    source: 'engine',
    args: 'cargo test',
  });
  const done = (id: number): TimelineEntry => ({ ...pendingTool(id), result: 'ok', duration_ms: 900 });

  const result = (list: TimelineEntry[], id: number) => {
    const e = list.find((x) => x.id === id);
    return e?.kind === 'tool' ? e.result : 'no es una herramienta';
  };

  // Carga inicial: la foto de la página dice «pendiente»; durante la petición llegó el
  // resultado en vivo (id 100 en `liveDuring`): gana lo recibido en vivo.
  const snapshot = [...all.slice(0, 99), pendingTool(100)];
  const merged = mergeOlder(snapshot, [done(100)], new Set([100]));
  assert.equal(merged.length, 100);
  assert.equal(result(merged, 100), 'ok');
  const tool = merged.find((e) => e.id === 100);
  assert.ok(tool?.kind === 'tool' && tool.duration_ms === 900);

  // Paginación: igual con una página solapada más vieja.
  const loaded = [done(50), ...all.slice(50, 60)];
  const older = [...all.slice(40, 49), pendingTool(50)];
  const merged2 = mergeOlder(older, loaded, new Set([50]));
  assert.equal(result(merged2, 50), 'ok');
  assert.equal(merged2.length, new Set(merged2.map((e) => e.id)).size);

  // Una tanda en vivo que llega después de la página (aún en cola al fusionar) también gana.
  const later = applyLive(mergeOlder([pendingTool(100)], [], new Set([100])), [done(100)]);
  assert.equal(result(later, 100), 'ok');
});

test('sin nada en vivo durante la petición, la página trae el resultado que faltaba', () => {
  const pendingTool = (id: number): TimelineEntry => ({
    id,
    ts_ms: id,
    kind: 'tool',
    tool: 'Bash',
    source: 'engine',
    args: 'cargo test',
  });
  const done = (id: number): TimelineEntry => ({ ...pendingTool(id), result: 'ok', duration_ms: 900 });
  const result = (list: TimelineEntry[], id: number) => {
    const e = list.find((x) => x.id === id);
    return e?.kind === 'tool' ? e.result : 'no es una herramienta';
  };

  // Carga inicial: en memoria seguía pendiente (se perdió el evento de fin, p. ej. en una
  // desconexión, antes de pedir la página); la página trae la finalización.
  const merged = mergeOlder([...all.slice(0, 99), done(100)], [pendingTool(100)], new Set());
  assert.equal(merged.length, 100);
  assert.equal(result(merged, 100), 'ok');

  // Paginación: lo mismo con una página solapada.
  const loaded = [pendingTool(50), ...all.slice(50, 60)];
  const merged2 = mergeOlder([...all.slice(40, 49), done(50)], loaded, new Set());
  assert.equal(result(merged2, 50), 'ok');
  // 41–49 de la página y 50–60 de lo cargado, sin duplicar el 50.
  assert.equal(merged2.length, 20);

  // Si en vivo llegó otra entrada (no esa) durante la petición, esa sigue sin mandar.
  const merged3 = mergeOlder([...all.slice(40, 49), done(50)], loaded, new Set([55]));
  assert.equal(result(merged3, 50), 'ok');
});

test('cola por fotograma y peticiones de página: nunca vuelve una versión vieja', () => {
  const tool = (id: number, result?: string, ts = id): TimelineEntry => ({
    id,
    ts_ms: ts,
    kind: 'tool',
    tool: 'Bash',
    source: 'engine',
    args: 'cargo test',
    ...(result === undefined ? {} : { result }),
  });
  const result = (s: TimelineSync, id: number) => {
    const e = s.entries.find((x) => x.id === id);
    return e?.kind === 'tool' ? (e.result ?? 'pendiente') : 'falta';
  };

  // Evento en cola → petición → respuesta con la finalización → fotograma. La cola se aplica
  // al lanzar la petición, así que el fotograma no reaplica la versión pendiente vieja.
  for (const initial of [true, false]) {
    const s = new TimelineSync();
    if (!initial) {
      const seen = s.begin();
      s.page(seen, all.slice(50, 60));
    }
    s.live(tool(100));
    const seen = s.begin();
    s.page(seen, [...(initial ? [] : all.slice(40, 49)), tool(100, 'ok')]);
    s.flush();
    assert.equal(result(s, 100), 'ok', initial ? 'carga inicial' : 'paginación');
  }

  // Ya en memoria (v1); durante la petición llega v2 en vivo y aún está en cola; la página
  // trae una foto intermedia. Tras el fotograma queda v2, la más nueva.
  {
    const s = new TimelineSync();
    s.live(tool(100, 'v1'));
    s.flush();
    const seen = s.begin();
    s.live(tool(100, 'v2'));
    s.page(seen, [tool(100, 'foto')]);
    assert.equal(result(s, 100), 'v1', 'antes del fotograma, la página no pisa lo recibido');
    s.flush();
    assert.equal(result(s, 100), 'v2');
  }

  // Sin nada en vivo durante la petición, la página manda aunque haya una versión en memoria.
  {
    const s = new TimelineSync();
    s.live(tool(100));
    s.flush();
    const seen = s.begin();
    s.page(seen, [tool(100, 'ok')]);
    s.flush();
    assert.equal(result(s, 100), 'ok');
  }

  // Una petición abandonada deja de apuntar, y reset lo vacía todo.
  {
    const s = new TimelineSync();
    const seen = s.begin();
    s.abandon(seen);
    s.live(tool(1));
    assert.equal(seen.size, 0);
    assert.ok(s.dirty);
    s.reset();
    assert.ok(!s.dirty);
    assert.equal(s.entries.length, 0);
  }
});

test('con revisión del daemon gana siempre la mayor, llegue en el orden que llegue', () => {
  const tool = (id: number, rev: number, result?: string): TimelineEntry => ({
    id,
    ts_ms: id,
    rev,
    kind: 'tool',
    tool: 'Bash',
    source: 'engine',
    args: 'cargo test',
    ...(result === undefined ? {} : { result }),
  });
  const result = (s: TimelineSync, id: number) => {
    const e = s.entries.find((x) => x.id === id);
    return e?.kind === 'tool' ? (e.result ?? 'pendiente') : 'falta';
  };
  const pending = tool(100, 0);
  const done = tool(100, 1, 'ok');

  for (const initial of [true, false]) {
    const base = initial ? [] : all.slice(40, 49);
    const prime = (s: TimelineSync) => {
      if (!initial) s.page(s.begin(), all.slice(49, 60));
    };

    // Página con el resultado → evento pendiente viejo entregado tarde (durante la petición
    // o después) → fotograma: queda el resultado.
    for (const lateDuring of [true, false]) {
      const s = new TimelineSync();
      prime(s);
      const seen = s.begin();
      if (lateDuring) s.live(pending);
      s.page(seen, [...base, done]);
      if (!lateDuring) s.live(pending);
      s.flush();
      assert.equal(result(s, 100), 'ok', `página y luego evento viejo (${initial ? 'inicial' : 'paginación'}, ${lateDuring ? 'durante' : 'después'})`);
    }

    // Evento con el resultado → página con una foto vieja (pendiente) → fotograma.
    for (const flushFirst of [true, false]) {
      const s = new TimelineSync();
      prime(s);
      const seen = s.begin();
      s.live(done);
      if (flushFirst) s.flush();
      s.page(seen, [...base, pending]);
      s.flush();
      assert.equal(result(s, 100), 'ok', `evento y luego página vieja (${flushFirst ? 'aplicado' : 'en cola'})`);
    }

    // Ya en memoria pendiente; sin eventos, la página trae el resultado: gana la página.
    {
      const s = new TimelineSync();
      prime(s);
      s.live(pending);
      s.flush();
      s.page(s.begin(), [...base, done]);
      s.flush();
      assert.equal(result(s, 100), 'ok');
    }
  }

  // Directo: dos eventos desordenados en la misma tanda.
  assert.equal((applyLive([], [done, pending])[0] as { result?: string }).result, 'ok');
});

test('5 000 entradas en vivo por tandas y 50 páginas cuestan poco en total', () => {
  const t0 = performance.now();
  let entries: TimelineEntry[] = [];
  // Ráfagas de 25 por fotograma, con actualizaciones de entradas ya vistas mezcladas.
  for (let i = 0; i < TOTAL; i += 25) {
    const batch = all.slice(i, i + 25);
    if (i > 0) batch.push({ ...all[i - 1], ts_ms: 0 });
    entries = applyLive(entries, batch);
  }
  const live = performance.now() - t0;
  assert.equal(entries.length, TOTAL);
  // La última actualización (id 4975) se ha aplicado sin duplicar.
  assert.equal(entries[4974].id, 4975);
  assert.equal(entries[4974].ts_ms, 0);

  const t1 = performance.now();
  let p = page();
  let paged = p.entries;
  while (p.next_before !== undefined) {
    p = page(p.next_before);
    paged = mergeOlder(p.entries, paged);
  }
  const pages = performance.now() - t1;
  assert.equal(paged.length, TOTAL);
  // Cotas holgadas para CI; en local son unos pocos milisegundos.
  assert.ok(live < 250, `en vivo: ${live.toFixed(1)} ms`);
  assert.ok(pages < 250, `páginas: ${pages.toFixed(1)} ms`);
});

test('las entradas en vivo se añaden o actualizan sin duplicar', () => {
  const entries = all.slice(0, 10);
  assert.ok(upsertEntry(entries, entry(11)));
  const updated = { ...entry(5), ts_ms: 1 };
  assert.ok(!upsertEntry(entries, updated));
  assert.equal(entries[4], updated);
  const gap = all.slice(0, 3).concat(all.slice(5, 8));
  assert.ok(upsertEntry(gap, entry(4)));
  assert.deepEqual(gap.map((e) => e.id), [1, 2, 3, 4, 6, 7, 8]);
  assert.equal(entries.length, 11);
});

test('filtra por tipo, y una herramienta con error cuenta también como error', () => {
  const only = (...cats: TimelineCategory[]) => filterEntries(all, new Set(cats));
  assert.equal(only(...CATEGORIES).length, TOTAL);
  assert.ok(only('message').every((e) => e.kind === 'message'));
  assert.ok(only('error').every((e) => e.kind === 'error' || (e.kind === 'tool' && e.is_error)));
  assert.ok(only('state', 'task').every((e) => ['state', 'note'].includes(e.kind)));
  assert.equal(only().length, 0);
  const counts = countByCategory(all);
  assert.equal(only('tool').length, counts.tool);
  assert.equal(only('error').length, counts.error);
  assert.deepEqual(categoriesOf(entry(3)), ['tool', 'error']);
  // Con un filtro extra (p. ej. solo órdenes).
  assert.ok(filterEntries(all, new Set(CATEGORIES), (e) => e.kind === 'tool').every((e) => e.kind === 'tool'));
});

test('con 5 000 entradas solo se pintan unas decenas de filas', () => {
  const l = layout(all.length, (i) => estimateHeight(all[i]));
  const viewport = 800;
  const minHeight = Math.min(...all.map(estimateHeight));
  const bound = Math.ceil(viewport / minHeight) + 1 + 2 * 6;
  for (const scrollTop of [0, l.total / 3, l.total / 2, l.total - viewport, l.total + 500]) {
    const w = visibleWindow(l, scrollTop, viewport);
    const rendered = w.end - w.start;
    assert.ok(rendered > 0 && rendered <= bound, `${rendered} filas en ${scrollTop}`);
    assert.equal(w.top, l.offsets[w.start]);
    // Lo visible queda dentro de lo pintado.
    const top = Math.min(scrollTop, l.total);
    assert.ok(l.offsets[w.start] <= top);
  }
  // Abajo del todo se pinta la última entrada.
  assert.equal(visibleWindow(l, l.total - viewport, viewport).end, all.length);
});

test('filtrar y maquetar 5 000 entradas es rápido', () => {
  const t0 = performance.now();
  for (let round = 0; round < 20; round++) {
    const list = filterEntries(all, new Set<TimelineCategory>(round % 2 ? ['tool', 'error'] : CATEGORIES));
    const l = layout(list.length, (i) => estimateHeight(list[i]));
    visibleWindow(l, l.total / 2, 800);
  }
  const perRound = (performance.now() - t0) / 20;
  // Holgado para máquinas lentas de CI; en local es de un par de milisegundos.
  assert.ok(perRound < 50, `${perRound.toFixed(1)} ms por vuelta`);
});

test('la vista no se mueve al cargar anteriores, al filtrar ni al medir filas', () => {
  const loaded = all.slice(-1000);
  const l = layout(loaded.length, (i) => estimateHeight(loaded[i]));
  const scrollTop = l.offsets[300] + 10;
  const anchor = anchorAt(loaded, l, scrollTop);
  assert.deepEqual(anchor, { id: loaded[300].id, delta: 10 });
  // Página anterior: la misma fila sigue a 10 px del borde.
  const more = mergeOlder(all.slice(-1100, -1000), loaded);
  const l2 = layout(more.length, (i) => estimateHeight(more[i]));
  assert.equal(scrollForAnchor(more, l2, anchor!), l2.offsets[400] + 10);
  // Filas medidas más altas por encima: el ancla compensa.
  const l3 = layout(more.length, (i) => estimateHeight(more[i]) + (i < 400 ? 5 : 0));
  assert.equal(scrollForAnchor(more, l3, anchor!), l3.offsets[400] + 10);
  // Si el filtro la oculta, la siguiente que quede (sin desfase).
  const tools = filterEntries(more, new Set<TimelineCategory>(['tool']));
  const l4 = layout(tools.length, (i) => estimateHeight(tools[i]));
  const at = scrollForAnchor(tools, l4, anchor!);
  const i = tools.findIndex((e) => e.id >= anchor!.id);
  assert.equal(at, l4.offsets[i] + (tools[i].id === anchor!.id ? 10 : 0));
});

test('turnos: separador y duración', () => {
  const list = all.slice(0, 25);
  assert.ok(!startsTurn(list, 0));
  assert.ok(startsTurn(list, 9)); // id 10 abre t1
  assert.ok(!startsTurn(list, 10));
  const d = turnDurations(list);
  assert.equal(d.get('t1'), 9 * 250);
  assert.equal(d.get('t0'), 8 * 250);
});

test('los textos largos se pliegan', () => {
  assert.ok(!isLong('corto'));
  assert.ok(!isLong(undefined));
  assert.ok(isLong('x'.repeat(500)));
  assert.ok(isLong('a\nb\nc\nd\ne\nf\ng'));
});
