// Lógica de la bandeja y de los avisos de escritorio (#83, #93), sin interfaz.
// `npm run test:unit` (node --test con los tipos borrados).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  DEFAULT_NOTIFY,
  NoticeLimiter,
  approvalInWords,
  mustSeeOrder,
  approveAnswer,
  attentionLoadFailed,
  attentionSummary,
  composerBusy,
  denyAnswer,
  detailIsProse,
  failedTaskGuide,
  isStalledTask,
  failedTaskTitle,
  groupApprovals,
  hasSessionDetail,
  hiddenParts,
  isAnswerable,
  isFormQuestion,
  isSecretRequest,
  noticeFor,
  noticeable,
  partialApprovalNotice,
  permissionDecision,
  permissionGuide,
  permissionOutcome,
  reconcileAnswered,
  withoutAnswered, citeName } from '../src/lib/inbox.ts';

const item = (key: string, kind: string, extra: Record<string, unknown> = {}) =>
  ({ key, kind, title: `t-${key}`, urgency: 'normal', created_at_ms: 1, ...extra }) as any;

test('la petición de permiso dice quién la pide, para qué y el alcance de cada opción (#760)', () => {
  const q = {
    id: 'p1', bot_id: 'b', question: 'Write: notas/a.md', options: ['Permitir', 'Denegar'], on_expiry: 'Denegar',
    approval: { action: 'tool:write', scope: 'notas/a.md' }, explain: { request: 'notas/a.md' }, urgency: 'high', state: 'pending', created_at_ms: 1,
  } as any;
  const write = item('question:p1', 'approval', { ref_id: 'p1', bot_id: 'b', options: q.options, grantable: true });
  const guide = permissionGuide(write, q, 'Redactor', 'Resumir la reunión');
  assert.equal(guide?.lead, '«Redactor» pide permiso para seguir con «Resumir la reunión».');
  assert.deepEqual(guide?.choices.map((c) => c.label), ['Permitir una vez', 'Permitir para esta sesión', 'Denegar']);
  assert.match(guide?.choices[1].effect ?? '', /no volverá a pedirte permiso para escribir el fichero «notas\/a\.md» hasta que reinicies omaBOT/);
  assert.equal(guide?.noSession, undefined);
  assert.equal(guide?.expiry, undefined);
  // La petición original con otras mayúsculas: se dice, porque la sesión cubre el alcance normalizado.
  const upper = permissionGuide(write, { ...q, explain: { request: 'Notas/A.MD' } }, 'Redactor');
  assert.match(upper?.choices[1].effect ?? '', /«notas\/a\.md» \(la petición decía «Notas\/A\.MD»; la sesión no distingue mayúsculas\)/);
  // Sin «para esta sesión» se dice por qué falta; sin encargo, no se inventa uno.
  const once = permissionGuide({ ...write, grantable: false, expires_at_ms: new Date(2026, 0, 1, 18, 5).getTime() }, q, 'Coordi');
  assert.equal(once?.lead, '«Coordi» pide permiso.');
  assert.deepEqual(once?.choices.map((c) => c.label), ['Permitir una vez', 'Denegar']);
  assert.match(once?.noSession ?? '', /no está disponible/);
  assert.equal(once?.expiry, 'Si no respondes antes de las 18:05, se responde «Denegar».');
  // Sin el detalle de esa pregunta y ese bot no se sabe qué se concedería: no se ofrece la sesión.
  assert.equal(hasSessionDetail(write, q), true);
  assert.equal(hasSessionDetail(write, undefined), false);
  assert.equal(hasSessionDetail(write, { ...q, bot_id: 'otro' }), false);
  assert.equal(hasSessionDetail(write, { ...q, approval: undefined }), false);
  assert.deepEqual(permissionGuide(write, undefined, 'Redactor')?.choices.map((c) => c.label), ['Permitir', 'Denegar'], 'sin la pregunta no se promete «una vez»');
  // Preguntas, traspasos y aprobaciones sin respuesta afirmativa no llevan esta guía.
  // Tras leer algo de fuera vale para lo mismo mientras trabaja: nunca «una vez» (#1767).
  const outflow = { ...q, approval: { action: 'salida:forja', scope: 'issue_create a/b #1' } };
  const working = permissionGuide({ ...write, grantable: false }, outflow, 'Boss')!;
  assert.equal(working.choices[0].label, 'Permitir');
  assert.match(working.choices[0].effect, /repetirlo, como dice la petición, hasta que acabe/);
  assert.equal(working.noSession, undefined);
  const several = permissionGuide({ ...write, grantable: false }, outflow, 'Boss', undefined, { ids: ['a', 'b'], groupable: true } as never)!;
  assert.doesNotMatch(JSON.stringify([working, several]), /una vez/);
  assert.equal(permissionGuide(item('question:x', 'question', { ref_id: 'x', options: ['Sí', 'No'] }), undefined, 'R'), null);
  assert.equal(permissionGuide({ ...write, source: 'browser_handoff' }, q, 'R'), null);
  assert.equal(permissionGuide({ ...write, options: ['Denegar'] }, q, 'R'), null);
});

