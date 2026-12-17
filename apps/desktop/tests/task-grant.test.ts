import assert from 'node:assert/strict';
import test from 'node:test';
import {
  answerTaskGrantAfterRevalidation,
  finishTaskGrantBusyToken,
  supportsTaskGrants,
  TaskGrantOfferRequests,
  taskGrantAnswer,
  taskGrantActionDisabled,
  taskGrantClickContextMatches,
  taskGrantExpiryNotice,
  taskGrantOfferAvailable,
  taskGrantOfferMatches,
  TASK_GRANT_MAX_HOURS,
} from '../src/lib/task-grant.ts';
import type { TaskGrantOffer } from '../src/lib/types.ts';

const offer = (extra: Partial<TaskGrantOffer> = {}): TaskGrantOffer => ({
  task_id: 'tarea-ficticia',
  approval: { action: 'tool:preview', scope: 'tema ficticio' },
  expires_at_ms: 10_000,
  ...extra,
});

test('solo anuncia una oferta cuando el daemon la devuelve para esa pregunta', () => {
  assert.equal(supportsTaskGrants(['approvals']), false);
  assert.equal(supportsTaskGrants(['task_grants']), true);
  const requests = new TaskGrantOfferRequests();
  const token = requests.start('pregunta-a');
  assert.deepEqual(requests.resolve(token, 'pregunta-a', offer()), offer());
  assert.equal(requests.resolve(token, 'pregunta-a', null), null);
});

test('elige la respuesta afirmativa y excluye la segura', () => {
  assert.equal(taskGrantAnswer(['No', 'Sí'], 'No'), 'Sí');
  assert.equal(taskGrantAnswer(['Denegar', 'Permitir'], 'Denegar'), 'Permitir');
  assert.equal(taskGrantAnswer(['No']), null);
});

test('mantiene el texto fijo y el botón utilizable con el reloj adelantado o atrasado', () => {
  const originalNow = Date.now;
  const texts: string[] = [];
  try {
    for (const localNow of [Number.MAX_SAFE_INTEGER, -Number.MAX_SAFE_INTEGER]) {
      Date.now = () => localNow;
      texts.push(taskGrantExpiryNotice());
      assert.equal(taskGrantOfferAvailable(offer()), true);
      assert.equal(taskGrantActionDisabled(true, false), false);
    }
  } finally {
    Date.now = originalNow;
  }
  const expected = `Caduca sola, como máximo ${TASK_GRANT_MAX_HOURS} horas después de permitirlo. También acaba si la tarea se cierra, se detiene, falla o cambia de bot, si cambia la carpeta de trabajo verificada o si se reinicia omaBOT.`;
  assert.deepEqual(texts, [expected, expected]);
});

test('una oferta que llega tarde no pasa a la tarjeta siguiente', () => {
  const requests = new TaskGrantOfferRequests();
  const old = requests.start('pregunta-a');
  const current = requests.start('pregunta-b');
  assert.equal(requests.resolve(old, 'pregunta-a', offer()), null);
  assert.deepEqual(requests.resolve(current, 'pregunta-b', offer()), offer());
});

test('la revalidación rechaza ofertas retiradas o con otra tarea, acción o alcance', () => {
  const shown = offer();
  assert.equal(taskGrantOfferMatches(shown, null), false);
  assert.equal(taskGrantOfferMatches(shown, offer({ task_id: 'otra-tarea' })), false);
  assert.equal(taskGrantOfferMatches(shown, offer({ approval: { action: 'tool:other', scope: 'tema ficticio' } })), false);
  assert.equal(taskGrantOfferMatches(shown, offer({ approval: { action: 'tool:preview', scope: 'otro tema' } })), false);
  assert.equal(taskGrantOfferMatches(shown, offer({ expires_at_ms: 9_000 })), true);
  assert.equal(taskGrantOfferMatches(shown, offer({ expires_at_ms: 1 })), true);
});

test('invalida la concesión del clic al cambiar pregunta, desconectar o desmontar antes del envío', async () => {
  for (const invalidate of [
    (requests: TaskGrantOfferRequests) => { requests.start('pregunta-b'); },
    (requests: TaskGrantOfferRequests) => { requests.invalidate(); },
  ]) {
    const requests = new TaskGrantOfferRequests();
    const token = requests.start('pregunta-a');
    let sendCount = 0;
    let finishRevalidation!: () => void;
    const revalidation = new Promise<void>((resolve) => { finishRevalidation = resolve; });
    const click = async () => {
      await revalidation;
      if (!requests.isCurrent(token, 'pregunta-a')) return;
      sendCount++;
    };
    const pendingClick = click();
    invalidate(requests);
    finishRevalidation();
    await pendingClick;
    assert.equal(sendCount, 0);
  }
});

