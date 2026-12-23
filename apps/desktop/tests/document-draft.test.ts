import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_DRAFT_VERSIONS, MAX_MESSAGE_TEXT, acceptAllHunks, acceptHunk, addComment, citationOrigins, clearProposal, createDraft,
  createReviewSender, diffLines, editDraft, editHunk, expectedReplies, extractProposal, findOccurrence, isCurrentVersion,
  loadProposal, markSent, occurrenceAt, rejectAllHunks, rejectHunk, removeComment, reanchorComment, replyForReview, restoreVersion,
  reportExportInputs, reviewMessage, reviewPayloadBytes, reviewTooLarge, saveVersion,
  draftStorageKey, restoreDraft,
} from '../src/lib/document-draft.ts';

const page = { id: 'pagina-1', version: 3, markdown: '# Plan\n\nRevisar el plan. Cerrar el plan antes del lunes.\n' };

test('recupera borrador, comentarios e historial solo para la misma página y revisión', () => {
  let draft = createDraft(page, 10);
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 0), 'Aclarar');
  draft = editDraft(draft, `${draft.markdown}Añadido.\n`);
  const restored = restoreDraft(JSON.stringify(draft), page);
  assert.equal(draftStorageKey('canal-a', page.id), 'omabot.document-draft.v1:canal-a:pagina-1');
  assert.equal(restored.markdown, draft.markdown);
  assert.deepEqual(restored.comments, draft.comments);
  assert.deepEqual(restored.history, draft.history);
  assert.equal(restoreDraft(JSON.stringify(draft), { ...page, version: 4 }).markdown, page.markdown);
  assert.equal(restoreDraft('{incompleto', page).markdown, page.markdown);
});

test('citationOrigins conserva solo orígenes de definiciones de cita explícitas', () => {
  assert.deepEqual(citationOrigins('Texto https://otro.invalid\n\n[^1]: https://ejemplo.test/a\n[^2]: https://ejemplo.test/b\n[^3]: https://usuario@privado.invalid/x'), ['https://ejemplo.test']);
  assert.deepEqual(
    citationOrigins('[enlace](https://oculto.test/ruta)\n<!--\n[^1]: https://oculto.test/fuente\n-->'),
    [],
    'una definición dentro de un comentario HTML no autoriza enlaces visibles al mismo origen',
  );
});

test('la interfaz prepara exportaciones con orígenes permitidos, comentarios solo para DOCX', () => {
  const markdown = '## Café y revisión\n\n| Concepto | Importe |\n|---|---:|\n| Café | 1.234,56 € |\n\nDato citado [^1].\n\n[^1]: https://ejemplo.test/fuente';
  let draft = createDraft({ id: 'p', version: 5, markdown });
  draft = addComment(draft, ...select(draft.markdown, 'Dato', 0), 'Verificar el dato');
  const inputs = reportExportInputs({
    botId: 'bot-prueba', title: 'Informe', revision: draft.baseVersion, markdown: draft.markdown, comments: draft.comments,
  });

  assert.deepEqual(inputs.docx.allowedOrigins, ['https://ejemplo.test']);
  assert.deepEqual(inputs.docx.comments, [{ quote: 'Dato', occurrence: 0, note: 'Verificar el dato', stale: false }]);
  assert.deepEqual(inputs.pdf.allowedOrigins, ['https://ejemplo.test']);
  assert.ok(!('comments' in inputs.pdf), 'la exportación PDF no envía comentarios');
  assert.equal(inputs.docx.revision, inputs.pdf.revision);
  assert.equal(inputs.docx.title, inputs.pdf.title);
  assert.equal(inputs.docx.markdown, inputs.pdf.markdown);
  assert.deepEqual(inputs.docx.allowedOrigins, inputs.pdf.allowedOrigins);
  assert.match(inputs.pdf.markdown, /Café/);
  assert.match(inputs.pdf.markdown, /1\.234,56 €/);
  assert.match(inputs.pdf.markdown, /\[\^1\]: https:\/\/ejemplo\.test\/fuente/);
});

test('un borrador propio, sin versión publicada, se exporta como su primera revisión', () => {
  const draft = createDraft({ id: 'local', version: 0, markdown: '# Mío\n' }, 1);
  const inputs = reportExportInputs({ botId: 'bot-prueba', title: 'Mío', revision: draft.baseVersion, markdown: draft.markdown, comments: [] });
  assert.deepEqual([inputs.docx.revision, inputs.pdf.revision], [1, 1]);
});

function select(text: string, quote: string, occurrence: number): [number, number] {
  const start = findOccurrence(text, quote, occurrence);
  assert.ok(start >= 0, `debe existir la aparición ${occurrence} de «${quote}»`);
  return [start, start + quote.length];
}

