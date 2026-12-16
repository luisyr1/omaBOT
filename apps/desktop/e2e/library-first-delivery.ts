import { mount, tick, unmount } from 'svelte';
import BotLibraryTab from '../src/lib/BotLibraryTab.svelte';
import { api } from '../src/lib/api';

// Ejecutar en una página de prueba de Vite a 480 y 1280 px con un contenedor vacío.
export async function checkFirstDelivery(target: HTMLElement) {
  const name = 'resumen-huerto.md';
  const empty = 'Todavía no hay ficheros ni enlaces.';
  const original = api.botLibrary;
  const reset = () => [...target.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === 'Quitar filtros',
  );
  const delivery = () => target.querySelector('.entries button')?.textContent?.includes(name);
  try {
    for (const available of [false, true]) {
      let reads = 0;
      api.botLibrary = async () => {
        reads++;
        return {
          files: available ? [{ file: { source: 'workspace', path: name }, name, size: 42, message_id: null }] : [],
          links: [], limited: false,
        };
      };
      const view = mount(BotLibraryTab, { target, props: { botId: 'agente-ficticio' } });
      try {
        await tick();
        await tick();
        if (available && !delivery()) throw new Error('Falta la entrega inicial');
        const search = target.querySelector<HTMLInputElement>('input[type=search]')!;
        const filter = target.querySelector<HTMLSelectElement>('select')!;
        search.value = 'factura';
        search.dispatchEvent(new Event('input', { bubbles: true }));
        filter.value = 'pdf';
        filter.dispatchEvent(new Event('change', { bubbles: true }));
        await tick();
        if (!available) {
          if (!target.textContent?.includes(empty) || reset()) throw new Error('Se perdió el mensaje de biblioteca vacía');
          continue;
        }
        const button = reset();
        if (delivery() || !button || target.textContent?.includes(empty)) {
          throw new Error('Falta la opción de recuperar la entrega oculta');
        }
        button.click();
        await tick();
        if (search.value || filter.value !== 'all' || !delivery() || reset() || reads !== 1) {
          throw new Error('Quitar filtros debe recuperar la entrega sin volver a cargar la biblioteca');
        }
      } finally {
        await unmount(view);
      }
    }
  } finally {
    api.botLibrary = original;
  }
}
