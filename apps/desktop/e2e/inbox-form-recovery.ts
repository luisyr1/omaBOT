import { mount, tick } from 'svelte';
import '../src/app.css';
import InboxView from '../src/lib/InboxView.svelte';
import { api } from '../src/lib/api';
import { store } from '../src/lib/store.svelte';
import type { AttentionItem, FormValues, Question } from '../src/lib/types';

const item: AttentionItem = {
  key: 'question:resumen', ref_id: 'resumen', bot_id: 'redactor', kind: 'question',
  source: 'form', title: '¿Para quién es el resumen?', urgency: 'normal', created_at_ms: Date.now(),
};
const question: Question = {
  id: 'resumen', bot_id: 'redactor', state: 'pending', question: item.title,
  urgency: 'normal', created_at_ms: item.created_at_ms,
  form: { prompt: item.title, fields: [{ id: 'audience', label: 'Destinatarios', kind: 'text' }] },
};

function check(ok: unknown, reason: string) {
  if (!ok) throw new Error(reason);
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await tick();
}

export async function checkRecovery() {
  const target = document.querySelector<HTMLElement>('#app')!;
  const retry = () => target.querySelector<HTMLButtonElement>('.missing-detail button')!;
  const select = async (id: string) => {
    target.querySelector<HTMLButtonElement>(`[data-attention-key="question:${id}"] .main`)!.click();
    await tick();
  };
  const fits = () => {
    if (!document.documentElement.clientWidth) return; // JSDOM no calcula geometría.
    check(document.documentElement.scrollWidth <= innerWidth, 'Desbordamiento de la página');
    for (const control of target.querySelectorAll('.missing-detail button, form input, form button')) {
      const box = control.getBoundingClientRect();
      check(box.width && box.left >= 0 && box.right <= innerWidth, 'Control fuera de la ventana');
    }
    for (const el of target.querySelectorAll<HTMLElement>('.inbox, .list, .item, .detail, .missing-detail, form, fieldset')) {
      check(el.scrollWidth <= el.clientWidth + 1, 'Desbordamiento en ' + el.className);
    }
  };
  let items = [item];
  let reads = 0;
  const answers: [string, FormValues][] = [];
  const empty = async () => [];
  // Solo falla list_questions en el lote real de reconexión.
  Object.assign(api, {
    status: async () => ({}), listBots: async () => [{ id: 'redactor', name: 'Redactor' }],
    listChannels: empty, botStates: empty, listPlugins: empty, listTemplates: async () => ({ templates: [], groups: [] }),
    listProfileProposals: empty, listGrants: empty, listBotProposals: empty, listSuggestions: empty,
    listQueue: empty, listBriefs: empty, listSkills: empty, listTasks: empty, gatewayStatus: empty,
    attention: async () => ({ count: items.length, items, unread: [] }),
  });
  api.listQuestions = async () => { reads++; throw new Error('Corte simulado'); };
  const offline = { state: 'disconnected', socket: 'simulado' } as const;
  const online = { state: 'connected', socket: 'simulado' } as const;
  store.connection = offline;
  mount(InboxView, { target });
  await settle();
  store.connection = online;
  await store.reload();
  await settle();
  check(reads === 1 && target.textContent.includes('Redactor') && target.textContent.includes('No se cargaron los campos'), 'Falta el aviso tras reconectar');
  check(!target.querySelector('form, textarea') && !retry().disabled, 'Solo debe ofrecer la recarga');
  fits();
  store.connection = offline;
  await tick();
  check(retry().disabled, 'Recarga sin conexión');
  retry().click();
  check(reads === 1, 'Se consultó sin conexión');
  store.connection = online;
  await tick();
  retry().click();
  await settle();
  check(target.textContent.includes('Vuelve a intentarlo') && !retry().disabled, 'No permite repetir tras el error');

  // Ni el corte ni la caducidad permiten aplicar una lectura pendiente.
  let release!: () => void;
  api.listQuestions = () => new Promise((resolve) => { release = () => resolve([question]); });
  retry().click();
  await tick();
  check(retry().disabled, 'Recarga duplicable');
  store.connection = offline;
  release();
  await settle();
  check(!store.questions.length && retry().disabled, 'Se aplicó una lectura sin conexión');
  store.connection = online;
  await tick();
  retry().click();
  await tick();
  items = [{ ...item, expires_at_ms: Date.now() - 1 }];
  await store.loadAttention();
  await settle();
  check(!retry() && target.textContent.includes('caducó'), 'Se puede reintentar tras caducar');
  items = [];
  await store.loadAttention();
  release();
  await settle();
  check(!store.questions.length && !target.querySelector('.item') && !answers.length, 'Reapareció la caducada');

  const fresh = { ...question, id: 'nuevo' };
  const other = { ...item, key: 'question:otra', ref_id: 'otra' };
  items = [{ ...item, key: 'question:nuevo', ref_id: fresh.id }, other];
  await store.loadAttention();
  await settle();
  api.listQuestions = async () => [question, { ...fresh, bot_id: 'otro' }];
  retry().click();
  await settle();
  check(!store.questions.length && !target.querySelector('form'), 'Se aceptó el detalle de otra pregunta o bot');
  // Una lectura retenida de otra tarjeta o conexión no bloquea la actual.
  await select('otra');
  let failOld!: () => void;
  api.listQuestions = () => new Promise((_, reject) => { failOld = () => reject(new Error('Lectura antigua')); });
  retry().click();
  await select('nuevo');
  check(!retry().disabled, 'Otra tarjeta bloquea la recarga');
  await select('otra');
  check(retry().disabled, 'Se perdió la lectura de la otra tarjeta');
  store.connection = offline;
  await tick();
  store.connection = { ...online };
  await tick();
  check(!retry().disabled, 'La conexión anterior bloquea la recarga');
  api.listQuestions = () => new Promise((resolve) => { release = () => resolve([]); });
  retry().click();
  failOld();
  await settle();
  check(retry().disabled && !target.querySelector('.missing-detail .error'), 'La lectura antigua pisó la nueva');
  await select('nuevo');
  api.listQuestions = async () => [question, fresh];
  retry().click();
  await settle();
  release();
  await settle();
  const field = target.querySelector<HTMLInputElement>('input[aria-label="Destinatarios"]')!;
  field.value = 'Equipo';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  await tick();
  fits();
  const submit = target.querySelector<HTMLButtonElement>('button[type=submit]')!;
  api.answerForm = async () => { throw new Error('Envío rechazado'); };
  submit.click();
  await settle();
  check(!submit.disabled && field.value === 'Equipo', 'No permite reintentar tras el rechazo');
  let acknowledge!: () => void;
  api.answerForm = async (id, values) => {
    answers.push([id, values]);
    await new Promise<void>((resolve) => { acknowledge = resolve; });
    return { ...fresh, state: 'answered' };
  };
  submit.click();
  submit.click();
  await select('otra');
  check(!target.querySelector('.detail:not([hidden]) form'), 'La otra tarjeta muestra el formulario anterior');
  items = [items[0], { ...other, expires_at_ms: Date.now() - 1 }];
  await store.loadAttention();
  await settle();
  await select('nuevo');
  const returned = target.querySelector<HTMLInputElement>('input[aria-label="Destinatarios"]')!;
  if (!returned.disabled) {
    returned.value = 'Equipo';
    returned.dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
  }
  const again = target.querySelector<HTMLButtonElement>('button[type=submit]')!;
  check(again.disabled, 'Se puede reenviar al volver antes del acuse');
  again.click();
  acknowledge();
  await settle();
  check(JSON.stringify(answers) === JSON.stringify([['nuevo', { audience: ['Equipo'] }]]), 'Respuesta incorrecta o duplicada');
  check(!target.querySelector('form'), 'El formulario sigue activo');
}