test('dos comentarios y una edición: conserva el texto nuevo y marca desfasada el ancla eliminada', () => {
  let draft = createDraft(page);
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 0), 'Concretar qué plan');
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 1), 'Poner fecha exacta');
  assert.deepEqual(draft.comments.map((c) => [c.quote, c.occurrence, c.stale]), [
    ['el plan', 0, false],
    ['el plan', 1, false],
  ]);

  // Dos ediciones seguidas, como llegan del campo de texto: cambiar la primera
  // aparición y añadir una línea al final.
  draft = editDraft(draft, '# Plan\n\nRevisar el presupuesto. Cerrar el plan antes del lunes.\n');
  const edited = '# Plan\n\nRevisar el presupuesto. Cerrar el plan antes del lunes.\nAñadido nuevo.\n';
  draft = editDraft(draft, edited);

  assert.equal(draft.markdown, edited, 'el texto editado se conserva tal cual');
  const [first, second] = draft.comments;
  assert.equal(first.stale, true, 'la aparición borrada deja el comentario desfasado');
  assert.equal(first.note, 'Concretar qué plan');
  assert.equal(second.stale, false, 'el comentario cuya aparición sigue intacta no se desfasa');
  assert.equal(second.occurrence, 0, 'su número de aparición se recalcula al desaparecer la anterior');
  assert.equal(edited.slice(second.start, second.start + second.quote.length), 'el plan');
  assert.equal(draft.pageId, 'pagina-1');
  assert.equal(draft.baseVersion, 3);
});

test('un comentario desfasado no se reasigna a otra coincidencia ni revive', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'uno dos uno' });
  draft = addComment(draft, ...select(draft.markdown, 'uno', 1), 'segundo uno');
  draft = editDraft(draft, 'uno dos');
  assert.equal(draft.comments[0].stale, true);
  draft = editDraft(draft, 'uno dos uno');
  assert.equal(draft.comments[0].stale, true, 'volver a escribir el texto no lo reancla');
});

test('reancla explícitamente un comentario desfasado al fragmento seleccionado', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'uno dos uno' });
  draft = addComment(draft, ...select(draft.markdown, 'uno', 1), 'aclarar');
  draft = editDraft(draft, 'uno dos');
  const stale = draft.comments[0];
  assert.equal(stale.stale, true);
  assert.equal(reanchorComment(draft, stale.id, 0, 0), draft, 'una selección vacía no altera el comentario');
  draft = editDraft(draft, 'uno dos tres');
  draft = reanchorComment(draft, stale.id, ...select(draft.markdown, 'tres', 0));
  assert.deepEqual(draft.comments[0], {
    ...stale, quote: 'tres', start: 8, occurrence: 0, stale: false,
  });
});

test('una selección vacía o sin nota no añade comentario', () => {
  const draft = createDraft(page);
  assert.equal(addComment(draft, 5, 5, 'nota'), draft);
  assert.equal(addComment(draft, 6, 8, 'nota'), draft, 'solo espacios en blanco no es una selección');
  assert.equal(addComment(draft, ...select(draft.markdown, 'plan', 0), '   '), draft);
  assert.equal(draft.comments.length, 0);
});

test('las ediciones fuera del ancla desplazan el comentario sin desfasarlo', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'alfa beta gamma' });
  draft = addComment(draft, ...select(draft.markdown, 'beta', 0), 'nota');
  draft = editDraft(draft, 'X alfa beta gamma');
  draft = editDraft(draft, 'X alfa beta gamma Y');
  const [comment] = draft.comments;
  assert.equal(comment.stale, false);
  assert.equal(comment.start, 7);
  draft = editDraft(draft, 'X alfa bta gamma Y');
  assert.equal(draft.comments[0].stale, true, 'editar dentro de la cita la desfasa');
});

test('las anclas Unicode usan los desplazamientos nativos de textarea', () => {
  const markdown = '😀 inicio café fin';
  let draft = createDraft({ id: 'p', version: 1, markdown });
  const start = markdown.indexOf('café');
  draft = addComment(draft, start, start + 'café'.length, 'Revisar el acento');
  draft = editDraft(draft, `X ${markdown}`);
  const comment = draft.comments[0];
  assert.equal(comment.stale, false);
  assert.equal(draft.markdown.slice(comment.start, comment.start + comment.quote.length), 'café');
});

test('un reemplazo que abarca varias citas las desfasa en vez de adivinar', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'uno dos tres' });
  draft = addComment(draft, ...select(draft.markdown, 'dos', 0), 'nota');
  draft = editDraft(draft, 'UNO dos TRES');
  assert.equal(draft.comments[0].stale, true, 'el tramo cambiado cubre la cita y no se intenta reanclar');
});

test('ayudantes de aparición y borrado de comentarios', () => {
  assert.equal(findOccurrence('a b a b a', 'a', 2), 8);
  assert.equal(findOccurrence('a b a', 'a', 2), -1);
  assert.equal(findOccurrence('abc', '', 0), -1);
  assert.equal(occurrenceAt('a b a b a', 'a', 4), 1);
  assert.equal(occurrenceAt('a b a b a', 'a', 8), 2);
  let draft = createDraft({ id: 'p', version: 1, markdown: 'hola mundo' });
  draft = addComment(draft, 0, 4, 'saludo');
  draft = removeComment(draft, draft.comments[0].id);
  assert.equal(draft.comments.length, 0);
});

// --- Envío de la revisión al chat (corte 2) ---

type Call = { channel: string; text: string; attachments: string[]; mode: string; opts: { clientId: string } };

