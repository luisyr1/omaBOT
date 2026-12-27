import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createServer } from './vite-server.ts';
import { approvalQuestionIds, applyApprovalExplanation, captureApprovalGroup, groupApprovals, respondToApprovalSelection } from '../src/lib/inbox.ts';
import type { ApprovalExplain, AttentionItem, Question } from '../src/lib/types.ts';

test('la tarjeta muestra primero el efecto y mantiene los avisos fuera del desplegable', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { default: Card } = await vite.ssrLoadModule('/src/lib/ApprovalExplain.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const low: ApprovalExplain = {
      tool: 'Bash', request: 'cat notas.txt', summary: 'Muestra el contenido de «notas.txt».',
      risk: 'low', effect: 'read', warnings: ['Aviso de prueba'],
    };
    const html = (explain: ApprovalExplain) => render(Card, { props: { explain } }).body;
    const opened = html(low);
    assert.match(opened, /<details open="">/);
    for (const text of ['Muestra el contenido', 'Solo lee', 'Aviso de prueba', '<details', 'Ver la petición y sus parámetros', 'cat notas.txt']) {
      assert.ok(opened.includes(text), text);
    }
    assert.ok(opened.indexOf('Muestra el contenido') < opened.indexOf('Solo lee'));
    assert.ok(opened.indexOf('Aviso de prueba') < opened.indexOf('<details'));
    assert.ok(opened.indexOf('Ver la petición y sus parámetros') < opened.indexOf('cat notas.txt'));
    const withDetail = html({ ...low, detail: '{"command":"cat notas.txt","timeout":3}' });
    assert.match(withDetail, /timeout/);

    const unknown: ApprovalExplain = {
      tool: 'Bash', request: 'programa-ficticio', summary: 'omaBOT no sabe explicar esta orden.',
      risk: 'medium', effect: 'unknown', unclassified: true,
      task_title: 'Revisa las notas', description: '<b>Texto literal del bot</b>',
    };
    const q = { id: 'primera', state: 'pending', explain: unknown } as Question;
    const initial = html(unknown);
    assert.match(initial, /<details open="">/);
    assert.match(initial, /Sin clasificar/);
    assert.match(initial, /&lt;b>Texto literal del bot&lt;\/b>/);
    assert.match(initial, /Lo dice el bot; omaBOT no lo ha comprobado/);
    assert.doesNotMatch(initial, /no sabe explicar|Según el bot/);
    assert.ok(initial.indexOf('Texto literal') < initial.indexOf('Sin clasificar'));
    assert.match(html({ ...low, description: 'Frase del bot' }), /Según el bot/);
    delete unknown.description;
    assert.match(html(unknown), /no sabe explicar/);
    assert.doesNotMatch(initial, /Explicación de IA/);
    applyApprovalExplanation([q], q.id, 'Muestra un argumento.');
    const late = html(unknown);
    assert.match(late, /Muestra un argumento/);
    assert.match(late, /Explicación de IA, orientativa/);
    assert.match(late, /Sin clasificar/);
    assert.match(late, /<details open="">/);
    assert.equal(q.explain?.effect, 'unknown');
    q.state = 'expired';
    applyApprovalExplanation([q], q.id, 'No debe aparecer.');
    assert.equal(q.explain?.ai_summary, 'Muestra un argumento.');
  } finally {
    await vite.close();
  }
});

