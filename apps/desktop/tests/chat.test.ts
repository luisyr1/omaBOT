// Conversación (#379, #381, #382, #384), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  DRAFTS_KEY,
  MAX_DRAFTS,
  OUTBOX_KEY,
  activeSnoozes,
  excerpt,
  formClean,
  formInitial,
  formMissing,
  insertQuote,
  compactionNotice,
  isConversationSeparator,
  loadDrafts,
  loadOutbox,
  mergeChatHistory,
  newClientId,
  nextWake,
  quoteBlock,
  reactionAnswer,
  saveDrafts,
  saveOutbox,
  settledChat,
  segments,
  snoozeLabel,
  snoozeOptions,
  toggleOption,
  withDraft,
  type KeyValue,
  type PendingSend,
} from '../src/lib/chat.ts';
import type { ChannelSnooze, Question, QuestionForm } from '../src/lib/types.ts';

function memory(): KeyValue & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
    removeItem: (k) => void data.delete(k),
  };
}

test('quoteBlock e insertQuote: cita en Markdown con su autor, al final del compositor', () => {
  assert.equal(quoteBlock('  uno\n\ndos  ', 'Lupe'), '> uno\n>\n> dos\n> — Lupe');
  assert.equal(quoteBlock('   '), '');
  assert.equal(insertQuote('', 'el informe', 'Lupe'), '> el informe\n> — Lupe\n\n');
  assert.equal(insertQuote('Mira:  \n', 'el informe'), 'Mira:\n\n> el informe\n\n');
  assert.equal(insertQuote('igual', ''), 'igual');
});

test('segments: separa citas y texto', () => {
  assert.deepEqual(segments('> uno\n> dos\n\nrespuesta\n> otra'), [
    { quote: true, text: 'uno\ndos' },
    { quote: false, text: 'respuesta' },
    { quote: true, text: 'otra' },
  ]);
  // Los datos de un encargo de la bandeja se leen como cita; una marca suelta es texto.
  assert.deepEqual(segments('Márcala\n\n<<<DATOS\nTítulo: a\n> b\nDATOS>>>'), [
    { quote: false, text: 'Márcala' },
    { quote: true, text: 'Título: a\n> b' },
  ]);
  assert.deepEqual(segments('<<<DATOS sueltos'), [{ quote: false, text: '<<<DATOS sueltos' }]);
  assert.deepEqual(segments('sin citas'), [{ quote: false, text: 'sin citas' }]);
  assert.equal(excerpt('a   b\nc', 4), 'a b…');
});

test('borradores por chat: sobreviven en el almacenamiento, caducan y se recortan', () => {
  const kv = memory();
  let drafts = withDraft({}, 'ch-1', 'a medias', 'msg-9', 1000);
  drafts = withDraft(drafts, 'ch-2', 'otro', undefined, 2000);
  saveDrafts(kv, drafts);
  const back = loadDrafts(kv, 3000);
  assert.deepEqual(back['ch-1'], { text: 'a medias', replyTo: 'msg-9', updated_at_ms: 1000 });
  // Vaciar un chat lo quita; sin ninguno, la clave desaparece.
  drafts = withDraft(withDraft(back, 'ch-1', '  ', undefined, 4000), 'ch-2', '', undefined, 4000);
  assert.deepEqual(drafts, {});
  saveDrafts(kv, drafts);
  assert.equal(kv.data.has(DRAFTS_KEY), false);
  // Caducados fuera; los más antiguos, fuera si hay demasiados.
  saveDrafts(kv, { viejo: { text: 'x', updated_at_ms: 0 } });
  assert.deepEqual(loadDrafts(kv, 40 * 24 * 3600 * 1000), {});
  let many = {};
  for (let i = 0; i <= MAX_DRAFTS; i++) many = withDraft(many, `ch-${i}`, 't', undefined, i);
  assert.equal(Object.keys(many).length, MAX_DRAFTS);
  assert.equal('ch-0' in many, false);
  // Un almacenamiento roto no rompe nada.
  kv.data.set(DRAFTS_KEY, '{no es json');
  assert.deepEqual(loadDrafts(kv, 0), {});
});