/** API ficticia: registra cada llamada y la resuelve o la falla cuando lo pide la prueba. */
function fakeApi() {
  const calls: Call[] = [];
  const pending: { resolve: (v: { delivery: string }) => void; reject: (e: unknown) => void }[] = [];
  const send = (channel: string, text: string, attachments: string[], mode: 'queue', opts: { clientId: string }) => {
    calls.push({ channel, text, attachments, mode, opts });
    return new Promise<{ delivery: string }>((resolve, reject) => pending.push({ resolve, reject }));
  };
  let n = 0;
  const newId = () => `c-prueba-${++n}`;
  return { calls, pending, send, newId };
}

function reviewedDraft() {
  let draft = createDraft(page);
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 0), 'Concretar qué plan');
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 1), 'Poner fecha exacta');
  draft = editDraft(draft, '# Plan\n\nRevisar el presupuesto. Cerrar el plan antes del lunes.\n');
  return draft;
}

test('el mensaje de revisión lleva contexto, texto revisado y comentarios, y nunca empieza por /', () => {
  const draft = reviewedDraft();
  const text = reviewMessage(draft, { channelId: 'canal-1', pageTitle: 'Plan' });
  assert.ok(text.startsWith('{'), 'el mensaje es JSON y nunca se interpreta como una orden');
  const payload = JSON.parse(text);
  assert.equal(payload.format, 'omabot.document-review');
  assert.equal(payload.version, 2);
  assert.match(payload.response_instruction, /versión completa/);
  assert.equal(payload.channel_id, 'canal-1');
  assert.equal(payload.document_id, 'pagina-1');
  assert.deepEqual(payload.page, { id: 'pagina-1', title: 'Plan', base_version: 3 });
  assert.equal(payload.base_text, page.markdown);
  assert.equal(payload.edited_text, draft.markdown);
  assert.ok(payload.unified_diff.includes('--- base_text\n+++ edited_text\n@@'));
  assert.ok(payload.unified_diff.includes('-Revisar el plan. Cerrar el plan antes del lunes.'));
  assert.ok(payload.unified_diff.includes('+Revisar el presupuesto. Cerrar el plan antes del lunes.'));
  assert.equal(payload.comments.length, 2);
  assert.equal(payload.comments[0].note, 'Concretar qué plan');
  assert.equal(payload.comments[1].quote, 'el plan');
  assert.equal(payload.comments[1].occurrence, 0);
  assert.equal(draft.markdown.slice(payload.comments[1].start, payload.comments[1].start + payload.comments[1].quote.length), 'el plan');
});

test('envía una sola llamada al canal de la página, sin adjuntos y en cola', async () => {
  const api = fakeApi();
  const sender = createReviewSender(api.send, 'canal-1', api.newId);
  const draft = reviewedDraft();
  const context = { channelId: 'canal-1', pageTitle: 'Plan' };
  const text = reviewMessage(draft, context);
  assert.equal(new TextEncoder().encode(text).length, reviewPayloadBytes(draft, context),
    'el preflight mide el envelope JSON completo que se manda');
  const result = sender.send(text);
  api.pending[0].resolve({ delivery: 'queued' });
  assert.deepEqual(await result, { ok: true, accepted: { delivery: 'queued' } });
  assert.equal(api.calls.length, 1);
  assert.deepEqual(api.calls[0], { channel: 'canal-1', text, attachments: [], mode: 'queue', opts: { clientId: 'c-prueba-1' } });
  const payload = JSON.parse(api.calls[0].text);
  assert.equal(payload.format, 'omabot.document-review');
  assert.equal(payload.version, 2);
  assert.equal(payload.base_text, page.markdown);
  assert.equal(payload.edited_text, reviewedDraft().markdown);
  assert.ok(payload.unified_diff.includes('-Revisar el plan.'));
  assert.equal(payload.comments.length, 2);
  assert.equal(extractProposal(api.calls[0].text), reviewedDraft().markdown,
    'la respuesta eco del motor fake se convierte en propuesta independiente del borrador');
});

test('un doble clic mientras el envío está en curso no duplica la llamada', async () => {
  const api = fakeApi();
  const sender = createReviewSender(api.send, 'canal-1', api.newId);
  const first = sender.send('Revisión de documento: uno');
  const second = sender.send('Revisión de documento: uno');
  assert.equal(sender.sending, true);
  assert.equal(first, second, 'el segundo clic recibe el mismo envío');
  assert.equal(api.calls.length, 1);
  api.pending[0].resolve({ delivery: 'started' });
  await first;
  assert.equal(sender.sending, false);
});

test('el reintento de un envío fallido conserva su clientId; un envío nuevo estrena otro', async () => {
  const api = fakeApi();
  const sender = createReviewSender(api.send, 'canal-1', api.newId);
  const text = 'Revisión de documento: dos';

  const failed = sender.send(text);
  api.pending[0].reject(new Error('sin conexión'));
  const error = await failed;
  assert.equal(error.ok, false);
  assert.ok(!error.ok && error.error.includes('sin conexión') && error.error.includes('reintentarlo'));

  const retry = sender.send(text);
  api.pending[1].resolve({ delivery: 'started' });
  assert.equal((await retry).ok, true);
  assert.equal(api.calls[1].opts.clientId, api.calls[0].opts.clientId, 'el reintento usa el mismo clientId');

  const again = sender.send(text);
  api.pending[2].resolve({ delivery: 'started' });
  await again;
  assert.notEqual(api.calls[2].opts.clientId, api.calls[0].opts.clientId, 'tras un envío correcto, otro envío es nuevo');

  const failedOther = sender.send('Revisión de documento: tres');
  api.pending[3].reject(new Error('caído'));
  await failedOther;
  const edited = sender.send('Revisión de documento: tres, editada');
  api.pending[4].resolve({ delivery: 'started' });
  await edited;
  assert.notEqual(api.calls[4].opts.clientId, api.calls[3].opts.clientId, 'si cambia el texto ya no es un reintento');
  assert.equal(new Set(api.calls.map((c) => c.opts.clientId)).size, 4);
});

