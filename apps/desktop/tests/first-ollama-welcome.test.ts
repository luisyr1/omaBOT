import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { build } from 'vite';

const entry = `
  import { mockIPC } from '@tauri-apps/api/mocks';
  import { createClassComponent } from 'svelte/legacy';
  import Onboarding from '../src/lib/Onboarding.svelte';
  import { store } from '../src/lib/store.svelte';

  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const expect = (ok, message) => { if (!ok) throw Error(message); };
  async function until(find, message) {
    for (let i = 0; i < 100; i++) {
      const value = find();
      if (value) return value;
      await settle();
    }
    throw Error(message);
  }
  const button = label => [...document.querySelectorAll('button')]
    .find(item => item.textContent.trim() === label);
  const engine = (id, models = [], state = 'ready') => ({
    id, display_name: id === 'ollama' ? 'Ollama' : 'Claude Code', kind: id === 'claude' ? 'cli' : 'api',
    available: true, status: { state }, models, has_api_key: false, needs_api_key: false,
  });
  const bot = { id: 'coordi', name: 'Coordi', engine: 'default', model: 'modelo-ajeno', is_front: true };

  export async function check() {
    let catalog = { engines: [], default_engine: 'ollama' };
    let holdBots = false;
    let releaseBots;
    const calls = [];
    mockIPC(async (command, args) => {
      const req = command === 'request' ? args.req : { type: command };
      calls.push(req);
      if (req.type === 'list_engines') return catalog;
      if (req.type === 'status') return { onboarding_bot_id: bot.id, default_engine: 'ollama' };
      if (req.type === 'list_bots') {
        if (holdBots) return new Promise(resolve => { releaseBots = () => resolve([bot]); });
        return [bot];
      }
      if (req.type === 'update_bot') return { bot: { ...bot, engine: req.engine, model: req.model } };
      throw Error('Petición inesperada: ' + req.type);
    });

    async function mount(savedEngine) {
      store.bots = [bot];
      store.status = { onboarding_bot_id: bot.id, default_engine: 'ollama' };
      store.engines = { ...catalog, checked_at_ms: 1 };
      store.enginesError = null;
      const completed = [];
      const guide = createClassComponent({ component: Onboarding, target: document.body, props: {
        bot, savedEngine,
        onEngine: id => guide.$set({ savedEngine: id }),
        onComplete: value => completed.push(value), onSkip: async () => {},
      } });
      await settle();
      return { guide, completed };
    }
    function giveName() {
      const field = document.querySelector('#guide-name');
      field.value = 'Bruma';
      field.dispatchEvent(new Event('input', { bubbles: true }));
    }
    async function finish(engineId, model) {
      if (document.querySelector('button')?.textContent.includes('Usar esta IA')) button('Usar esta IA').click();
      await settle();
      if (button('Siguiente')) button('Siguiente').click();
      await settle();
      expect(button('Abrir el chat'), 'No se llegó al paso de preparar a Coordi');
      giveName();
      button('Abrir el chat').click();
      await settle();
      const update = calls.filter(req => req.type === 'update_bot').at(-1);
      expect(update?.engine === engineId && update.model === model,
        'Configuración enviada incorrecta: ' + JSON.stringify(update));
    }

    const empty = await mount(undefined);
    expect(!button('Usar esta IA'), 'Ollama sin modelos ofreció continuar');
    expect(document.body.textContent.includes('No hay datos del catálogo'), 'El catálogo vacío no pide comprobar motores');
    catalog = { engines: [engine('ollama')], default_engine: 'ollama' };
    button('Volver a comprobar').click();
    await until(() => !store.enginesLoading && document.body.textContent.includes('Ollama está disponible, pero falta un modelo'),
      'El recheck del catálogo vacío anunció mal Ollama sin modelos');
    expect(document.body.textContent.includes('Descarga') && document.body.textContent.includes('ollama pull'),
      'Falta guiar la descarga explícita del modelo');
    expect(!document.body.textContent.includes('Ollama ya se puede elegir') && !button('Usar esta IA'),
      'Ollama sin modelos se anunció como seleccionable');

    catalog = { engines: [engine('ollama', [{ id: 'qwen3:8b', display_name: 'Qwen 3 8B' }])], default_engine: 'ollama' };
    button('Volver a comprobar').click();
    await until(() => !store.enginesLoading && document.body.textContent.includes('Ollama ya se puede elegir'),
      'Añadir un modelo no anunció que Ollama ya se puede elegir');
    expect(!button('Usar esta IA'), 'Ollama con modelos permitió seguir sin elegir uno');
    const picker = document.querySelector('#guide-ollama-model');
    expect(picker, 'Falta la selección explícita del modelo: ' + document.body.textContent);
    picker.value = 'qwen3:8b';
    picker.dispatchEvent(new Event('change', { bubbles: true }));
    await settle();
    expect(button('Usar esta IA'), 'La elección válida no habilitó Ollama');
    button('Usar esta IA').click();
    await settle();
    await finish('ollama', 'qwen3:8b');
    empty.guide.$destroy();

    // Cambiar de motor no debe pasar el model del Coordi a Claude.
    catalog = { engines: [engine('ollama', [{ id: 'qwen3:8b', display_name: 'Qwen 3 8B' }]), engine('claude')], default_engine: 'ollama' };
    bot.engine = 'default';
    bot.model = 'qwen3:8b';
    const changed = await mount('ollama');
    button('Elegir otra IA').click();
    await settle();
    const claudeCard = [...document.querySelectorAll('.engine-card')].find(card => card.textContent.includes('Claude Code'));
    expect(claudeCard?.querySelector('button'), 'Falta la tarjeta seleccionable de Claude: ' + document.body.textContent);
    claudeCard.querySelector('button').click();
    await settle();
    expect(document.querySelector('.selected-engine')?.textContent.includes('Claude Code'),
      'No se seleccionó Claude: ' + document.body.textContent);
    button('Siguiente').click();
    await settle();
    store.enginesError = 'No se pudo leer el catálogo de motores.';
    giveName();
    button('Abrir el chat').click();
    await settle();
    const changedUpdate = calls.filter(req => req.type === 'update_bot').at(-1);
    expect(changedUpdate?.engine === 'claude' && changedUpdate.model == null,
      'Claude heredó el modelo de Ollama: ' + JSON.stringify({ changedUpdate, calls }));
    changed.guide.$destroy();

    // Al retomar, un modelo instalado que ya pertenece a Ollama sigue elegido.
    bot.engine = 'ollama';
    bot.model = 'qwen3:8b';
    catalog = { engines: [engine('ollama', [{ id: 'qwen3:8b', display_name: 'Qwen 3 8B' }])], default_engine: 'ollama' };
    const resumed = await mount('ollama');
    expect(document.querySelector('.selected-engine')?.textContent.includes('Modelo: Qwen 3 8B'),
      'La reanudación perdió el modelo Ollama válido');
    resumed.guide.$destroy();

    // Una elección nueva de Beta no puede caer silenciosamente al Alpha anterior.
    bot.engine = 'default';
    bot.model = 'alpha';
    catalog = { engines: [engine('ollama', [
      { id: 'alpha', display_name: 'Alpha' }, { id: 'beta', display_name: 'Beta' },
    ])], default_engine: 'ollama' };
    const changedModel = await mount('ollama');
    button('Elegir otra IA').click();
    await settle();
    let modelPicker = document.querySelector('#guide-ollama-model');
    modelPicker.value = 'beta';
    modelPicker.dispatchEvent(new Event('change', { bubbles: true }));
    await settle();
    button('Usar esta IA').click();
    await settle();
    button('Siguiente').click();
    await settle();
    const updatesBeforeRefresh = calls.filter(req => req.type === 'update_bot').length;
    catalog = { engines: [engine('ollama', [{ id: 'alpha', display_name: 'Alpha' }])], default_engine: 'ollama' };
    window.dispatchEvent(new Event('focus'));
    await until(() => store.engines?.engines[0]?.models.length === 1 && !store.enginesLoading,
      'No se actualizó el catálogo reducido');
    expect(!button('Abrir el chat') && !button('Usar esta IA'), 'La elección Beta desapareció pero se habilitó Alpha');
    expect(calls.filter(req => req.type === 'update_bot').length === updatesBeforeRefresh,
      'Se escribió el Alpha anterior después de perder Beta');
    expect(changedModel.completed.length === 0, 'Se completó la guía tras perder Beta');
    changedModel.guide.$destroy();

    // El motor y el ID del modelo se revalidan tras esperar list_bots.
    catalog = { engines: [engine('ollama', [
      { id: 'alpha', display_name: 'Alpha' }, { id: 'beta', display_name: 'Beta' },
    ])], default_engine: 'ollama' };
    const raced = await mount('ollama');
    button('Elegir otra IA').click();
    await settle();
    modelPicker = document.querySelector('#guide-ollama-model');
    modelPicker.value = 'beta';
    modelPicker.dispatchEvent(new Event('change', { bubbles: true }));
    await settle();
    button('Usar esta IA').click();
    await settle();
    button('Siguiente').click();
    await settle();
    holdBots = true;
    giveName();
    button('Abrir el chat').click();
    await until(() => releaseBots, 'No se retuvo list_bots');
    const updatesBeforeRace = calls.filter(req => req.type === 'update_bot').length;
    catalog = { engines: [engine('ollama', [{ id: 'alpha', display_name: 'Alpha' }])], default_engine: 'ollama' };
    window.dispatchEvent(new Event('focus'));
    await until(() => store.engines?.engines[0]?.models.length === 1 && !store.enginesLoading,
      'No respondió la recarga de motores');
    releaseBots();
    holdBots = false;
    await settle();
    await settle();
    expect(calls.filter(req => req.type === 'update_bot').length === updatesBeforeRace,
      'Se envió update_bot con el modelo retirado mientras list_bots estaba retenido');
    expect(raced.completed.length === 0, 'Se completó la guía tras perder el modelo retenido');
    expect(document.body.textContent.includes('El motor o el modelo elegido ya no está disponible'),
      'No se pidió volver a elegir tras perder el modelo');
    raced.guide.$destroy();

    // Sin un sondeo correcto, la orientación refleja el estado y ofrece reintentar.
    for (const state of ['broken', 'unchecked']) {
      catalog = { engines: [engine('ollama', [], state)], default_engine: 'ollama' };
      const unavailable = await mount(undefined);
      const card = [...document.querySelectorAll('.engine-card')].find(item => item.textContent.includes('Ollama'));
      expect(card && !card.textContent.includes('Ollama está disponible'),
        'El estado ' + state + ' se describió como un sondeo listo');
      expect(button('Volver a comprobar'),
        'El estado ' + state + ' no ofrece reintento');
      expect(card.textContent.includes(state === 'broken' ? 'No está disponible' : 'Aún no se ha podido comprobar'),
        'Falta la orientación del estado ' + state);
      unavailable.guide.$destroy();
    }
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{ name: 'first-ollama-welcome', enforce: 'pre',
    load(id) { if (id.endsWith('/tests/first-ollama-welcome.test.ts')) return entry; } }],
  build: { write: false, target: 'esnext', lib: { entry: 'tests/first-ollama-welcome.test.ts', formats: ['iife'], name: 'Welcome' } },
});
const script = (Array.isArray(bundle) ? bundle[0] : bundle).output.find(item => item.type === 'chunk')!.code;
const jsdom = process.env.JSDOM === '1'
  ? createRequire(import.meta.url)('jsdom').JSDOM
  : undefined;

for (const width of [480, 1280]) {
  test(`Primera configuración de Ollama a ${width} px`, { skip: !jsdom }, async () => {
    const { JSDOM } = { JSDOM: jsdom };
    const dom = new JSDOM('<!doctype html><meta charset="utf-8"><body></body>', {
      url: 'https://app.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
    });
    Object.assign(dom.window, { innerWidth: width, structuredClone,
      matchMedia: (query: string) => ({ matches: width <= Number(query.match(/max-width: (\\d+)px/)?.[1]), addEventListener() {}, removeEventListener() {} }),
    });
    dom.window.Element.prototype.getAnimations = () => [];
    await dom.window.eval(script + '\nWelcome.check()');
    dom.window.close();
  });
}