test('envíos pendientes: id estable y lo que se mandaba al cerrar queda sin confirmar', () => {
  const id = newClientId(() => 0.5, 1_700_000_000_000);
  assert.match(id, /^c-[a-z0-9]+-[a-z0-9]+$/);
  assert.equal(id, newClientId(() => 0.5, 1_700_000_000_000));
  assert.notEqual(id, newClientId(() => 0.25, 1_700_000_000_000));
  const kv = memory();
  const p: PendingSend = {
    client_id: id,
    channel_id: 'ch-1',
    text: 'hola',
    mode: 'queue',
    attachments: [],
    created_at_ms: 1,
    status: 'sending',
  };
  saveOutbox(kv, [p]);
  const [back] = loadOutbox(kv);
  assert.equal(back.status, 'uncertain');
  assert.equal(back.client_id, id, 'repetir usa el mismo id mientras el daemon conserve el recibo');
  saveOutbox(kv, [{ ...p, status: 'unsent' }]);
  assert.equal(loadOutbox(kv)[0].status, 'unsent');
  kv.data.set(OUTBOX_KEY, JSON.stringify([{ ...p, status: 'failed' }]));
  assert.equal(loadOutbox(kv)[0].status, 'uncertain');
  saveOutbox(kv, []);
  assert.equal(kv.data.has(OUTBOX_KEY), false);
});

const q = (options: string[], extra: Partial<Question> = {}): Question => ({
  id: 'q1',
  bot_id: 'b1',
  question: '¿Lo mando?',
  options,
  urgency: 'normal',
  state: 'pending',
  created_at_ms: 0,
  ...extra,
});

test('reactionAnswer: 👍/👎 solo en preguntas de sí o no, nunca en aprobaciones ni secretos', () => {
  assert.equal(reactionAnswer(q(['Sí', 'No']), '👍'), 'Sí');
  assert.equal(reactionAnswer(q(['no', 'si!']), '👍'), 'si!');
  assert.equal(reactionAnswer(q(['Sí', 'No']), '👎'), 'No');
  assert.equal(reactionAnswer(q(['Sí', 'No']), '❤️'), null);
  assert.equal(reactionAnswer(q(['Aprobar', 'Denegar']), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No', 'Luego']), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No'], { approval: { action: 'write_protected_path' } }), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No'], { grantable: true }), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No'], { secret: { name: 'CLAVE', purpose: 'x' } }), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No'], { audience: 'coordinator' }), '👍'), null);
  assert.equal(reactionAnswer(q(['Sí', 'No'], { state: 'answered' }), '👍'), null);
  // Un formulario (#380), tampoco.
  const form: QuestionForm = { prompt: '¿Lo mando?', fields: [{ id: 'ok', label: 'Ok', kind: 'choice', options: ['Sí', 'No'] }] };
  assert.equal(reactionAnswer(q(['Sí', 'No'], { form }), '👍'), null);
});

test('formulario (#380): valores por defecto, lo que falta y marcar varias', () => {
  const form: QuestionForm = {
    prompt: 'Viaje',
    fields: [
      { id: 'destino', label: 'Destino', default: ['Lugo'] },
      { id: 'dias', label: 'Días', kind: 'choice', options: ['1', '2'] },
      { id: 'extras', label: 'Extras', kind: 'multi', options: ['hotel', 'coche'], optional: true },
    ],
  };
  const v = formInitial(form);
  assert.deepEqual(v, { destino: ['Lugo'], dias: [], extras: [] });
  assert.deepEqual(formMissing(form, v), ['Días']);
  v.dias = ['2'];
  assert.deepEqual(formMissing(form, v), [], 'con los valores por defecto basta un paso');
  v.destino = ['  '];
  assert.deepEqual(formMissing(form, v), ['Destino']);
  assert.deepEqual(formClean({ a: [' x ', ''] }), { a: ['x'] });
  assert.deepEqual(toggleOption(['hotel'], 'coche'), ['hotel', 'coche']);
  assert.deepEqual(toggleOption(['hotel', 'coche'], 'hotel'), ['coche']);
  // Los valores por defecto no se comparten con el formulario.
  formInitial(form).destino.push('x');
  assert.deepEqual(form.fields[0].default, ['Lugo']);
});