test('una revisión de más de 256 KiB no se envía y explica por qué', async () => {
  const api = fakeApi();
  const sender = createReviewSender(api.send, 'canal-1', api.newId);
  assert.equal(MAX_MESSAGE_TEXT, 256 * 1024);
  assert.equal(reviewTooLarge('a'.repeat(MAX_MESSAGE_TEXT)), null, 'justo en el límite cabe');
  // 'ñ' ocupa dos bytes: el límite se mide en bytes UTF-8, no en caracteres.
  const big = 'Revisión de documento ' + 'ñ'.repeat(MAX_MESSAGE_TEXT / 2);
  const result = await sender.send(big);
  assert.equal(result.ok, false);
  assert.ok(!result.ok && /ocupa \d+ KiB/.test(result.error) && result.error.includes('256 KiB'));
  assert.ok(!result.ok && result.error.includes('no se ha enviado nada'));
  assert.equal(api.calls.length, 0, 'no llega a llamar a la API');
  assert.equal(sender.sending, false);
});

test('el envelope JSON UTF-8 real admite 256 KiB exactos y rechaza el exceso multibyte', async () => {
  const context = { channelId: 'canal-1', pageTitle: '' };
  const empty = createDraft({ id: 'p', version: 1, markdown: '' });
  const fixedBytes = reviewPayloadBytes(empty, context);
  const remainder = MAX_MESSAGE_TEXT - fixedBytes;
  const repetitions = Math.floor(remainder / 4); // «ñ» aparece en base y editado: 4 bytes por repetición.
  const title = 'T'.repeat(remainder % 4); // El título ajusta los bytes restantes del JSON real.
  const markdown = 'ñ'.repeat(repetitions);
  const draft = createDraft({ id: 'p', version: 1, markdown });
  const exactContext = { ...context, pageTitle: title };
  const exactMessage = reviewMessage(draft, exactContext);
  assert.equal(reviewPayloadBytes(draft, exactContext), MAX_MESSAGE_TEXT);
  assert.equal(new TextEncoder().encode(exactMessage).length, MAX_MESSAGE_TEXT);
  assert.equal(reviewTooLarge(exactMessage, reviewPayloadBytes(draft, exactContext)), null,
    'el envelope real de 262144 bytes se admite');

  const api = fakeApi();
  const sender = createReviewSender(api.send, 'canal-1', api.newId);
  const sent = sender.send(exactMessage, reviewPayloadBytes(draft, exactContext));
  assert.equal(api.calls.length, 1);
  api.pending[0].resolve({ delivery: 'queued' });
  assert.equal((await sent).ok, true);
  assert.equal(api.calls[0].text, exactMessage, 'el fake recibe el envelope completo en el límite exacto');

  const over = addComment(draft, 0, 1, 'ñ');
  const overMessage = reviewMessage(over, exactContext);
  const overBytes = reviewPayloadBytes(over, exactContext);
  const rejected = await sender.send(overMessage, overBytes);
  assert.ok(overBytes > MAX_MESSAGE_TEXT);
  assert.equal(rejected.ok, false);
  assert.equal(api.calls.length, 1, 'el exceso se rechaza antes de llamar sendMessage');
  assert.equal(over.markdown, draft.markdown, 'el rechazo conserva íntegro el texto del borrador');
  assert.equal(over.comments[0].note, 'ñ', 'el comentario multibyte sigue en el borrador');
});

// --- Propuesta del bot como cambios marcados (corte 3) ---

const sent = '# Plan\n\nRevisar el plan.\n\nCerrar el plan antes del lunes.\n\nFirmado: equipo.\n';
const proposed = '# Plan\n\nRevisar el plan de ventas.\n\nCerrar el plan antes del lunes.\n\nFirmado: equipo de ventas.\nAnexo: cifras.\n';

/** Borrador enviado al chat con un comentario sobre «el lunes» y la propuesta cargada. */
function proposalDraft() {
  let draft = createDraft({ id: 'pagina-1', version: 3, markdown: sent });
  draft = addComment(draft, ...select(draft.markdown, 'el lunes', 0), 'Fecha exacta');
  draft = markSent(draft, draft.markdown);
  return loadProposal(draft, proposed);
}