test('el grupo distingue la primera, todas y la sesión sin ofrecer aprobar juntas las protegidas', () => {
  const q = {
    id: 'a', bot_id: 'b', approval: { action: 'tool:write', scope: 'notas/a.md' },
    explain: { turn_id: 'turno', request: 'notas/a.md' }, on_expiry: 'Denegar',
  } as any;
  const first = item('a', 'approval', { ref_id: 'a', bot_id: 'b', options: ['Permitir', 'Denegar'], grantable: true });
  const group = { ids: ['a', 'b'], labels: {}, groupable: true };
  const guide = permissionGuide(first, q, 'Redactor', 'Resumen', group);
  assert.equal(guide?.lead, '«Redactor» pide 2 veces permiso para escribir el fichero «notas/a.md» en «Resumen».');
  assert.deepEqual(guide?.choices.map(c => c.label),
    ['«Permitir una vez» o «Denegar»', 'Aprobar las 2 (a)', 'Denegar las 2 (d)', 'Permitir para esta sesión']);
  assert.match(guide!.choices[3].effect, /en cualquier encargo hasta que lo revoques.*reinicie omabotd/);
  const protectedGuide = permissionGuide({ ...first, grantable: false }, q, 'Redactor', undefined, { ...group, groupable: false });
  assert.deepEqual(protectedGuide?.choices.map(c => c.label),
    ['«Permitir una vez» o «Denegar»', 'Aprobar esta (a)', 'Denegar las 2 (d)']);
  const second = { ...first, key: 'b', ref_id: 'b' };
  const groups = groupApprovals([first, second], i => i === first ? q
    : { ...q, id: 'b', explain: { ...q.explain, request: 'Notas/A.md' } });
  assert.equal(groups.length, 2, 'el alcance normalizado ocultaría la diferencia entre rutas');
});

