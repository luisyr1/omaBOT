import assert from 'node:assert/strict';
import test from 'node:test';
import { attentionLoadFailed, attentionSummary } from '../src/lib/inbox.ts';
import { formClean, formInitial, formMissing } from '../src/lib/chat.ts';
import type { AttentionItem, Question, QuestionForm } from '../src/lib/types.ts';

// Los tres siguientes son modelos Node, no las funciones privadas de OmabotStore/InboxView.
// Las unidades de producto probadas directamente son attentionLoadFailed/Summary y formInitial/Clean/Missing.
async function simulateReadIfCurrent<T>(read: () => Promise<T>, current: () => boolean, apply: (value: T) => void) {
  let value: T;
  try { value = await read(); }
  catch (error) { if (!current()) return { kind: 'stale' as const }; throw error; }
  if (!current()) return { kind: 'stale' as const };
  apply(value);
  return { kind: 'applied' as const, value };
}

function simulateQuestionReconcile(input: {
  id: string; botId?: string; mark: number; questions: readonly Question[];
  touched: ReadonlyMap<string, number>; answered: ReadonlySet<string>;
  attention: readonly Pick<AttentionItem, 'ref_id' | 'bot_id'>[];
}, freshQuestions: readonly Question[]) {
  const questions = [...input.questions];
  const current = (q: Question) => q.state === 'pending'
    && (input.touched.get(q.id) ?? 0) <= input.mark && !input.answered.has(q.id)
    && input.attention.some(a => a.ref_id === q.id && a.bot_id === q.bot_id);
  let applied = false;
  for (const fresh of freshQuestions.filter(current)) {
    const index = questions.findIndex(q => q.id === fresh.id);
    if (fresh.id === input.id) {
      if (fresh.bot_id !== input.botId) continue;
      applied = true;
    } else if (index >= 0) continue;
    if (index >= 0) questions[index] = fresh;
    else questions.push(fresh);
  }
  return { questions, applied };
}

function simulateActionGate() {
  let active = false;
  return { enter: () => active ? false : (active = true), leave: () => { active = false; } };
}

const form: QuestionForm = { prompt: 'Datos del encargo', fields: [
  { id: 'destino', label: 'Destino', kind: 'text' },
  { id: 'formato', label: 'Formato', kind: 'select', default: ['resumen'] },
  { id: 'nota', label: 'Nota opcional', kind: 'text', optional: true },
] };

test('el fallo de reconexión no se presenta como bandeja vacía y permite explicar el estado', () => {
  const failed = attentionLoadFailed(new Error('Corte simulado'));
  assert.deepEqual(failed, { kind: 'error', message: 'Error: Corte simulado' });
  assert.equal(attentionSummary(0, failed, true), 'No se pudo leer lo pendiente.');
  assert.deepEqual(attentionLoadFailed(new Error('unknown variant `attention`')), { kind: 'ready' });
});

test('los valores iniciales y limpios del formulario permiten retomar solo lo que falta', () => {
  const values = formInitial(form);
  assert.deepEqual(values, { destino: [], formato: ['resumen'], nota: [] });
  assert.deepEqual(formMissing(form, values), ['Destino']);

  values.destino = ['  equipo de producto  '];
  values.nota = ['   '];
  assert.deepEqual(formClean(values), { destino: ['equipo de producto'], formato: ['resumen'], nota: [] });
  assert.deepEqual(formMissing(form, values), []);
});

const question = (id: string, bot_id = 'redactor', state: Question['state'] = 'pending', questionText = id): Question => ({
  id, bot_id, state, question: questionText, urgency: 'normal', created_at_ms: 1,
  form: { prompt: questionText, fields: [{ id: 'destino', label: 'Destino', kind: 'text' }] },
});
const attention = (id: string, bot_id = 'redactor'): Pick<AttentionItem, 'ref_id' | 'bot_id'> => ({ ref_id: id, bot_id });