test('la propuesta se marca por líneas frente al texto enviado, sin tocar el borrador', () => {
  const draft = proposalDraft();
  assert.equal(draft.markdown, sent, 'cargar la propuesta no cambia el borrador');
  assert.equal(draft.proposal?.stale, false);
  assert.deepEqual(draft.proposal?.hunks.map((h) => [h.removed, h.inserted, h.status]), [
    ['Revisar el plan.\n', 'Revisar el plan de ventas.\n', 'pending'],
    ['Firmado: equipo.\n', 'Firmado: equipo de ventas.\nAnexo: cifras.\n', 'pending'],
  ]);
  assert.deepEqual(diffLines('a\nb\n', 'a\nb\n'), []);
  assert.deepEqual(diffLines('a\n', 'x\na\n'), [{ start: 0, removed: '', inserted: 'x\n' }], 'inserción pura');
  assert.deepEqual(diffLines('a\nb', 'a\n'), [{ start: 2, removed: 'b', inserted: '' }], 'borrado de la última línea sin salto');
});

test('aceptar un cambio lo incorpora al borrador y conserva los comentarios y los demás cambios', () => {
  let draft = proposalDraft();
  const [first, second] = draft.proposal!.hunks;
  draft = acceptHunk(draft, first.id);
  assert.equal(draft.markdown, sent.replace('Revisar el plan.', 'Revisar el plan de ventas.'));
  assert.equal(draft.proposal!.hunks[0].status, 'accepted');
  const comment = draft.comments[0];
  assert.equal(comment.stale, false, 'el comentario fuera del cambio sigue anclado');
  assert.equal(draft.markdown.slice(comment.start, comment.start + comment.quote.length), 'el lunes');
  const moved = draft.proposal!.hunks[1];
  assert.equal(moved.status, 'pending');
  assert.equal(draft.markdown.slice(moved.start, moved.start + moved.removed.length), second.removed, 'el siguiente cambio se desplaza');

  draft = acceptHunk(draft, second.id);
  assert.equal(draft.markdown, proposed, 'aceptar todos da la versión del bot');
  assert.equal(acceptHunk(draft, second.id), draft, 'aceptar dos veces no hace nada');
  assert.equal(draft.sentMarkdown, sent, 'nada se publica ni se reenvía al aceptar');
});

test('rechazar deja el borrador igual; aceptar o rechazar todos solo actúa sobre los pendientes', () => {
  let draft = proposalDraft();
  const [first] = draft.proposal!.hunks;
  draft = rejectHunk(draft, first.id);
  assert.equal(draft.markdown, sent);
  assert.equal(draft.proposal!.hunks[0].status, 'rejected');
  assert.equal(acceptHunk(draft, first.id), draft, 'un cambio rechazado ya no se acepta');

  const all = acceptAllHunks(draft);
  assert.equal(all.markdown, sent.replace('Firmado: equipo.\n', 'Firmado: equipo de ventas.\nAnexo: cifras.\n'));
  assert.deepEqual(all.proposal!.hunks.map((h) => h.status), ['rejected', 'accepted']);

  const none = rejectAllHunks(proposalDraft());
  assert.equal(none.markdown, sent);
  assert.deepEqual(none.proposal!.hunks.map((h) => h.status), ['rejected', 'rejected']);
  assert.equal(clearProposal(none).proposal, null);
  assert.equal(clearProposal(none).comments.length, 1, 'cerrar la propuesta conserva los comentarios');
});

test('el texto editado desde la propuesta es el que se incorpora', () => {
  let draft = proposalDraft();
  const [first] = draft.proposal!.hunks;
  draft = editHunk(draft, first.id, 'Revisar el plan comercial.\n');
  assert.equal(draft.proposal!.hunks[0].proposed, 'Revisar el plan de ventas.\n', 'se recuerda lo que propuso el bot');
  draft = acceptHunk(draft, first.id);
  assert.ok(draft.markdown.includes('Revisar el plan comercial.\n'));
  assert.ok(!draft.markdown.includes('de ventas.\n\nCerrar'));
  assert.equal(editHunk(draft, first.id, 'otro').proposal!.hunks[0].inserted, 'Revisar el plan comercial.\n',
    'un cambio ya aceptado no se edita');
});

test('propuesta obsoleta: lo que la persona editó tras enviar queda en conflicto y no se pisa', () => {
  let draft = createDraft({ id: 'pagina-1', version: 3, markdown: sent });
  draft = markSent(draft, draft.markdown);
  const mine = sent.replace('Firmado: equipo.', 'Firmado: dirección.');
  draft = editDraft(draft, mine);
  draft = loadProposal(draft, proposed);
  assert.equal(draft.proposal!.stale, true);
  assert.deepEqual(draft.proposal!.hunks.map((h) => h.status), ['pending', 'conflict']);

  const conflict = draft.proposal!.hunks[1];
  assert.equal(acceptHunk(draft, conflict.id), draft, 'un cambio en conflicto no se puede aceptar');
  draft = acceptAllHunks(draft);
  assert.ok(draft.markdown.includes('Revisar el plan de ventas.'), 'el cambio sin conflicto sí se incorpora');
  assert.ok(draft.markdown.includes('Firmado: dirección.'), 'la edición de la persona se conserva');
  draft = rejectHunk(draft, conflict.id);
  assert.equal(draft.proposal!.hunks[1].status, 'rejected', 'un conflicto se puede descartar');
});

