// En una página aislada de Vite, sin iniciar la app ni el puente de Tauri:
// await (await import('/e2e/palette-first-result.ts')).checkPaletteFirstResult(document.body)
import { mount, tick, unmount } from 'svelte';
import CommandPalette from '../src/lib/CommandPalette.svelte';
import { api } from '../src/lib/api';
import { store } from '../src/lib/store.svelte';

function check(ok: unknown, detail: string) {
  if (!ok) throw new Error(detail);
}

export async function checkPaletteFirstResult(target: HTMLElement, openBy: 'enter' | 'click' = 'enter') {
  const { search, listRoutines } = api;
  const { connection, channels, messages, current, focusMessage, view, paletteOpen, paletteRoutines } = store;
  const fixtures = ['viaje azul', 'huerto verde', 'consulta fallida'].map((text, i) => ({
    id: `mensaje-${i}`, channel_id: `canal-${i}`, text, created_at_ms: 0,
    bot_id: null, streaming: false, attachments: [],
  }));
  store.channels = fixtures.map(m => ({ id: m.channel_id, name: m.channel_id, created_at_ms: 0 }));
  store.messages = Object.fromEntries(fixtures.map(m => [m.channel_id, [m]]));
  store.connection = { state: 'connected', socket: '' };
  store.paletteOpen = true;
  store.paletteRoutines = false;
  store.focusMessage = null;
  api.listRoutines = async () => [];
  const palette = mount(CommandPalette, { target });
  try {
    await tick();
    const input = target.querySelector<HTMLInputElement>('[role="combobox"]')!;
    const list = target.querySelector('#palette-list')!;
    const first = () => list.querySelector<HTMLButtonElement>('[role="option"]');
    const enter = () => input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    // En desarrollo Svelte envuelve el await de la búsqueda. Deja terminar las
    // microtareas de la respuesta y del render antes de leer la lista.
    const settleSearch = () => new Promise<void>(resolve => setTimeout(resolve, 0));

    // Espera a que se haga la petición, sin depender del retardo al teclear.
    function startSearch(message: typeof fixtures[number]) {
      const query = message.text;
      return new Promise<{ reply(): void; empty(): void; fail(): void }>((started, reject) => {
        const timeout = setTimeout(() => reject(new Error(`No se buscó «${query}»`)), 3000);
        api.search = q => new Promise((resolve, fail) => {
          clearTimeout(timeout);
          if (q !== query) return reject(new Error(`Consulta inesperada: ${q}`));
          started({
            reply: () => resolve({
              hits: [{
                kind: 'message', channel_id: message.channel_id, message_id: message.id,
                snippet: [{ text: q, hit: true }], created_at_ms: 0,
              }],
              took_ms: 42,
            }),
            empty: () => resolve({ hits: [], took_ms: 1 }),
            fail: () => fail('fallo simulado'),
          });
        });
        input.value = query;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
    }

    const [travel, garden, failed] = fixtures;
    (await startSearch(travel)).reply();
    await settleSearch();
    const previous = first()!;
    check(previous?.textContent?.includes(travel.text), 'Falta el resultado inicial');
    const pending = startSearch(garden);
    await tick();
    previous.click();
    check(store.paletteOpen && !store.focusMessage, 'El clic abrió la conversación anterior');
    check(!first() && !input.hasAttribute('aria-activedescendant'), 'Queda una opción antigua al escribir');
    const request = await pending;
    const delayed = new Promise<void>(resolve => setTimeout(resolve, 800));
    check(!first() && list.textContent?.includes('buscando…'), 'Hay resultados mientras se busca');
    enter();
    check(store.paletteOpen && !store.focusMessage, 'Intro abrió la conversación anterior');
    await delayed;
    request.reply();
    await settleSearch();
    check(first()?.textContent?.includes(garden.text), 'Falta el resultado tras la espera');

    (await startSearch(travel)).fail();
    await settleSearch();
    check(!first() && list.textContent?.includes('fallo simulado'), 'Falta el error de la consulta vigente');

    // Solo con la lista vacía se ve si un fallo tardío sustituye el mensaje vigente.
    const pendingFailure = await startSearch(failed);
    (await startSearch(garden)).empty();
    await settleSearch();
    check(list.textContent?.includes('Nada en las conversaciones.'), 'Se conserva el error anterior');
    pendingFailure.fail();
    await settleSearch();
    check(list.textContent?.includes('Nada en las conversaciones.'), 'Un fallo tardío sustituyó la lista vacía');

    // Las dos primeras peticiones terminan después de la tercera.
    const lateHit = await startSearch(travel);
    const lateError = await startSearch(failed);
    (await startSearch(garden)).reply();
    await settleSearch();
    lateHit.reply();
    await settleSearch();
    lateError.fail();
    await settleSearch();
    check(list.querySelectorAll('[role="option"]').length === 1 && first()?.textContent?.includes(garden.text)
      && !list.textContent?.includes('fallo simulado'), 'Una respuesta tardía alteró la lista');
    if (openBy === 'enter') enter();
    else first()!.click();
    await tick();
    check(!store.paletteOpen && store.current === garden.channel_id && store.focusMessage === garden.id,
      'No se abrió el mensaje vigente');
  } finally {
    await unmount(palette);
    Object.assign(api, { search, listRoutines });
    Object.assign(store, { connection, channels, messages, current, focusMessage, view, paletteOpen, paletteRoutines });
  }
}