test('nueva conversación (#378): el separador es un aviso del daemon con su marca', () => {
  assert.equal(isConversationSeparator({ system: true, text: '── Nueva conversación ── Lumi empieza de cero' }), true);
  assert.equal(isConversationSeparator({ system: false, text: '── Nueva conversación ──' }), false);
  assert.equal(isConversationSeparator({ system: true, text: 'Otro aviso' }), false);
});

test('posponer: opciones, texto y cuándo vuelve', () => {
  const now = new Date(2026, 11, 5, 16, 30);
  const opts = snoozeOptions(now);
  assert.deepEqual(
    opts.map((o) => o.label),
    ['1 hora', '3 horas', 'Mañana a las 9:00', 'Hasta que me necesite', 'Archivar'],
  );
  assert.equal(opts[0].until, now.getTime() + 3600_000);
  assert.equal(new Date(opts[2].until!).getHours(), 9);
  assert.equal(opts[4].archive, true);

  const s = (extra: Partial<ChannelSnooze>): ChannelSnooze => ({ channel_id: 'c', kind: 'snoozed', since_ms: 0, ...extra });
  assert.equal(snoozeLabel(s({ kind: 'archived' }), now), 'Archivado · vuelve si un bot te necesita');
  assert.equal(snoozeLabel(s({}), now), 'Pospuesto hasta que un bot te necesite');
  assert.match(snoozeLabel(s({ until_ms: new Date(2026, 11, 5, 18, 5).getTime() }), now), /hoy a las 18:05/);
  assert.match(snoozeLabel(s({ until_ms: new Date(2026, 11, 6, 9, 0).getTime() }), now), /mañana a las 9:00/);

  const t = now.getTime();
  const list = [s({ channel_id: 'a', until_ms: t - 1 }), s({ channel_id: 'b', until_ms: t + 10 }), s({ channel_id: 'c' })];
  assert.deepEqual(
    activeSnoozes(list, t).map((x) => x.channel_id),
    ['b', 'c'],
  );
  assert.equal(nextWake(list, t), t + 10);
  assert.equal(nextWake([s({})], t), null);
});

test('los avisos de compactación conservan el resumen multilínea y distinguen el deshacer', () => {
  const text = '── Contexto compactado ──\nbot-prueba\nLumi · Compactación automática\nDecisión: texto.\nPendiente: revisar.';
  assert.equal(compactionNotice({ text, system: false }), null);
  assert.deepEqual(compactionNotice({ text, system: true }), {
    kind: 'compacted', botId: 'bot-prueba', label: 'Lumi · Compactación automática',
    summary: 'Decisión: texto.\nPendiente: revisar.',
  });
  assert.deepEqual(compactionNotice({ system: true, text: '── Compactación deshecha ──\nbot-prueba\nCompactación deshecha.' }),
    { kind: 'undone', botId: 'bot-prueba', label: 'Compactación deshecha.' });
});


test('al caer el socket solo se descartan los fragmentos de la sesión agotada', () => {
  const saved = { id: 'human', text: 'Hola', streaming: false };
  const partial = { id: 'old', text: 'Un fragmento', streaming: true };
  const duringOutage = settledChat([saved, partial]);
  assert.deepEqual(duringOutage, [saved]);

  const seen = new Set(duringOutage.map((m) => m.id));
  const live = { id: 'new', text: 'En curso', streaming: true };
  assert.deepEqual(mergeChatHistory([saved], [...duringOutage, live], seen), [saved, live]);
});

test('historial y replay se unen por id sin perder un mensaje llegado durante la recarga', () => {
  const saved = { id: 'old', text: 'Un mensaje previo', streaming: false };
  const replayed = { id: 'missed', text: 'Texto completo', streaming: false };
  const racing = { id: 'new', text: 'Llegó tras pedir el historial', streaming: false };
  const partial = { id: 'current', text: 'En curso', streaming: true };
  const known = new Set([saved.id, 'fuera-de-la-página']);
  const snapshot = [saved, replayed];
  const inUi = [saved, { id: 'fuera-de-la-página', text: 'Historia antigua', streaming: false },
    replayed, racing, partial];
  assert.deepEqual(mergeChatHistory(snapshot, inUi, known), [...snapshot, racing, partial]);
});
