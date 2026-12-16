import { mount, tick, unmount } from 'svelte';
import BotLibraryTab from '../src/lib/BotLibraryTab.svelte';
import { api } from '../src/lib/api';
import { checkFirstDelivery } from './library-first-delivery';

export async function checkSelection(target: HTMLElement) {
  await checkFirstDelivery(target);
  const { botLibrary, botLibraryBytes, openBotLibraryFile } = api;
  const bytes = (text: string) => new TextEncoder().encode(text).buffer;
  let finish!: (data: ArrayBuffer) => void;
  const opened: string[] = [];
  api.botLibrary = async () => ({
    files: ['resumen.md', 'agenda.md'].map(name => ({
      name, file: { source: 'workspace' as const, path: name }, size: 42, message_id: null,
    })),
    links: [], limited: false,
  });
  api.botLibraryBytes = (_, file) => {
    if ('path' in file && file.path === 'resumen.md') {
      return new Promise<ArrayBuffer>(resolve => { finish = resolve; });
    }
    return Promise.resolve(bytes('Reunión del lunes'));
  };
  api.openBotLibraryFile = async (_, file) => { opened.push('path' in file ? file.path : file.id); };
  const view = mount(BotLibraryTab, { target, props: { botId: 'agente-ficticio' } });
  try {
    await tick();
    await tick();
    const entry = (name: string) => [...target.querySelectorAll<HTMLButtonElement>('.entry')]
      .find(button => button.textContent?.includes(name))!;
    const search = target.querySelector<HTMLInputElement>('input[type=search]')!;
    const preview = () => target.querySelector('.preview')!;
    const open = () => target.querySelector<HTMLButtonElement>('.preview header button');
    entry('resumen.md').click();
    await tick();
    if (!preview().textContent?.includes('Cargando vista previa')) throw new Error('Falta la carga inicial');
    search.value = 'agenda.md';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
    const stale = !!open() || target.textContent?.includes('resumen.md');
    finish(bytes('Resumen tardío'));
    await tick();
    if (stale || open() || /resumen\.md|Resumen tardío/.test(target.textContent ?? '')) {
      throw new Error(`Entrega excluida visible: ${preview().textContent}`);
    }
    entry('agenda.md').click();
    await tick();
    await tick();
    if (preview().querySelector('.markdown')?.textContent?.trim() !== 'Reunión del lunes'
      || preview().querySelector('strong')?.textContent !== 'agenda.md') {
      throw new Error('La vista previa debe mostrar solo la agenda');
    }
    open()!.click();
    if (opened.join() !== 'agenda.md') throw new Error('Solo se puede abrir la agenda');
    const filter = target.querySelector<HTMLSelectElement>('select')!;
    filter.value = 'pdf';
    filter.dispatchEvent(new Event('change', { bubbles: true }));
    await tick();
    [...target.querySelectorAll('button')].find(button => button.textContent === 'Quitar filtros')!.click();
    await tick();
    if (!entry('resumen.md') || !entry('agenda.md') || open() || preview().querySelector('.markdown')) {
      throw new Error('Quitar filtros debe recuperar los ficheros sin volver a seleccionarlos');
    }

    // La apertura del resumen puede fallar mientras ya se está abriendo la agenda.
    let rejectSummary!: (error: Error) => void;
    let finishAgenda!: () => void;
    api.openBotLibraryFile = (_, file) => new Promise<void>((resolve, reject) => {
      if ('path' in file && file.path === 'resumen.md') rejectSummary = reject;
      else finishAgenda = resolve;
    });
    entry('resumen.md').click();
    await tick();
    open()!.click();
    await tick();
    if (!open()?.disabled) throw new Error('Falta la apertura pendiente del resumen');
    search.value = 'agenda.md';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
    entry('agenda.md').click();
    await tick();
    if (open()?.disabled !== false) throw new Error('La agenda heredó la apertura del resumen');
    open()!.click();
    rejectSummary(new Error('Fallo tardío del resumen'));
    finish(bytes('Resumen tardío'));
    await tick();
    await tick();
    if (!open()?.disabled || target.querySelector('[role=alert]')
      || preview().querySelector('.markdown')?.textContent?.trim() !== 'Reunión del lunes') {
      throw new Error('La respuesta del resumen alteró la apertura o la vista previa de la agenda');
    }
    finishAgenda();
    await tick();
    await tick();
    if (open()?.disabled !== false) throw new Error('La apertura de la agenda no terminó');
  } finally {
    await unmount(view);
    Object.assign(api, { botLibrary, botLibraryBytes, openBotLibraryFile });
  }
}
