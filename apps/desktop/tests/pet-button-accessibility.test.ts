import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { build } from 'vite';

const require = createRequire(import.meta.url);
let enabled = true;
try {
  require.resolve('jsdom');
} catch {
  enabled = false;
  if (process.env.JSDOM === '1') throw new Error('JSDOM=1 pero jsdom no está disponible en la ruta de módulos');
}

const bundle = enabled && await build({
  logLevel: 'error',
  plugins: [{
    name: 'pet-button-accessibility',
    enforce: 'pre',
    resolveId(id, importer) {
      if (id === './templates.svelte' && importer?.endsWith('/src/lib/look.ts')) return '\0pet-button-templates';
      return null;
    },
    load(id) {
      if (id === '\0pet-button-templates') return 'export function templateById() { return undefined; }';
      if (id.endsWith('/tests/pet-button-accessibility.test.ts')) return `
        export { mount, unmount, tick } from 'svelte';
        export { default as PetButton } from '../src/lib/PetButton.svelte';
      `;
    },
  }],
  build: {
    write: false,
    target: 'esnext',
    lib: { entry: 'tests/pet-button-accessibility.test.ts', name: 'PetButtonTest', formats: ['iife'] },
  },
});

test('PetButton: nombre por bot, teclado, mascota decorativa y un anuncio al activar', {
  skip: !enabled && 'Falta jsdom en la ruta de módulos',
}, async t => {
  assert.ok(bundle);
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const { JSDOM } = require('jsdom');
  const dom = new JSDOM('<!doctype html><body><div id="app"></div></body>', {
    runScripts: 'outside-only',
    pretendToBeVisual: true,
  });
  t.after(() => dom.window.close());
  const { window } = dom;
  Object.assign(window, { requestAnimationFrame: (callback: FrameRequestCallback) => window.setTimeout(callback, 0) });
  const { mount, unmount, tick, PetButton } = window.eval(
    output.find(item => item.type === 'chunk')!.code + '\nPetButtonTest',
  );
  const bots = [
    { name: 'Coordi de prueba', mascot_seed: 11 },
    { name: 'Redactor de prueba', mascot_seed: 22 },
  ];
  const app = window.document.querySelector('#app')!;
  const roots = bots.map(() => window.document.createElement('div'));
  app.append(...roots);
  const views = bots.map((bot, index) => mount(PetButton, {
    target: roots[index],
    props: { bot, state: 'idle', size: 40, pad: 4, still: true },
  }));
  await tick();

  const buttons = roots.map(root => root.querySelector('button.pet'));
  assert.ok(buttons.every((button): button is HTMLButtonElement => !!button));
  for (const [index, button] of buttons.entries()) {
    assert.ok(button instanceof window.HTMLButtonElement, 'la mascota debe estar dentro de un botón nativo');
    assert.equal(button.type, 'button');
    assert.ok(button.tabIndex >= 0, 'el botón debe entrar en el orden de tabulación');
    assert.equal(button.disabled, false, 'cada bot debe estar habilitado');
    assert.equal(button.getAttribute('aria-label'), `Acariciar a ${bots[index].name}`);
    const mascot = button.querySelector(':scope > span[aria-hidden="true"]');
    assert.ok(mascot?.querySelector('svg[role="img"]'), 'la ilustración queda oculta dentro de la etiqueta del botón');
    assert.ok(mascot?.querySelector('svg')?.closest('[aria-hidden="true"]'), 'la mascota debe ser decorativa');
  }

  const message = '¡Gracias por la caricia!';
  const statuses = roots.map(root => root.querySelector('[role="status"]'));
  function assertOneAnnouncement(index: number) {
    const root = roots[index]!;
    const status = statuses[index];
    const announcements = root.querySelectorAll('[aria-live], [role="status"], [role="alert"]');
    assert.equal(announcements.length, 1, `instancia ${index} debe tener una sola región de anuncio`);
    assert.equal(announcements[0], status, `instancia ${index}: región de anuncio incorrecta`);
    assert.ok(status, `instancia ${index}: falta la región status`);
    assert.equal(status?.closest('[aria-hidden="true"], [hidden], [inert]'), null,
      `instancia ${index}: el anuncio no puede estar oculto o inerte`);
    assert.notEqual(status?.getAttribute('aria-live')?.toLowerCase(), 'off',
      `instancia ${index}: la región de anuncio no puede estar desactivada`);
  }
  for (let index = 0; index < roots.length; index++) {
    assertOneAnnouncement(index);
    assert.equal(statuses[index]?.textContent?.trim(), '', `instancia ${index}: debe empezar vacía`);
    assert.equal(buttons[index]?.closest('[aria-hidden="true"]'), null, `instancia ${index}: el botón no puede estar oculto`);
  }

  // JSDOM no implementa la activación nativa del teclado. Se verifican el foco y la semántica,
  // y se simulan Intro y Espacio con keydown/keyup más el click que generaría el navegador.
  async function activate(index: number, key: 'Enter' | ' ') {
    const button = buttons[index]!;
    button.focus();
    assert.equal(window.document.activeElement, button, `botón ${index}: debe poder enfocarse con teclado`);
    assert.equal(button.disabled, false, `botón ${index}: no debe estar deshabilitado`);
    const down = new window.KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
    const downAccepted = button.dispatchEvent(down);
    const up = new window.KeyboardEvent('keyup', { key, bubbles: true, cancelable: true });
    const upAccepted = button.dispatchEvent(up);
    assert.ok(downAccepted && upAccepted, `botón ${index}: no debe cancelar ${key === ' ' ? 'Espacio' : 'Intro'}`);
    button.click();
    await tick();
    for (let botIndex = 0; botIndex < roots.length; botIndex++) assertOneAnnouncement(botIndex);
    assert.deepEqual(statuses.map(status => status?.textContent?.trim() ?? ''),
      bots.map((_, botIndex) => botIndex === index ? message : ''),
      `solo debe anunciar la instancia ${index}`);
    assert.equal(button.querySelectorAll('.heart').length, 1, `botón ${index}: falta el corazón decorativo`);
    assert.equal(button.querySelector('.heart')?.getAttribute('aria-hidden'), 'true', `botón ${index}: el corazón no debe anunciarse`);
  }

  await activate(0, 'Enter');
  await new Promise(resolve => window.setTimeout(resolve, 900));
  await tick();
  assert.deepEqual(statuses.map(status => status?.textContent?.trim() ?? ''), ['', ''], 'la región debe vaciarse al terminar la reacción');
  assert.equal(buttons[0]?.querySelector('.heart'), null, 'la reacción de la primera mascota debe terminar');
  assert.equal(buttons[1]?.querySelector('.heart'), null, 'activar la primera no debe animar la segunda');

  await activate(1, ' ');

  for (const view of views) await unmount(view);
});
