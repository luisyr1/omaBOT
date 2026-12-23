import { mockIPC } from '@tauri-apps/api/mocks';
import { mount, tick, unmount } from 'svelte';
import '../src/app.css';
import App from '../src/App.svelte';
import { guideAccess, guideEngine, guideProgress, saveGuideAccess, saveGuideEngine, saveGuideProgress } from '../src/lib/onboarding';
import { store } from '../src/lib/store.svelte';
import type { Bot } from '../src/lib/types';

const coordi: Bot = {
  id: 'principal-ficticio', name: 'Coordi', engine: 'fake', is_front: true, mascot_seed: 7, created_at_ms: 1,
  mascot: { kind: 'nube', material: 'mixto', eyes: 'puntos', gaze: 'frente', color: '#7aa2f7' },
};

async function settle() {
  await tick();
  // Deja que se monten también las vistas de carga diferida y reciban las lecturas simuladas.
  await new Promise(resolve => setTimeout(resolve, 0));
}

function button(label: string) {
  const control = [...document.querySelectorAll('button')].find(item => item.textContent?.trim() === label);
  if (!control || control.disabled) throw Error('Acción no disponible: ' + label);
  return control;
}

async function click(label: string) {
  const control = button(label);
  control.focus();
  control.click();
  await settle();
}

function checkFocus(element: Element | null) {
  if (!element || document.activeElement !== element) throw Error('Foco perdido en ' + element?.textContent);
  const box = element.getBoundingClientRect();
  if (!box.width || box.left < 0 || box.right > innerWidth || box.bottom < 0 || box.top >= innerHeight) {
    throw Error('Foco fuera de la vista: ' + element.textContent);
  }
}

export async function checkNavigation(route: 'equipo' | 'directa' | 'forja' | 'opcional' | 'bienvenida', reopenForge?: 'chat' | 'onboarding') {
  const memory = new Map<string, string>();
  Object.defineProperty(window, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => memory.get(key) ?? null,
    setItem: (key: string, value: string) => memory.set(key, value),
    removeItem: (key: string) => memory.delete(key),
  } });
  const unexpected: string[] = [];
  store.status = {
    type: 'status', daemon_version: 'ficticio', protocol_version: 1, uptime_ms: 1,
    bots: 1, channels: 1, default_engine: 'fake',
  };
  mockIPC((command, args) => {
    const action = command === 'request' ? (args as { req: { type: string } }).req.type : command;
    switch (action) {
      case 'update_profile': return 'omabot';
      case 'run_update': return undefined;
      case 'status': return store.status;
      case 'list_bots': return [coordi];
      case 'list_templates': return { templates: [] };
      case 'get_permission_mode': return { global: 'auto', effective: 'auto' };
      case 'get_compaction_threshold': return { percent: 80 };
      case 'list_plugins': return { plugins: [] };
      default: unexpected.push(action);
    }
  }, { shouldMockEvents: true });
  store.connection = { state: 'connected', socket: 'ficticio' };
  store.bots = [coordi];
  store.engines = { default_engine: 'fake', checked_at_ms: 1, engines: [{
    id: 'fake', display_name: 'Motor ficticio', kind: 'cli', available: true, status: { state: 'ready' },
    models: [], has_api_key: false, needs_api_key: false,
  }] };
  const { id, engine } = coordi;
  const review = route !== 'bienvenida';
  saveGuideEngine(id, engine);
  saveGuideAccess(id, engine);
  saveGuideProgress(id, review ? 'complete' : 'team');
  // El almacén ya contiene la respuesta del daemon ficticio.
  const start = store.start;
  store.start = async () => {};
  const open = (kind: 'onboarding' | 'chat' = review ? 'onboarding' : 'chat') => {
    store.view = { kind };
    return mount(App, { target: document.body });
  };
  let view = open();
  try {
    await settle();
    const direct = route === 'forja' || route === 'directa';
    const launcher = direct ? 'Conectar un servicio de proyectos' : 'Configurar equipo';
    if (route === 'forja') {
      await click('Configurar equipo');
      await click('Atrás');
      checkFocus(button('Configurar equipo'));
    }
    if (review) await click(launcher);
    if (route === 'opcional') {
      await click('Conectar un servicio de proyectos (opcional)');
      if (guideProgress(id) !== 'forge') throw Error('No se guardó la forja del equipo');
      if (!reopenForge) {
        await click('Configurar equipo');
        await click('Atrás');
      }
    }
    if (direct || route === 'opcional') {
      if (guideProgress(id) !== 'forge') throw Error('No se guardó la forja visible');
      if (reopenForge === 'chat') {
        if (innerWidth <= 720) await click('Menú');
        const chat = document.querySelector<HTMLButtonElement>('nav button[aria-label="Conversaciones"]');
        if (!chat || chat.closest('[inert]')) throw Error('Conversaciones no está disponible en la barra');
        chat.focus();
        chat.click();
        await settle();
        if (store.view.kind !== 'chat' || !document.querySelector('#msg')) {
          throw Error('Conversaciones no abrió el editor del chat');
        }
      }
      if (reopenForge) {
        await unmount(view);
        view = open(reopenForge);
        await settle();
        if (store.view.kind !== 'onboarding') throw Error('No se recuperó la revisión en Ajustes');
      }
      if (!document.querySelector('#guide-title')?.textContent?.includes('Conecta GitHub')) {
        throw Error('No se reabrió la forja');
      }
      checkFocus(document.querySelector('#guide-title'));
    }
    if (route === 'opcional') {
      await click('Atrás');
      if (guideProgress(id) !== 'team') throw Error('No se recuperó el equipo');
      checkFocus(document.querySelector('#team-guide-title'));
    }
    await click('Atrás');
    const title = review ? 'Retomar la guía' : 'Prepara a Coordi';
    if (document.querySelector('#guide-title')?.textContent?.trim() !== title) throw Error('No se volvió a ' + title);
    checkFocus(review ? button(launcher) : document.querySelector('#guide-title'));

    await unmount(view);
    view = open();
    await settle();
    const heading = document.querySelector('#guide-title');
    if (heading?.textContent?.trim() !== title || guideProgress(id) !== (review ? 'complete' : 'engine')) {
      throw Error('Paso incorrecto al reabrir: ' + guideProgress(id));
    }
    checkFocus(heading);
    if (guideEngine(id) !== engine || guideAccess(id) !== engine || store.bots.length !== 1 ||
        store.front?.id !== id || !(document.querySelector<HTMLInputElement>('#guide-name')?.value ?? document.querySelector('.coordi')?.textContent)?.includes('Coordi') ||
        (review && !document.querySelector('.coordi')?.textContent?.includes('Nube')) ||
        !document.body.textContent?.includes('Motor ficticio') || document.querySelector('input[type=password]')) {
      throw Error('Se perdió la configuración de Coordi');
    }
    if (unexpected.length) throw Error('Acciones inesperadas: ' + unexpected.join(', '));
  } finally {
    store.start = start;
    await unmount(view);
  }
}