test('el primer permiso conserva los avisos y la orden con rutas largas', async t => {
  const path = '/ejemplo/' + 'informe'.repeat(32) + '.txt';
  const explain: ApprovalExplain = {
    tool: 'Bash', request: `cat ${path} ⟦U+200B⟧ [oculto]`, summary: `Lee ${path}`,
    task_title: `Revisa ${path}`, effect: 'read', risk: 'low',
    warnings: [`Comprueba ${path}`, 'Hay caracteres ocultos.'], why: `Ruta fuera del proyecto: ${path}`,
    parts: [`cat ${path}`], touches: [path],
  };
  const vite = await createServer({
    configFile: false, plugins: [svelte({ emitCss: false })],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const { default: Card } = await vite.ssrLoadModule('/src/lib/ApprovalExplain.svelte');
  const { render } = await vite.ssrLoadModule('svelte/server');
  const { head, body } = render(Card, { props: { explain, showSummary: false } });
  assert.match(head, /<style/);
  assert.match(body, /<mark[^>]*>⟦U\+200B⟧<\/mark>/);
  assert.ok(body.includes('[oculto]'));

  // El marco mantiene el ancho exacto aunque Chromium imponga una ventana mínima.
  for (const width of [480, 1280]) await t.test(`Chromium a ${width} px`, async t => {
    const profile = await mkdtemp(join(tmpdir(), 'ob-'));
    t.after(() => rm(profile, { recursive: true, force: true }));
    const frame = `<!doctype html>${head}<body>${body}<script>
      const get = selector => document.querySelector(selector);
      const errors = [];
      function check(selector, text) {
        const el = get(selector);
        if (!el.offsetHeight || el.innerText !== text || el.scrollWidth > el.clientWidth ||
            el.scrollHeight > el.clientHeight || el.getBoundingClientRect().right > innerWidth)
          errors.push(selector);
      }
      if (innerWidth !== ${width} || !get('details').open) errors.push('inicio');
      check('.head span', 'Solo lee');
      check('.risk', 'Riesgo bajo');
      check('.context', '${explain.task_title}');
      check('.warnings li', '⚠ ${explain.warnings![0]}');
      check('.warnings li:last-child', '⚠ ${explain.warnings![1]}');
      check('.request', '${explain.request}');
      check('.parts li', '${explain.parts![0]}');
      check('.touches code', '${path}');
      check('.why', 'Por qué pregunta: ${explain.why}');
      parent.document.title = errors.join(', ') || 'correcto';
    </script>`;
    const page = `<!doctype html><iframe width="${width}" height="800"
      srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`;
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      `--user-data-dir=${profile}`, 'data:text/html;charset=utf-8,' + encodeURIComponent(page),
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'correcto');
  });
});

test('las aprobaciones sin clasificar nunca agrupan sus tarjetas', () => {
  const q = {
    approval: { action: 'tool:Bash', scope: 'programa-ficticio' },
    explain: { unclassified: true },
  } as Question;
  const items = ['uno', 'dos'].map((key) => ({ key, kind: 'approval' }) as AttentionItem);
  assert.equal(groupApprovals(items, () => q).length, 2);
});

test('solo agrupa aprobaciones iguales del mismo turno identificado', () => {
  const makeQuestion = (turn_id?: string, bot_id = 'bot-a') => ({
    bot_id,
    approval: { action: 'tool:Bash', scope: 'cargo test' },
    explain: turn_id ? { turn_id } : undefined,
  }) as Question;
  const items = ['una', 'misma', 'otra', 'otro-bot', 'antigua'].map((key) =>
    ({ key, kind: 'approval', ref_id: key, bot_id: key === 'otro-bot' ? 'bot-b' : 'bot-a' }) as AttentionItem);
  const questions = new Map([
    ['una', makeQuestion('turno-a')],
    ['misma', makeQuestion('turno-a')],
    ['otra', makeQuestion('turno-b')],
    ['otro-bot', makeQuestion('turno-a', 'bot-b')],
    ['antigua', makeQuestion()],
  ]);
  const groups = groupApprovals(items, (item) => ({ ...questions.get(item.key)!, id: item.key }));
  assert.deepEqual(groups.map((g) => [g.lead.key, g.rest.map((item) => item.key)]), [
    ['una', ['misma']],
    ['otra', []],
    ['otro-bot', []],
    ['antigua', []],
  ]);
});

test('una llegada entre la tarjeta y el clic queda pendiente y visible', async () => {
  const lead = { key: 'lead', kind: 'approval', ref_id: 'pregunta-a', title: 'cargo test' } as AttentionItem;
  const rest = { key: 'rest', kind: 'approval', ref_id: 'pregunta-b', title: 'cargo test' } as AttentionItem;
  const later = { key: 'later', kind: 'approval', ref_id: 'pregunta-c', title: 'cargo test' } as AttentionItem;
  const questions = new Map(
    ['pregunta-a', 'pregunta-b', 'pregunta-c'].map((id) => [id, { id, explain: { groupable: true } } as Question]),
  );
  const shown = captureApprovalGroup([lead, rest], (item) => questions.get(item.ref_id ?? ''));
  const pending = new Set(['pregunta-a', 'pregunta-b', 'pregunta-c']);
  const submitted: string[][] = [];

  // La tercera petición llega tras pintar la tarjeta, antes de pulsar «Aprobar las 2».
  const visibleAfterArrival = captureApprovalGroup([lead, rest, later], (item) => questions.get(item.ref_id ?? ''));
  assert.deepEqual(visibleAfterArrival.ids, ['pregunta-a', 'pregunta-b', 'pregunta-c']);
  assert.equal(shown.groupable, true);
  // La explicación local desaparece tras pintar la tarjeta; sigue usándose la selección y
  // la elegibilidad que correspondían a esa tarjeta, y el daemon conserva el veto definitivo.
  questions.delete('pregunta-b');
  const { answered, unapplied } = await respondToApprovalSelection(shown.ids, shown.labels, shown.groupable, true, 'Sí', async (ids) => {
    submitted.push([...ids]);
    ids.forEach((id) => pending.delete(id));
    return [{ id: 'pregunta-a' } as Question, { id: 'pregunta-b' } as Question];
  }, async (id) => {
    submitted.push([id]);
    pending.delete(id);
    return { id } as Question;
  });

  assert.deepEqual(submitted, [['pregunta-a', 'pregunta-b']]);
  assert.deepEqual([...pending], ['pregunta-c']);
  assert.deepEqual(unapplied, []);

  // «Aprobar esta» se liga a una selección individual aunque el grupo cambie antes del clic.
  const single = captureApprovalGroup([lead], (item) => questions.get(item.ref_id ?? ''));
  await respondToApprovalSelection(single.ids, single.labels, single.groupable, true, 'Sí', async (ids) => {
    submitted.push([...ids]);
    return ids.map((id) => ({ id }) as Question);
  }, async (id) => {
    submitted.push([id]);
    return { id } as Question;
  });
  assert.deepEqual(submitted.at(-1), ['pregunta-a']);
  assert.deepEqual(answered.map((q) => q.id), ['pregunta-a', 'pregunta-b']);
});

test('el atajo de teclado envía toda la selección visible y nombra la caducada', async () => {
  const makeItem = (key: string, id: string) => ({ key, kind: 'approval', ref_id: id, title: 'cargo test' }) as AttentionItem;
  const items = [makeItem('a', 'pregunta-a'), makeItem('b', 'pregunta-b'), makeItem('c', 'pregunta-c')];
  const questions = new Map(items.map((item) => [item.ref_id!, { id: item.ref_id!, explain: { groupable: true } } as Question]));
  const shown = captureApprovalGroup(items, (item) => questions.get(item.ref_id ?? ''));
  const pending = new Set(shown.ids);
  const expired = 'pregunta-b';
  pending.delete(expired);
  const { answered, unapplied } = await respondToApprovalSelection(shown.ids, shown.labels, shown.groupable, false, 'No', async (ids) => {
    assert.deepEqual(ids, ['pregunta-a', 'pregunta-b', 'pregunta-c']);
    return ids.filter((id) => id !== expired).map((id) => {
      pending.delete(id);
      return { id } as Question;
    });
  }, async (id) => ({ id }) as Question);

  assert.deepEqual(answered.map((q) => q.id), ['pregunta-a', 'pregunta-c']);
  assert.deepEqual(unapplied, ['cargo test (solicitud egunta-b)']);
  assert.deepEqual([...pending], []);
});

test('solo cuentan los acuses distintos de la selección y la sesión se limita a la primera', async () => {
  const sent: string[] = [];
  const sendOne = async (id: string, _answer: string, grant: boolean) => {
    assert.ok(grant);
    sent.push(id);
    return { id } as Question;
  };
  const result = await respondToApprovalSelection(['a', 'b'], {}, true, true, 'Sí',
    async () => ['a', 'a', 'otra'].map(id => ({ id }) as Question), sendOne);
  assert.deepEqual(result.answered.map(q => q.id), ['a']);
  assert.deepEqual(result.unapplied, ['b']);
  await respondToApprovalSelection(['a', 'b'], {}, true, true, 'Sí',
    async () => assert.fail('la sesión no se concede en grupo'), sendOne, true);
  assert.deepEqual(sent, ['a']);
});

test('si falla la conexión, el handler identifica las solicitudes cuyo resultado es incierto', async () => {
  const items = ['pregunta-a', 'pregunta-b'].map((id) => ({ key: id, kind: 'approval', ref_id: id, title: 'cargo test' }) as AttentionItem);
  const questions = new Map(items.map((item) => [item.ref_id!, { id: item.ref_id!, explain: { groupable: true } } as Question]));
  const shown = captureApprovalGroup(items, (item) => questions.get(item.ref_id ?? ''));

  await assert.rejects(
    respondToApprovalSelection(shown.ids, shown.labels, shown.groupable, true, 'Sí', async () => {
      throw new Error('sin conexión');
    }, async (id) => ({ id }) as Question),
    /pueden seguir pendientes: «cargo test \(solicitud egunta-a\)», «cargo test \(solicitud egunta-b\)»/,
  );
});