test('modelo Node de conciliación: solo aplica la pregunta pendiente del bot y tarjeta actuales', () => {
  const kept = question('otra', 'redactor', 'pending', 'La edición recibida en vivo');
  const result = simulateQuestionReconcile({
    id: 'actual', botId: 'redactor', mark: 4, questions: [kept],
    touched: new Map([['otra', 5]]), answered: new Set(['respondida']),
    attention: [attention('actual'), attention('otra'), attention('respondida'), attention('caducada'), attention('cambiada', 'otro-bot')],
  }, [
    question('actual', 'redactor', 'pending', 'Formulario recuperado'),
    question('actual', 'otro-bot', 'pending', 'Bot ajeno'),
    question('otra', 'redactor', 'pending', 'Respuesta obsoleta'),
    question('respondida'), question('caducada', 'redactor', 'expired'),
    question('cambiada', 'redactor'),
  ]);
  assert.equal(result.applied, true);
  assert.deepEqual(result.questions.map(q => [q.id, q.question]), [
    ['otra', 'La edición recibida en vivo'], ['actual', 'Formulario recuperado'],
  ]);

  const wrongBot = simulateQuestionReconcile({
    id: 'actual', botId: 'redactor', mark: 4, questions: [], touched: new Map(),
    answered: new Set(), attention: [attention('actual')],
  }, [question('actual', 'otro-bot')]);
  assert.equal(wrongBot.applied, false);
  assert.deepEqual(wrongBot.questions, []);
});

test('modelo Node de lecturas: desconexión/cambio de tarjeta descartan el resultado y permiten reintentar', async () => {
  let connection = 1;
  let selected = 'pregunta-a';
  let viewState = {
    questions: [question('pregunta-a', 'redactor', 'pending', 'Formulario cargado')],
    formValues: { destino: ['ya escrito'] },
  };
  let resolve!: (value: Question[]) => void;
  const firstConnection = connection;
  const pending = simulateReadIfCurrent(() => new Promise<Question[]>(done => { resolve = done; }),
    () => connection === firstConnection && selected === 'pregunta-a', list => {
      viewState = { ...viewState, questions: simulateQuestionReconcile({
        id: 'pregunta-a', botId: 'redactor', mark: 0, questions: viewState.questions, touched: new Map(),
        answered: new Set(), attention: [attention('pregunta-a')],
      }, list).questions };
    });
  selected = 'pregunta-b';
  resolve([question('pregunta-a', 'redactor', 'pending', 'Respuesta tardía')]);
  assert.deepEqual(await pending, { kind: 'stale' });
  assert.equal(viewState.questions[0].question, 'Formulario cargado');
  assert.deepEqual(viewState.formValues, { destino: ['ya escrito'] });

  selected = 'pregunta-a';
  const disconnectedAt = connection;
  let reject!: (error: Error) => void;
  const offline = simulateReadIfCurrent(() => new Promise<Question[]>((_, fail) => { reject = fail; }),
    () => connection === disconnectedAt, list => { viewState = { ...viewState, questions: [...list] }; });
  connection++;
  reject(new Error('corte de la conexión anterior'));
  assert.deepEqual(await offline, { kind: 'stale' });
  assert.equal(viewState.questions[0].question, 'Formulario cargado');

  const retry = await simulateReadIfCurrent(async () => [question('pregunta-a', 'redactor', 'pending', 'Formulario actualizado')],
    () => selected === 'pregunta-a', list => {
      viewState = { ...viewState, questions: simulateQuestionReconcile({
        id: 'pregunta-a', botId: 'redactor', mark: 0, questions: viewState.questions, touched: new Map(),
        answered: new Set(), attention: [attention('pregunta-a')],
      }, list).questions };
    });
  assert.equal(retry.kind, 'applied');
  assert.equal(viewState.questions[0].question, 'Formulario actualizado');
  assert.deepEqual(viewState.formValues, { destino: ['ya escrito'] });
});

test('modelo Node de respuestas: evita dos acciones concurrentes y permite reintentar tras rechazo', async () => {
  const gate = simulateActionGate();
  const values = { destino: ['Equipo de producto'] };
  let answers = 0;
  let resolve!: () => void;
  const send = async () => {
    if (!gate.enter()) return false;
    try { answers++; await new Promise<void>(done => { resolve = done; }); return true; }
    finally { gate.leave(); }
  };
  const first = send();
  assert.equal(await send(), false);
  assert.equal(answers, 1);
  resolve();
  assert.equal(await first, true);
  assert.equal(answers, 1);

  assert.equal(gate.enter(), true);
  try { throw new Error('rechazo simulado'); }
  catch { /* el borrador del formulario sigue en el componente mientras se muestra el error */ }
  finally { gate.leave(); }
  assert.deepEqual(values, { destino: ['Equipo de producto'] });
  assert.equal(gate.enter(), true, 'tras el rechazo se puede reintentar');
  gate.leave();
});