test('editar el borrador con la propuesta abierta desplaza o pone en conflicto sus cambios', () => {
  let draft = proposalDraft();
  draft = editDraft(draft, `Nota previa.\n${sent}`);
  assert.deepEqual(draft.proposal!.hunks.map((h) => h.status), ['pending', 'pending'], 'editar antes solo desplaza');
  draft = editDraft(draft, draft.markdown.replace('Revisar el plan.', 'Revisar el plan ya.'));
  assert.deepEqual(draft.proposal!.hunks.map((h) => h.status), ['conflict', 'pending'], 'editar dentro lo pone en conflicto');
  draft = acceptAllHunks(draft);
  assert.equal(draft.markdown,
    'Nota previa.\n# Plan\n\nRevisar el plan ya.\n\nCerrar el plan antes del lunes.\n\nFirmado: equipo de ventas.\nAnexo: cifras.\n');

  // Sin envío previo, la propuesta se compara con el borrador actual.
  const fresh = loadProposal(createDraft({ id: 'p', version: 1, markdown: 'uno\n' }), 'uno\ndos\n');
  assert.equal(fresh.proposal!.stale, false);
  assert.deepEqual(fresh.proposal!.hunks.map((h) => [h.start, h.removed, h.inserted]), [[4, '', 'dos\n']]);
});

test('solo se ofrece como propuesta la respuesta a este envío, no la de otro bot posterior', () => {
  const accepted = { reply_id: 'r-redactor', delivery: 'started', responders: [
    { bot_id: 'redactor', reply_id: 'r-redactor' }, { bot_id: 'revisor', reply_id: 'r-revisor' },
  ] };
  const ids = expectedReplies(accepted);
  assert.deepEqual(ids, ['r-redactor', 'r-revisor'], 'sin duplicados y en orden');
  assert.deepEqual(expectedReplies({ reply_id: 'r', delivery: 'stopped' }), [], 'un envío parado no espera respuesta');

  const bot = (bot_id: string) => ({ kind: 'bot', bot_id });
  const unrelated = { id: 'otro-turno', author: bot('ajeno'), text: '```markdown\nAjeno.\n```' };
  assert.equal(replyForReview([unrelated], ids), null, 'una respuesta de otro bot, aunque sea posterior, no se toma');
  assert.equal(replyForReview([{ id: 'r-redactor', author: bot('redactor'), text: '  ' }], ids), null,
    'una respuesta aún vacía no cuenta');
  const own = { id: 'r-revisor', author: bot('revisor'), text: '```markdown\nPropio.\n```' };
  assert.equal(replyForReview([unrelated, own], ids), own, 'en un grupo vale la de otro respondedor del envío');
  const first = { id: 'r-redactor', author: bot('redactor'), text: 'Primera.' };
  assert.equal(replyForReview([own, unrelated, first], ids), first, 'se prefiere la del primer respondedor');
  assert.equal(replyForReview([{ id: 'r-redactor', author: { kind: 'human' }, text: 'x' }], ids), null);
});

test('extrae la propuesta de la respuesta del bot', () => {
  assert.equal(extractProposal('Aquí va:\n\n```markdown\n# Plan\n\nTexto.\n```\n\nSaludos.'), '# Plan\n\nTexto.\n');
  assert.equal(extractProposal('````md\na\n```js\nx\n```\n````\n'), 'a\n```js\nx\n```\n', 'respeta vallas más largas');
  assert.equal(extractProposal('Solo texto.\n'), 'Solo texto.\n', 'sin bloque, la respuesta entera');
  const legacy = 'Respuesta v1:\n```json\n{"format":"omabot.document-review","version":1,"edited_text":"Texto anterior\\n"}\n```';
  assert.equal(extractProposal(legacy), 'Texto anterior\n', 'acepta respuestas JSON v1 cercadas');
  const echo = reviewMessage(createDraft(page), { channelId: 'c', pageTitle: 't' });
  assert.equal(extractProposal(echo), page.markdown, 'el eco JSON del motor fake propone el texto editado');
  assert.match(JSON.parse(echo).response_instruction, /versión completa.*bloque Markdown/);
});

// --- Historial local y vuelta atrás (corte 4) ---

test('el borrador empieza con la versión de la página y no guarda versiones repetidas', () => {
  let draft = createDraft(page, 1000);
  assert.deepEqual(draft.history.map((v) => [v.id, v.label, v.at, v.markdown]), [
    [1, 'Versión 3 de la página', 1000, page.markdown],
  ]);
  assert.ok(isCurrentVersion(draft, 1));
  assert.equal(saveVersion(draft, 'igual', 2000), draft, 'sin cambios no se añade otra versión');

  draft = editDraft(draft, `${page.markdown}Más.\n`);
  assert.equal(isCurrentVersion(draft, 1), false);
  draft = saveVersion(draft, 'Guardada a mano', 2000);
  assert.deepEqual(draft.history.map((v) => v.id), [1, 2]);
  assert.ok(isCurrentVersion(draft, 2));
  assert.equal(isCurrentVersion(draft, 99), false, 'una versión que no existe no es la actual');
});

