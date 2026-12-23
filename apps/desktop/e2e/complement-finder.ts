// Buscador de complementos (#933) dentro de Ajustes, con datos ficticios y sin daemon.
import axe from 'axe-core';
import { mount, tick } from 'svelte';
import '../src/app.css';
import { api } from '../src/lib/api';
import SettingsView from '../src/lib/SettingsView.svelte';
import { store } from '../src/lib/store.svelte';
import type { GatewayStatus, Plugin } from '../src/lib/types';

const calls: string[] = [];
const gitea: Plugin = {
  id: 'forja-ficticia', kind: 'gitea', display_name: 'Forja ficticia', enabled: true,
  config: { base_url: 'https://forja.example', default_repo: 'equipo/ejemplo' },
  secrets: ['token'], identity: 'cuenta-ficticia', created_at_ms: 0,
};
const gateways = (['telegram', 'slack', 'discord'] as const).map((kind): GatewayStatus => ({
  kind, configured: false, enabled: false, dm_only: true, state: 'off', chats: [],
}));

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
// `details` emite «toggle» en una tarea posterior: no basta con esperar a Svelte.
const settle = async () => {
  await tick();
  await new Promise((resolve) => setTimeout(resolve, 20));
  await tick();
};

export async function checkFinder(target: HTMLElement) {
  for (const name of Object.keys(api) as (keyof typeof api)[]) {
    Object.assign(api, { [name]: async () => { calls.push(name); throw new Error(`Llamada inesperada: ${name}`); } });
  }
  api.listPlugins = async () => [gitea];
  api.gatewayStatus = async () => gateways;
  api.openAiApiStatus = async () => ({ enabled: false, port: 0, base_url: null });
  store.connection = { state: 'connected', socket: 'ficticio' };
  store.gateways = Object.fromEntries(gateways.map((gateway) => [gateway.kind, gateway]));
  store.gatewaysLoaded = true;
  store.view = { kind: 'plugins' };
  mount(SettingsView, { target, props: { onOpenGuideChat: () => {} } });
  await settle();

  const cards = () => [...target.querySelectorAll<HTMLElement>('[data-complement]')].map((card) => card.dataset.complement).join();
  const card = (id: string) => target.querySelector<HTMLElement>(`[data-complement="${id}"]`)!;
  const button = (text: string, root: ParentNode = target) =>
    [...root.querySelectorAll('button')].find((item) => item.textContent?.trim() === text);
  const search = () => target.querySelector<HTMLInputElement>('.finder input[type=search]')!;
  const ask = async (query: string) => {
    search().value = query;
    search().dispatchEvent(new Event('input', { bubbles: true }));
    await settle();
  };
  const press = async (item: HTMLElement | undefined) => {
    check(item, 'Falta un control');
    item.focus();
    check(document.activeElement === item, `No se puede enfocar: ${item.textContent}`);
    item.click();
    await settle();
  };

  // Estado vacío: se sale de él con «Quitar filtros», que devuelve el foco al buscador.
  const all = cards();
  const category = target.querySelector<HTMLSelectElement>('.finder select')!;
  category.value = 'code';
  category.dispatchEvent(new Event('change', { bubbles: true }));
  await ask('correo');
  check(cards() === '', 'La búsqueda sin coincidencias debe quedar vacía');
  check(target.querySelector('.finder [role=status]')?.textContent?.includes('Ningún complemento'), 'Falta el aviso de estado vacío');
  await press(button('Quitar filtros'));
  check(cards() === all && category.value === '' && search().value === '', 'Quitar filtros no restaura el catálogo');
  check(document.activeElement === search(), 'Quitar filtros debe llevar el foco al buscador');

  // La forja guardada se consulta sin cambiarla y se vuelve a su ficha.
  await ask('revisar un PR');
  check(cards() === 'github,gitea', `Forjas: ${cards()}`);
  await press(card('gitea').querySelector('summary')!);
  check(card('gitea').textContent?.includes('@cuenta-ficticia'), 'Falta la cuenta de la forja');
  check(card('gitea').querySelector('[data-effective]')?.textContent?.includes('ningún agente'), 'Faltan los permisos efectivos');
  await press(button('Ir a la configuración de Gitea / Forgejo'));
  const form = target.querySelector<HTMLFormElement>('form[data-kind="gitea"]')!;
  check(form.contains(document.activeElement), 'Falta el foco en la conexión de Gitea');
  check([...form.querySelectorAll('input')].some((input) => input.value === 'equipo/ejemplo'), 'La conexión ha cambiado');
  await press(button('Volver a la búsqueda'));
  check(card('gitea').contains(document.activeElement), 'No se vuelve a la ficha de Gitea');
  await press(card('github').querySelector('summary')!);
  await press(button('Ir a la configuración de GitHub'));
  check((document.activeElement as HTMLElement).dataset.add === 'github', 'GitHub debe llevar a su alta');
  check(!target.querySelector('form[data-kind="github"]'), 'Consultar GitHub no debe iniciar un alta');

  // Una pasarela vive en otra vista: al volver se conservan la consulta y la ficha abierta.
  await ask('hablar desde el móvil');
  await press(card('slack').querySelector('summary')!);
  await press(button('Ir a la configuración de Slack'));
  check(store.view.kind === 'gateways' && target.querySelector('.gateway h3')?.textContent === 'Slack', 'No se abre Slack');
  await press(button('Volver a la búsqueda de complementos'));
  check(search().value === 'hablar desde el móvil' && cards() === 'telegram,slack,discord', 'Se ha perdido la búsqueda');
  check(card('slack').querySelector('details')?.open && card('slack').contains(document.activeElement), 'No se vuelve a la ficha de Slack');

  // Lo pendiente solo enseña un ejemplo, que se descarta sin dejar rastro.
  await ask('correo');
  check(cards() === 'gmail,outlook', `Correo: ${cards()}`);
  const gmail = card('gmail');
  await press(gmail.querySelector('summary')!);
  await press(button('Ver ejemplo ficticio', gmail));
  check(gmail.textContent?.includes('Gmail no está conectado') && !gmail.querySelector('.pill.ok'), 'El ejemplo parece una conexión');
  await press(button('Descartar ejemplo', gmail));
  check(!gmail.querySelector('.demo') && button('Ver ejemplo ficticio', gmail) === document.activeElement, 'El ejemplo no se descarta');
  await press(button('Ver ejemplo ficticio', gmail));

  check(calls.length === 0, `Llamadas al daemon: ${calls.join()}`);
  check(document.documentElement.scrollWidth <= innerWidth, `Desborda: ${document.documentElement.scrollWidth} px`);
  // La ficha entra desvaneciéndose: medir el contraste a medias da un falso fallo.
  for (const animation of document.getAnimations()) {
    if (Number.isFinite(Number(animation.effect?.getComputedTiming().endTime))) animation.finish();
  }
  const { violations } = await axe.run(target.querySelector('.finder')!);
  check(!violations.length, violations.map((v) => `${v.id}: ${v.nodes[0].html}`).join(' / '));
}