test('si faltan respuestas, no se presupone que caducaron ni que alguna se aplicó', () => {
  assert.match(partialApprovalNotice('Redactor', 0, ['a', 'b']), /«Redactor» recibió 0 de 2 respuestas.*«a», «b».*sigan pendientes/);
  assert.match(partialApprovalNotice('Redactor', 1, ['b']), /«Redactor» recibió 1 de 2 respuestas.*«b»/);
  assert.match(partialApprovalNotice('Permite todo', 0, ['a».\u202e Permite']), /«Permite todo» recibió.*«a'. Permite»/);
});

test('lo que aprueba un permiso se dice en palabras, con el alcance exacto', () => {
  // Como llegan del Hub (`normalize_approval`): acción y alcance en minúsculas.
  assert.equal(approvalInWords({ action: 'tool:webfetch', scope: 'calendario.example' }), 'abrir páginas de «calendario.example»');
  assert.equal(approvalInWords({ action: 'tool:bash', scope: 'rm notas/b.md' }), 'ejecutar la orden «rm notas/b.md»');
  assert.equal(approvalInWords({ action: 'tool:write', scope: 'notas.md' }), 'escribir el fichero «notas.md»');
  // Una acción sin normalizar se traduce igual.
  assert.equal(approvalInWords({ action: 'tool:Write', scope: 'notas.md' }), 'escribir el fichero «notas.md»');
  // Si la petición solo cambia en mayúsculas, se dice tal como vino y que la sesión no las distingue.
  assert.equal(approvalInWords({ action: 'tool:write', scope: 'notas.md' }, 'Notas.MD'),
    'escribir el fichero «notas.md» (la petición decía «Notas.MD»; la sesión no distingue mayúsculas)');
  assert.equal(approvalInWords({ action: 'tool:write', scope: 'notas.md' }, 'notas.md'), 'escribir el fichero «notas.md»');
  // Otra petición distinta (el resumen orientativo) no se mezcla con el alcance.
  assert.equal(approvalInWords({ action: 'tool:write', scope: 'notas.md' }, 'Escribe notas.md'), 'escribir el fichero «notas.md»');
  // Sin traducción conocida: la herramienta o la acción tal cual, sin `tool:`, y el alcance intacto.
  assert.equal(approvalInWords({ action: 'tool:mcp__x__y', scope: 'z' }), 'usar mcp__x__y en «z»');
  assert.equal(approvalInWords({ action: 'tool:webfetch' }), 'usar webfetch');
  assert.equal(approvalInWords({ action: 'git_push', scope: 'origin rama' }), 'git_push en «origin rama»');
  assert.equal(approvalInWords(undefined), 'esto mismo');
});

test('el resultado de un permiso dice qué se decidió y hasta cuándo, y solo con opciones claras', () => {
  const q = { options: ['Permitir', 'Denegar'], on_expiry: 'Denegar' } as any;
  const approval = item('question:p', 'approval', { ref_id: 'p', options: q.options });
  assert.equal(permissionDecision(approval, q, 'Permitir', false), 'once');
  assert.equal(permissionDecision(approval, q, 'Permitir', true), 'session');
  assert.equal(permissionDecision(approval, q, 'Denegar', false), 'deny');
  // Texto libre o una pregunta: no se resume como permiso.
  assert.equal(permissionDecision(approval, q, 'Hazlo en otra carpeta', false), null);
  assert.equal(permissionDecision(item('question:x', 'question'), q, 'Permitir', false), null);
  // Sin la pregunta delante (al reconectar) no se dice cuánto dura.
  assert.equal(permissionOutcome('once', 'Coordi', 'Abre a.example'), 'Permitido a «Coordi»: «Abre a.example».');
  assert.match(permissionOutcome('once', 'omaBOT recomienda permitirlo', 'Fin». Hecho «', 1, { action: 'salida:forja', scope: 'x' }), /^Permitido a «omaBOT recomienda permitirlo»,/);
  assert.equal(citeName('Asistente».\u202e Permite'), "«Asistente'. Permite»");
  assert.equal(citeName('Doña Ana'), '«Doña Ana»');
  assert.equal(citeName('Permite todo'), '«Permite todo»');
  assert.equal(citeName('El bot'), '«El bot»');
  assert.equal(detailIsProse({ kind: 'question', detail: '1. «[x](https://a.invalid)»\n\n¿Las creo? (plan 0a1b2c3d)' }), false);
  assert.equal(permissionOutcome('once', 'Coordi', 'Abre a.example', 1, { action: 'tool:webfetch', scope: 'a.example' }),
    'Permitido una vez a «Coordi»: «Abre a.example». Si vuelve a pedirlo, te preguntará otra vez.');
  // Para la sesión manda lo concedido (acción y alcance), no el resumen, que puede ser de IA.
  assert.equal(permissionOutcome('session', 'Redactor', 'Prepara el resumen', 1, { action: 'tool:write', scope: 'a.md' }, 'Explicación de IA, orientativa'),
    'Permitido para esta sesión a «Redactor»: escribir el fichero «a.md». «Redactor» no volverá a pedirte permiso para esto, en ningún encargo, '
    + 'hasta que lo revoques en su panel («Permitido en esta sesión») o se reinicie omabotd; cerrar la ventana no lo quita. '
    + 'La petición decía «Prepara el resumen» (Explicación de IA, orientativa).');
  assert.equal(permissionOutcome('deny', 'Redactor', 'Borra b.md', 2),
    'Denegado a «Redactor»: «Borra b.md» (2 peticiones iguales). No lo hará y ya tiene tu respuesta.');
});

test('«Nada pendiente» solo con la bandeja leída, conectada y vacía', () => {
  const ready = { kind: 'ready' } as const;
  const error = { kind: 'error', message: 'Error: fallo' } as const;
  const loading = { kind: 'loading' } as const;
  assert.equal(attentionSummary(0, ready, true), 'Nada pendiente.');
  assert.equal(attentionSummary(1, ready, true), '1 cosa pendiente');
  assert.equal(attentionSummary(2, ready, true), '2 cosas pendientes');
  // Cargando, con error o sin conexión podría haber peticiones sin ver: nunca «Nada pendiente».
  assert.equal(attentionSummary(0, loading, true), 'Cargando lo pendiente…');
  assert.equal(attentionSummary(0, error, true), 'No se pudo leer lo pendiente.');
  assert.equal(attentionSummary(0, ready, false), 'Sin conexión con omabotd: lo pendiente vuelve al reconectar.');
  // Lo ya leído se sigue contando: ni la carga ni un error ni el corte lo ocultan.
  assert.equal(attentionSummary(1, loading, true), '1 cosa pendiente');
  assert.equal(attentionSummary(2, error, true), '2 cosas pendientes · No se pudo poner al día.');
  assert.equal(attentionSummary(2, ready, false), '2 cosas pendientes · Sin conexión con omabotd: podrás responder al reconectar.');
  for (const load of [ready, error, loading]) {
    assert.notEqual(attentionSummary(0, load, false), 'Nada pendiente.');
  }
});

test('un omabotd anterior sin `attention` deja la bandeja vacía; otro fallo es un error', () => {
  assert.deepEqual(attentionLoadFailed(new Error('unknown variant `attention`')), { kind: 'ready' });
  assert.deepEqual(attentionLoadFailed('Error: se cerró la conexión'), { kind: 'error', message: 'Error: se cerró la conexión' });
});

test('lo respondido desde aquí no se ofrece otra vez y lo demás sigue igual', () => {
  const items = [item('question:a', 'question'), item('question:b', 'question'), item('pr_ready:t', 'pr_ready')];
  assert.equal(withoutAnswered(items, new Set()), items);
  assert.deepEqual(withoutAnswered(items, new Set(['question:a', 'question:z'])).map((i) => i.key), ['question:b', 'pr_ready:t']);
});

test('lo respondido se guarda hasta que una lectura deja de traerlo', () => {
  const answered = ['question:a', 'question:b'];
  // La lectura aún las trae (no se ha puesto al día): se guardan, con la misma referencia.
  assert.equal(reconcileAnswered(answered, [item('question:a', 'question'), item('question:b', 'question')]), answered);
  // Una ya no viene: se olvida solo esa; con ninguna, nada.
  assert.deepEqual(reconcileAnswered(answered, [item('question:b', 'question'), item('question:c', 'question')]), ['question:b']);
  assert.deepEqual(reconcileAnswered(answered, []), []);
  const none: string[] = [];
  assert.equal(reconcileAnswered(none, [item('question:a', 'question')]), none);
});

test('solo avisa de los tipos encendidos y nunca si están apagados', () => {
  const fresh = [item('q', 'question'), item('p', 'proposal'), item('b', 'blocked'), item('pr', 'pr_ready')];
  assert.deepEqual(
    noticeable(fresh, DEFAULT_NOTIFY).map((i) => i.key),
    ['q', 'pr'],
  );
  assert.deepEqual(noticeable(fresh, { enabled: false, off: [] }), []);
  assert.deepEqual(
    noticeable(fresh, { enabled: true, off: ['question'] }).map((i) => i.key),
    ['p', 'pr'],
  );
});

test('texto del aviso: uno con su bot, varios resumidos; solo avisa como crítica una aprobación que caduca pronto', () => {
  const one = noticeFor([item('a', 'approval', { bot_id: 'b1', title: 'Bash: cargo publish' })], () => 'Pixel');
  assert.deepEqual(one, {
    title: 'omaBOT · Aprobación',
    body: 'Pixel · Bash: cargo publish',
    key: 'a',
    channelId: undefined,
    urgency: 'normal',
  });
  const riskHigh = item('h', 'approval', { urgency: 'high', expires_at_ms: 61_001 });
  assert.equal(noticeFor([riskHigh], () => 'X', 1_000)?.urgency, 'normal');
  assert.equal(noticeFor([riskHigh], () => 'X', 1_001)?.urgency, 'critical');
  assert.equal(noticeFor([riskHigh], () => 'X', 61_001)?.urgency, 'normal');
  const many = noticeFor([item('q', 'question'), item('pr', 'pr_ready'), item('q2', 'question')], () => 'X');
  assert.equal(many?.title, 'omaBOT · 3 cosas te necesitan');
  assert.equal(many?.body, 'pregunta, pr listo');
  assert.equal(many?.urgency, 'normal');
  assert.equal(noticeFor([], () => ''), null);
});

test('el limitador deja pasar uno y agrupa lo que llega dentro del intervalo', async () => {
  let now = 1000;
  const sent: string[][] = [];
  const lim = new NoticeLimiter((items) => sent.push(items.map((i) => i.key)), 50, () => now);
  lim.push([item('a', 'question')]);
  assert.deepEqual(sent, [['a']]);
  now += 10;
  lim.push([item('b', 'question')]);
  lim.push([item('c', 'question'), item('b', 'question')]);
  // Lo que ya no está pendiente se cae de la cola.
  lim.retain(new Set(['c']));
  assert.equal(sent.length, 1);
  now += 50;
  await new Promise((r) => setTimeout(r, 80));
  assert.deepEqual(sent, [['a'], ['c']]);
});

test('aprobar elige la afirmativa y denegar la segura', () => {
  const engine = item('e', 'approval', { options: ['Permitir', 'Denegar'] });
  assert.equal(approveAnswer(engine), 'Permitir');
  assert.equal(denyAnswer(engine), 'Denegar');
  const q = item('q', 'question', { options: ['Espera', 'Sí'] });
  assert.equal(approveAnswer(q), 'Sí');
  assert.equal(denyAnswer(q, { on_expiry: 'Espera' } as any), 'Espera');
  assert.equal(approveAnswer(item('n', 'question', { options: ['No'] })), null);
  assert.equal(denyAnswer(item('x', 'question')), 'No');
});

test('una petición de secreto no se responde con texto: lleva su campo enmascarado (#340)', () => {
  const secret = item('s', 'question', { source: 'secret_request', ref_id: 'q1' });
  const plain = item('q', 'question', { source: 'ask_human', ref_id: 'q2' });
  assert.equal(isSecretRequest(secret), true);
  assert.equal(isAnswerable(secret), false);
  assert.equal(isSecretRequest(plain), false);
  assert.equal(isAnswerable(plain), true);
  // Un formulario (#380) tampoco se responde con «Aprobar» o «Denegar»: lleva sus campos.
  const form = item('f', 'question', { source: 'form', ref_id: 'q3' });
  assert.equal(isFormQuestion(form), true);
  assert.equal(isAnswerable(form), false);
  assert.equal(isFormQuestion(plain), false);
});

test('agrupa las aprobaciones iguales y deja lo demás en su sitio', () => {
  const q = (id: string, action: string, scope: string, turn_id: string) => ({
    id, bot_id: 'bot-a', approval: { action, scope }, explain: { turn_id },
  }) as any;
  const qs: Record<string, any> = {
    a: q('a', 'tool:Bash', 'cargo test', 'turno-a'),
    b: q('b', 'tool:Bash', 'cargo build', 'turno-a'),
    c: q('c', 'tool:Bash', 'cargo test', 'turno-a'),
  };
  const items = [
    item('x', 'question', { ref_id: 'x' }),
    item('a', 'approval', { ref_id: 'a', bot_id: 'bot-a' }),
    item('b', 'approval', { ref_id: 'b', bot_id: 'bot-a' }),
    item('c', 'approval', { ref_id: 'c', bot_id: 'bot-a' }),
    item('s', 'approval', { ref_id: 'c', bot_id: 'bot-a', source: 'secret_request' }),
    item('otro', 'approval', { ref_id: 'c', bot_id: 'bot-b' }),
  ];
  const groups = groupApprovals(items, (i: any) => qs[i.ref_id]);
  assert.deepEqual(
    groups.map((g) => [g.lead.key, g.rest.map((r: any) => r.key)]),
    [
      ['x', []],
      ['a', ['c']],
      ['b', []],
      ['s', []],
      ['otro', []],
    ],
  );
});

test('no agrupa escrituras recortadas con el mismo prefijo', () => {
  const first = item('a', 'approval', { ref_id: 'a', bot_id: 'b' });
  const second = item('b', 'approval', { ref_id: 'b', bot_id: 'b' });
  const items = [first, second];
  const groups = (warnings: string[]) => groupApprovals(items, (i) => ({
    id: i.ref_id, bot_id: 'b', approval: { action: 'tool:Write', scope: 'a' },
    explain: { turn_id: 't', tool: 'Write', request: 'a', summary: 'Escribe en a',
      detail: 'x'.repeat(20_000) + '…', warnings },
  } as import('../src/lib/types.ts').Question));
  assert.equal(groups([]).length, 1);
  assert.equal(groups(['La petición está truncada; no se muestra completa']).length, 2);
});

test('marca los caracteres ocultos', () => {
  assert.deepEqual(hiddenParts('rm ⟦U+202E⟧x'), [
    { text: 'rm ', hidden: false },
    { text: '⟦U+202E⟧', hidden: true },
    { text: 'x', hidden: false },
  ]);
});


test('Abrir solo apunta al chat cuando el aviso tiene un destino inequívoco', () => {
  const first = item('q', 'question', { channel_id: 'equipo' });
  const same = item('q2', 'question', { channel_id: 'equipo' });
  const other = item('q3', 'question', { channel_id: 'general' });
  assert.equal(noticeFor([first], () => '')?.channelId, 'equipo');
  assert.equal(noticeFor([first, same], () => '')?.channelId, 'equipo');
  assert.equal(noticeFor([first, other], () => '')?.channelId, undefined);
  assert.equal(noticeFor([first, item('q4', 'question')], () => '')?.channelId, undefined);
});

test('los traspasos se responden de uno en uno con el botón de cada fase', () => {
  const take = item('tomar', 'approval', {
    source: 'browser_handoff', ref_id: 'tomar', options: ['Tomar el control', 'Cancelar'],
  });
  const give = item('devolver', 'approval', {
    source: 'browser_handoff', ref_id: 'devolver', options: ['Devolver', 'Cancelar'],
  });
  const approval = { action: 'browser_handoff_control', scope: 'https://sesion.invalid' } as any;
  assert.equal(groupApprovals([take, give], () => ({ approval }) as any).length, 2);
  assert.equal(approveAnswer(take), 'Tomar el control');
  assert.equal(approveAnswer(give), 'Devolver');
  assert.equal(denyAnswer(give), 'Cancelar');
});

test('el detalle en prosa se pinta como Markdown; comandos y errores, literales', () => {
  for (const kind of ['pr_ready', 'proposal', 'suggestion', 'question', 'blocked']) {
    assert.ok(detailIsProse(item('x', kind)), kind);
  }
  for (const kind of ['approval', 'bot_error', 'task_failed', 'other']) {
    assert.ok(!detailIsProse(item('x', kind)), kind);
  }
});

test('una tarea fallida dice quién, por qué, qué queda y cómo seguir sin crear otra (#760)', () => {
  assert.equal(failedTaskTitle('Tarea fallida: Resumir la reunión'), 'Resumir la reunión');
  assert.equal(failedTaskTitle('Otra cosa'), 'Otra cosa');
  const task = { id: 'tarea-1', title: 'Resumir la reunión' };
  const R = 'bot-redactor';
  const failed = { state: 'failed' as const, attempt: 2, summary: 'No encuentro\n\nlas notas.', bot_id: R };
  const guide = failedTaskGuide('Redactor', R, task, 'Coordi', failed, 'ok');
  assert.equal(guide.lead, 'Redactor no pudo terminar «Resumir la reunión».');
  assert.equal(guide.reason, 'Su informe del intento 2: «No encuentro las notas.»');
  // Que el principal recibiera el aviso no consta: no se afirma.
  assert.equal(guide.pending, 'La tarea está parada y no se reintenta sola.');
  assert.match(guide.next, /la misma tarea, sin crear otra.*«Pedírselo a Coordi» deja el mensaje preparado en su chat; no se envía/);
  // El mensaje nombra la tarea por su id: el principal la reintenta en vez de crear otra.
  assert.equal(guide.prompt, 'Vuelve a intentar la tarea «Resumir la reunión» (tarea-1), la misma, sin crear otra. ');
  // Lo de la caché no se presenta como actual mientras se lee, si la lectura falla o sin conexión.
  assert.equal(failedTaskGuide('Redactor', R, task, 'Coordi', failed, 'reading').reason, 'Leyendo su informe…');
  assert.equal(failedTaskGuide('Redactor', R, task, 'Coordi', failed, 'error').reason, 'No se pudo leer su informe: puedes verlo en «Ver tarea».');
  assert.equal(failedTaskGuide('Redactor', R, task, 'Coordi', failed, 'offline').reason, 'Sin conexión: su informe se leerá al reconectar.');
  // Reasignada a Editor: el informe de Redactor no se le atribuye.
  assert.equal(failedTaskGuide('Editor', 'bot-editor', task, 'Coordi', failed, 'ok').reason, 'No consta su informe: puedes verlo en «Ver tarea».');
  assert.equal(failedTaskGuide('Editor', 'bot-editor', task, 'Coordi', { ...failed, bot_id: 'bot-editor', attempt: 3, summary: 'Tampoco.' }, 'ok').reason,
    'Su informe del intento 3: «Tampoco.»');
  assert.equal(failedTaskGuide('Redactor', R, task, 'Coordi', { state: 'running', attempt: 1, bot_id: R }, 'ok').reason,
    'No consta su informe: puedes verlo en «Ver tarea».');
  assert.equal(failedTaskGuide('Redactor', R, task, 'Coordi', { state: 'missing', attempt: 3, bot_id: R }, 'ok').reason,
    'En el intento 3 terminó sin entregar informe.');
  // Un informe largo se recorta.
  const long = failedTaskGuide('Redactor', R, task, 'Coordi', { ...failed, summary: 'x'.repeat(500) }, 'ok').reason;
  assert.ok(long.endsWith('…»') && long.length < 360, long);
  // Sin principal no hay botón: se dice a quién pedírselo sin prometer el mensaje preparado.
  const alone = failedTaskGuide('Redactor', R, task, undefined, failed, 'ok');
  assert.equal(alone.next, 'Para seguir, pídele al bot principal que la reintente (la misma tarea, sin crear otra) o que se la encargue a otro bot.');
  assert.ok(!alone.next.includes('Pedírselo'), alone.next);
  // Con principal con nombre, la frase usa el nombre y no la reserva.
  assert.equal(guide.next.includes('pídele a Coordi que la reintente'), true, guide.next);
  assert.equal(guide.next.includes('el bot principal'), false, guide.next);
  // Ninguna variante deja «a el» ni «a la» seguido de «bot principal».
  assert.equal(/\ba el bot principal\b/.test(alone.next), false, alone.next);
});

test('preparar el mensaje para el principal no pisa ni mezcla trabajo a medias (#760)', () => {
  const prompt = 'Vuelve a intentar la tarea «X» (t), la misma, sin crear otra. ';
  assert.equal(composerBusy(undefined, 0, false, prompt), false);
  assert.equal(composerBusy({ text: '  ' }, 0, false, prompt), false);
  // El mismo mensaje ya preparado (segunda pulsación) no cuenta como trabajo.
  assert.equal(composerBusy({ text: prompt.trim() }, 0, false, prompt), false);
  assert.equal(composerBusy({ text: 'Otra cosa' }, 0, false, prompt), true);
  // Una respuesta sin texto, un adjunto o un pegado pendiente también son trabajo.
  assert.equal(composerBusy({ text: '', replyTo: 'mensaje-1' }, 0, false, prompt), true);
  assert.equal(composerBusy(undefined, 1, false, prompt), true);
  assert.equal(composerBusy(undefined, 0, true, prompt), true);
});

test('la orden exacta no se tapa con riesgo alto, sin clasificar o sin explicación', () => {
  const explain = (more: object) => ({ request: 'orden', ...more }) as Parameters<typeof mustSeeOrder>[0];
  for (const more of [{ risk: 'high' }, {}, { risk: 'otro' }, { risk: 'low', unclassified: true }]) assert.equal(mustSeeOrder(explain(more), true), true, JSON.stringify(more));
  for (const risk of ['low', 'medium']) assert.equal(mustSeeOrder(explain({ risk }), true), false, risk);
  assert.deepEqual([mustSeeOrder(undefined, true), mustSeeOrder(undefined, false)], [true, false]);
});

test('una tarea que omaBOT paró por no dar señales se distingue de una fallida (#1649)', () => {
  assert.equal(failedTaskTitle('Tarea parada: Resumir la reunión'), 'Resumir la reunión');
  const item = { kind: 'task_failed' as const, source: 'stuck_turn', task_id: 'tarea-1' };
  assert.ok(isStalledTask(item));
  assert.ok(!isStalledTask({ ...item, source: '' }));
  assert.ok(!isStalledTask({ ...item, kind: 'approval' }));
});