test('volver atrás recupera el texto y los comentarios con su ancla, aparición y desfase', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'uno dos uno tres' }, 1);
  draft = addComment(draft, ...select(draft.markdown, 'uno', 1), 'segundo uno');
  draft = addComment(draft, ...select(draft.markdown, 'dos', 0), 'se borrará');
  draft = editDraft(draft, 'uno uno tres');
  const [kept, lost] = draft.comments;
  assert.equal(lost.stale, true);
  assert.equal(kept.stale, false);
  draft = saveVersion(draft, 'Con un desfase', 2);
  const savedId = draft.history[draft.history.length - 1].id;

  // Después se edita encima del ancla y se quita el comentario desfasado.
  draft = editDraft(draft, 'uno cuatro tres');
  draft = removeComment(draft, lost.id);
  assert.equal(draft.comments.length, 1);
  assert.equal(draft.comments[0].stale, true);

  draft = restoreVersion(draft, savedId, 3);
  assert.equal(draft.markdown, 'uno uno tres');
  assert.deepEqual(draft.comments, [kept, lost], 'los comentarios vuelven tal como estaban');
  assert.equal(draft.markdown.slice(kept.start, kept.start + kept.quote.length), 'uno', 'el ancla sigue en su sitio');
  assert.equal(kept.occurrence, 1);
  assert.equal(draft.comments[1].stale, true, 'el desfasado sigue desfasado: no se reancla');

  // El comentario restaurado sigue su aparición en ediciones posteriores.
  draft = editDraft(draft, `Antes: ${draft.markdown}`);
  const moved = draft.comments[0];
  assert.equal(moved.stale, false);
  assert.equal(draft.markdown.slice(moved.start, moved.start + moved.quote.length), 'uno');
  assert.equal(moved.occurrence, 1);

  // Un comentario nuevo no reutiliza ids de los restaurados.
  draft = addComment(draft, ...select(draft.markdown, 'tres', 0), 'nuevo');
  assert.equal(new Set(draft.comments.map((c) => c.id)).size, draft.comments.length);
});

test('volver atrás guarda antes el estado actual, así que la vuelta atrás se puede deshacer', () => {
  let draft = createDraft(page, 1);
  draft = addComment(draft, ...select(draft.markdown, 'el plan', 1), 'Poner fecha');
  draft = editDraft(draft, page.markdown.replace('Revisar', 'Repasar'));
  const before = draft;

  draft = restoreVersion(draft, 1, 5);
  assert.equal(draft.markdown, page.markdown);
  assert.deepEqual(draft.comments, [], 'la versión inicial no tenía comentarios');
  const beforeRestore = draft.history.find((version) => version.label === 'Antes de volver a «Versión 3 de la página»')!;
  const restored = draft.history[draft.history.length - 1];
  assert.equal(beforeRestore.at, 5);
  assert.equal(restored.label, 'Restaurada «Versión 3 de la página»');
  assert.equal(restored.at, 5);
  assert.equal(restored.markdown, page.markdown, 'la restauración queda como una versión nueva');
  assert.equal(draft.history.length, 3, 'se conservan el origen, el estado previo y la restauración');

  draft = restoreVersion(draft, beforeRestore.id, 6);
  assert.equal(draft.markdown, before.markdown);
  assert.deepEqual(draft.comments, before.comments, 'el comentario y su ancla vuelven');
  assert.equal(restoreVersion(draft, draft.history[draft.history.length - 1].id, 7), draft, 'volver a la versión actual no hace nada');
  assert.equal(restoreVersion(draft, 99, 7), draft, 'una versión que no existe no cambia nada');
  assert.equal(draft.pageId, 'pagina-1');
  assert.equal(draft.baseVersion, 3, 'la página de partida no cambia');
});

test('deshacer una aceptación devuelve el cambio a pendiente y se puede volver a aceptar', () => {
  let draft = proposalDraft();
  const [first] = draft.proposal!.hunks;
  draft = acceptHunk(saveVersion(draft, `Antes de aceptar el cambio ${first.id}`, 10), first.id);
  assert.equal(draft.proposal!.hunks[0].status, 'accepted');
  const checkpoint = draft.history.find((v) => v.label === 'Antes de aceptar el cambio 1')!;

  draft = restoreVersion(draft, checkpoint.id, 11);
  assert.equal(draft.markdown, sent, 'el texto vuelve al de antes de aceptar');
  assert.deepEqual(draft.proposal!.hunks.map((h) => h.status), ['pending', 'pending']);
  const comment = draft.comments[0];
  assert.equal(draft.markdown.slice(comment.start, comment.start + comment.quote.length), 'el lunes');
  assert.equal(draft.sentMarkdown, sent, 'lo enviado al chat no se deshace');

  draft = acceptAllHunks(draft);
  assert.equal(draft.markdown, proposed, 'tras volver atrás se puede aceptar de nuevo');
  assert.equal(draft.comments[0].stale, false);
});

