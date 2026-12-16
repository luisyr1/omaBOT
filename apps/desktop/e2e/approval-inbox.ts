import { mount, tick, unmount } from 'svelte';
import InboxView from '../src/lib/InboxView.svelte';
import { api } from '../src/lib/api';
import { store } from '../src/lib/store.svelte';
import { checkReopenedKeySave, checkUnacknowledgedKeySave } from './onboarding-key';
import { checkReopenedFirstSend } from './chat-outbox';

type TestQuestion = {
  id: string;
  bot_id: string;
  state: 'pending' | 'answered' | 'expired';
  question: string;
  options: string[];
  on_expiry: string;
  approval: { action: string; scope: string };
  explain: { turn_id: string; groupable: boolean; summary: string; tool: string; request: string; risk: 'low'; effect: 'read' };
};

const question = (id: string, state: TestQuestion['state'] = 'pending'): TestQuestion => ({
  id,
  bot_id: 'bot-prueba',
  state,
  question: '¿Permitir cargo test?',
  options: ['Sí', 'No'],
  on_expiry: 'No',
  approval: { action: 'tool:Bash', scope: 'cargo test' },
  explain: {
    turn_id: 'turno-prueba',
    groupable: true,
    summary: 'Ejecutar pruebas',
    tool: 'Bash',
    request: 'cargo test',
    risk: 'low',
    effect: 'read',
  },
});

const attention = (id: string) => ({
  key: `question:${id}`,
  kind: 'approval',
  title: 'cargo test',
  bot_id: 'bot-prueba',
  ref_id: id,
  urgency: 'normal',
  options: ['Sí', 'No'],
  created_at_ms: 1,
});

function prepare(ids: string[]) {
  store.connection = { state: 'connected', socket: 'mock' };
  store.questions = ids.map((id) => question(id));
  store.attention = ids.map(attention);
  store.loadAttention = async () => {};
  const calls: string[][] = [];
  api.answerQuestions = async (groupIds) => {
    calls.push([...groupIds]);
    const answered = store.questions.filter((q) => groupIds.includes(q.id) && q.state === 'pending');
    store.questions = store.questions.map((q) => answered.some((a) => a.id === q.id) ? { ...q, state: 'answered' } : q);
    store.attention = store.attention.filter((item) => !answered.some((q) => q.id === item.ref_id));
    return answered as never;
  };
  return calls;
}

async function waitForUi() {
  await tick();
  await new Promise((resolve) => setTimeout(resolve, 0));
  await tick();
}

async function clickWithLateArrival() {
  const calls = prepare(['a', 'b']);
  const component = mount(InboxView, { target: document.querySelector('#app')! });
  await waitForUi();
  const card = document.querySelector('li[data-attention-key="question:a"]')!;
  const button = [...card.querySelectorAll('button')].find((candidate) => candidate.textContent?.includes('Aprobar las 2'))!;
  store.questions = [...store.questions, question('c')];
  store.attention = [...store.attention, attention('c')];
  // El store ya recibió C, pero se pulsa la referencia al botón de la tarjeta ya pintada.
  button.click();
  await waitForUi();
  const result = {
    sent: calls[0],
    lateStillPending: store.questions.some((q) => q.id === 'c' && q.state === 'pending'),
    lateVisible: !!document.querySelector('li[data-attention-key="question:c"]'),
  };
  unmount(component);
  return result;
}

async function shortcutWithExpiredMiddle() {
  const calls = prepare(['a', 'b', 'c']);
  const component = mount(InboxView, { target: document.querySelector('#app')! });
  await waitForUi();
  const list = document.querySelector('ul[aria-label="Pendientes"]')!;
  const questionB = store.questions.find((q) => q.id === 'b')!;
  store.questions = [...store.questions.map((q) => q.id === 'b' ? { ...q, state: 'expired' } : q), question('d')];
  store.attention = [...store.attention, attention('d')];
  list.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', bubbles: true }));
  await waitForUi();
  const alert = document.querySelector('[role="alert"]')?.textContent ?? '';
  const lateVisible = [...document.querySelectorAll<HTMLElement>('li[data-approval-ids]')]
    .some((card) => (JSON.parse(card.dataset.approvalIds ?? '[]') as string[]).includes('d'));
  const result = {
    sent: calls[0],
    namesExpired: alert.includes('solicitud b'),
    otherAnswerApplied: store.questions.some((q) => q.id === 'a' && q.state === 'answered') && store.questions.some((q) => q.id === 'c' && q.state === 'answered'),
    expiredRemainsExpired: store.questions.find((q) => q.id === 'b')?.state === 'expired' && !!questionB,
    lateStillPending: store.questions.some((q) => q.id === 'd' && q.state === 'pending'),
    lateVisible,
  };
  unmount(component);
  return result;
}

async function strictDaemonConflict() {
  const calls = prepare(['a', 'b']);
  api.answerQuestions = async (ids) => {
    calls.push([...ids]);
    throw new Error('Conflict: una pregunta ya no está pendiente');
  };
  const component = mount(InboxView, { target: document.querySelector('#app')! });
  await waitForUi();
  const card = document.querySelector('li[data-attention-key="question:a"]')!;
  [...card.querySelectorAll('button')].find((button) => button.textContent?.includes('Aprobar las 2'))!.click();
  await waitForUi();
  const result = {
    sent: calls[0],
    errorShown: document.querySelector('[role="alert"]')?.textContent?.includes('Conflict') ?? false,
    bothStillPending: store.questions.filter((q) => q.state === 'pending').length === 2,
    bothVisible: ['a', 'b'].every((id) => [...document.querySelectorAll<HTMLElement>('li[data-approval-ids]')]
      .some((card) => (JSON.parse(card.dataset.approvalIds ?? '[]') as string[]).includes(id))),
  };
  unmount(component);
  return result;
}

async function run() {
  try {
    const mouse = await clickWithLateArrival();
    const keyboard = await shortcutWithExpiredMiddle();
    const legacy = await strictDaemonConflict();
    const onboarding = {
      ...await checkUnacknowledgedKeySave(document.querySelector('#app')!),
      ...await checkReopenedKeySave(),
    };
    const outbox = await checkReopenedFirstSend(document.querySelector('#app')!);
    const pass = JSON.stringify(mouse.sent) === JSON.stringify(['a', 'b']) && mouse.lateStillPending && mouse.lateVisible &&
      JSON.stringify(keyboard.sent) === JSON.stringify(['a', 'b', 'c']) && keyboard.namesExpired && keyboard.otherAnswerApplied && keyboard.expiredRemainsExpired && keyboard.lateStillPending && keyboard.lateVisible &&
      JSON.stringify(legacy.sent) === JSON.stringify(['a', 'b']) && legacy.errorShown && legacy.bothStillPending && legacy.bothVisible &&
      Object.values(onboarding).every(Boolean) && Object.values(outbox).every(Boolean);
    document.querySelector('#approval-test-result')!.textContent = JSON.stringify({ pass, mouse, keyboard, legacy, onboarding, outbox });
  } catch (error) {
    document.querySelector('#approval-test-result')!.textContent = JSON.stringify({ pass: false, error: String(error), stack: (error as Error).stack });
  }
}

void run();