test('la reconsulta no envía al cambiar canal, pregunta o conexión mientras espera', async () => {
  const connection = {};
  const expected = { questionId: 'pregunta-a', channelId: 'canal-a', connection };
  for (const change of [
    (current: { questionId: string; channelId: string | null; connection: object; questionPending: boolean }) => { current.channelId = 'canal-b'; },
    (current: { questionId: string; channelId: string | null; connection: object; questionPending: boolean }) => { current.questionId = 'pregunta-b'; },
    (current: { questionId: string; channelId: string | null; connection: object; questionPending: boolean }) => { current.connection = {}; },
  ]) {
    const current = { ...expected, questionPending: true };
    let finishRevalidation!: (value: TaskGrantOffer | null) => void;
    const revalidation = new Promise<TaskGrantOffer | null>((resolve) => { finishRevalidation = resolve; });
    let sends = 0;
    const click = answerTaskGrantAfterRevalidation({
      revalidate: () => revalidation,
      matches: (rechecked) => taskGrantOfferMatches(offer(), rechecked),
      isCurrent: () => taskGrantClickContextMatches(expected, current),
      answer: async () => { sends++; },
    });
    change(current);
    finishRevalidation(offer());
    assert.equal(await click, 'stale');
    assert.equal(sends, 0);
  }
});

test('la reconsulta no envía si la pregunta dejó de estar pendiente o se desmontó la tarjeta', async () => {
  const connection = {};
  const expected = { questionId: 'pregunta-a', channelId: 'canal-a', connection };
  for (const { questionPending, unmount } of [{ questionPending: false, unmount: false }, { questionPending: true, unmount: true }]) {
    const current = { ...expected, questionPending };
    let finishRevalidation!: (value: TaskGrantOffer | null) => void;
    const revalidation = new Promise<TaskGrantOffer | null>((resolve) => { finishRevalidation = resolve; });
    let sends = 0;
    const requests = new TaskGrantOfferRequests();
    const token = requests.start('pregunta-a');
    const click = answerTaskGrantAfterRevalidation({
      revalidate: () => revalidation,
      matches: (rechecked) => taskGrantOfferMatches(offer(), rechecked),
      isCurrent: () => requests.isCurrent(token, 'pregunta-a') && taskGrantClickContextMatches(expected, current),
      answer: async () => { sends++; },
    });
    if (unmount) requests.invalidate();
    finishRevalidation(offer());
    assert.equal(await click, 'stale');
    assert.equal(sends, 0);
  }
});

test('la pregunta nueva vuelve a estar disponible y un clic viejo no desbloquea el nuevo', async () => {
  const requests = new TaskGrantOfferRequests();
  const oldToken = requests.start('pregunta-a');
  let busyToken: number | null = oldToken;
  let finishRevalidation!: (value: TaskGrantOffer | null) => void;
  const revalidation = new Promise<TaskGrantOffer | null>((resolve) => { finishRevalidation = resolve; });
  const oldClick = answerTaskGrantAfterRevalidation({
    revalidate: () => revalidation,
    matches: (current) => taskGrantOfferMatches(offer(), current),
    isCurrent: () => requests.isCurrent(oldToken, 'pregunta-a'),
    answer: async () => undefined,
  }).finally(() => { busyToken = finishTaskGrantBusyToken(busyToken, oldToken); });

  const newToken = requests.start('pregunta-b');
  busyToken = null;
  const newOffer = requests.resolve(newToken, 'pregunta-b', offer());
  assert.equal(taskGrantOfferAvailable(newOffer), true);
  assert.equal(taskGrantActionDisabled(true, busyToken === newToken), false);

  busyToken = newToken;
  finishRevalidation(offer());
  assert.equal(await oldClick, 'stale');
  assert.equal(busyToken, newToken);
  assert.equal(taskGrantActionDisabled(true, busyToken === newToken), true);
  busyToken = finishTaskGrantBusyToken(busyToken, newToken);
  assert.equal(taskGrantActionDisabled(true, busyToken === newToken), false);
});