test('deshacer un rechazo devuelve el cambio (pendiente o en conflicto) a su estado y se puede aceptar', () => {
  let draft = proposalDraft();
  const [first] = draft.proposal!.hunks;
  draft = rejectHunk(saveVersion(draft, `Antes de rechazar el cambio ${first.id}`, 20), first.id);
  assert.equal(draft.proposal!.hunks[0].status, 'rejected');
  const checkpoint = draft.history.find((v) => v.label === 'Antes de rechazar el cambio 1')!;

  draft = restoreVersion(draft, checkpoint.id, 21);
  assert.deepEqual(draft.proposal!.hunks.map((h) => h.status), ['pending', 'pending']);
  assert.equal(draft.markdown, sent, 'rechazar no tocó el texto y volver atrás tampoco');
  draft = acceptHunk(draft, first.id);
  assert.ok(draft.markdown.includes('Revisar el plan de ventas.'), 'tras volver atrás se puede aceptar');

  // Un conflicto rechazado vuelve a conflicto, no a pendiente.
  let stale = markSent(createDraft({ id: 'pagina-1', version: 3, markdown: sent }, 0), sent);
  stale = loadProposal(editDraft(stale, sent.replace('Firmado: equipo.', 'Firmado: dirección.')), proposed);
  const conflict = stale.proposal!.hunks[1];
  stale = rejectHunk(saveVersion(stale, 'Antes de rechazar el cambio 2', 1), conflict.id);
  stale = restoreVersion(stale, stale.history[stale.history.length - 1].id, 2);
  assert.equal(stale.proposal!.hunks[1].status, 'conflict');
});

test('el historial se limita y conserva siempre la versión de la página', () => {
  let draft = createDraft({ id: 'p', version: 1, markdown: 'base' }, 0);
  for (let n = 1; n <= MAX_DRAFT_VERSIONS + 5; n += 1) {
    draft = saveVersion(editDraft(draft, `base ${n}`), `v${n}`, n);
  }
  assert.equal(draft.history.length, MAX_DRAFT_VERSIONS);
  assert.equal(draft.history[0].markdown, 'base', 'la primera versión no se descarta');
  assert.equal(draft.history[draft.history.length - 1].label, `v${MAX_DRAFT_VERSIONS + 5}`);
  assert.equal(draft.history[1].label, 'v7', 'se descartan las más antiguas');
});

// --- Editar entre el envío y la respuesta, con textos repetidos (#1248) ---

const five = '- x\n'.repeat(5);
const answerThird = '- x\n- x\n- TRES\n- x\n- x\n';
const sentDraft = (markdown: string) => markSent(createDraft({ id: 'p', version: 1, markdown }, 0), markdown);
const cut = (draft: ReturnType<typeof sentDraft>, from: number, to: number, insert = '') =>
  editDraft(draft, draft.markdown.slice(0, from) + insert + draft.markdown.slice(to), { from, to, insert });
const acceptFirst = (draft: ReturnType<typeof sentDraft>) => acceptHunk(draft, draft.proposal!.hunks[0].id);

test('entre líneas iguales, la respuesta cambia la que vio el bot', () => {
  const first = loadProposal(cut(sentDraft(five), 0, 4), answerThird);
  assert.equal(acceptFirst(first).markdown, '- x\n- TRES\n- x\n- x\n', 'se borró la primera: la tercera es ahora la segunda');
  const last = loadProposal(cut(sentDraft(five), 16, 20), answerThird);
  assert.equal(acceptFirst(last).markdown, '- x\n- x\n- TRES\n- x\n');
  // Letra a letra y en dos sitios: también se sigue.
  let typed = sentDraft(five);
  for (const [i, char] of [...'- y\n'].entries()) typed = cut(typed, i, i, char);
  typed = cut(typed, 20, 24);
  assert.equal(typed.sentChanges?.length, 2);
  assert.equal(acceptFirst(loadProposal(typed, answerThird)).markdown, '- y\n- x\n- x\n- TRES\n- x\n');
});

test('si no se sabe qué línea igual se tocó, hay conflicto en vez de adivinar', () => {
  const guess = loadProposal(editDraft(sentDraft(five), '- x\n'.repeat(4)), answerThird);
  assert.equal(guess.proposal!.hunks[0].status, 'conflict');
  assert.equal(acceptFirst(guess).markdown, '- x\n'.repeat(4));
  // Un borrador guardado antes de anotar los cambios: vale lo que es único, no lo repetido.
  const old = { ...cut(sentDraft(`Título\n\nuno\ndos\ntres\n\n${five}`), 0, 6, 'Otro título'), sentChanges: undefined };
  const loaded = loadProposal(old, `Título\n\nuno\nDOS\ntres\n\n${answerThird}`);
  assert.deepEqual(loaded.proposal!.hunks.map((hunk) => hunk.status), ['pending', 'conflict']);
  assert.ok(acceptFirst(loaded).markdown.startsWith('Otro título\n\nuno\nDOS\ntres\n'));
});

test('volver a lo enviado olvida lo editado y volver a otra versión no se lo inventa', () => {
  let draft = saveVersion(sentDraft(five), 'enviado', 1);
  draft = saveVersion(cut(draft, 0, 4), 'sin la primera', 2);
  const edited = draft.history.at(-1)!.id;
  draft = cut(draft, 0, 0, 'z\n');
  assert.equal(restoreVersion(draft, edited, 3).sentChanges, undefined);
  const back = restoreVersion(draft, draft.history[0].id, 3);
  assert.deepEqual(back.sentChanges, []);
  assert.equal(acceptFirst(loadProposal(back, answerThird)).markdown, answerThird);
});
