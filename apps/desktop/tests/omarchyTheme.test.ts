import assert from 'node:assert/strict';
import test from 'node:test';
import { blend, contrast, mascotThemeColor, mascotThemeOpacity, MASCOT_COLORS, nearestColor } from '../src/lib/mascotPalette.ts';
import { omarchySession } from '../src/lib/omarchySession.ts';
import { omarchyTheme } from '../src/lib/omarchyTheme.ts';
import { initSkin, setSkin, updateOmarchyTheme } from '../src/lib/skin.ts';

const colors = { background: '#111111', foreground: '#eeeeee', accent: '#ee8800' };

test('Omarchy exige colores base legibles y no pasa CSS externo', () => {
  assert.equal(omarchyTheme({ colors: { background: '#111111' } }), null);
  assert.equal(omarchyTheme({ colors: { ...colors, foreground: '#222222' } }), null);
  assert.equal(omarchyTheme({ colors: { ...colors, accent: 'url(https://example.invalid)' } }), null);
  const theme = omarchyTheme({ colors, font: 'mal"; color: red' });
  assert.ok(theme);
  assert.equal(theme.tokens.sans, undefined);
  assert.equal(omarchyTheme({ colors, font: 'Fuente 2' })?.tokens.sans, '"Fuente 2", system-ui, sans-serif');
  for (const pair of [colors, { background: '#eeeeee', foreground: '#111111', accent: '#005599' }]) {
    const palette = omarchyTheme({ colors: pair })?.tokens;
    assert.ok(palette);
    for (const name of ['text', 'red', 'blue', 'green', 'yellow', 'muted']) {
      for (const surface of ['bg', 'bg-dark', 'surface']) {
        assert.ok(contrast(palette[name], palette[surface]) >= 4.5);
      }
    }
    assert.equal(mascotThemeColor(nearestColor('#7aa2f7'), palette), palette.blue);
    const backgrounds = [palette.bg, palette.surface, palette['bg-dark'], palette.user];
    for (const swatch of MASCOT_COLORS) {
      const ink = mascotThemeColor(swatch, palette);
      for (const alpha of [0.1, 0.35]) {
        const opacity = mascotThemeOpacity(ink, alpha, backgrounds);
        for (const base of backgrounds) assert.ok(contrast(ink, blend(ink, base, opacity)) >= 3);
      }
    }
  }
});

test('cierra y reabre el seguimiento sin listeners duplicados ni eventos viejos', async () => {
  const listeners = new Set<(id: number, value: unknown) => void>();
  const calls: [boolean, number][] = [];
  const received: unknown[] = [];
  const follow = omarchySession(async (receive) => {
    listeners.add(receive);
    return () => { listeners.delete(receive); };
  }, async (active, id) => { calls.push([active, id]); }, (value) => received.push(value));
  await follow(true);
  assert.equal(listeners.size, 1);
  const stale = [...listeners][0];
  await follow(false);
  assert.equal(listeners.size, 0);
  await follow(true);
  assert.equal(listeners.size, 1);
  stale(1, 'viejo');
  for (const listener of listeners) {
    listener(1, 'viejo');
    listener(3, 'actual');
  }
  assert.deepEqual(received, ['actual']);
  const pending = follow(true);
  await follow(false);
  await pending;
  assert.equal(listeners.size, 0);
  assert.deepEqual(calls, [[true, 1], [false, 2], [true, 3], [false, 5]]);
});

test('un fallo diferido de apertura o cierre anterior no borra el tema reabierto', async () => {
  for (const failingOperation of [1, 2]) {
    const failure = Promise.withResolvers<void>();
    let receive: ((id: number, value: unknown) => void) | undefined;
    const received: unknown[] = [];
    const follow = omarchySession(async (callback) => {
      receive = callback;
      return () => { receive = undefined; };
    }, async (_, id) => {
      if (id === failingOperation) await failure.promise;
    }, (value) => received.push(value));

    const opening = follow(true);
    await Promise.resolve();
    const closing = follow(false);
    await follow(true);
    receive?.(3, 'tema nuevo');
    failure.reject(new Error('fallo de una sesión anterior'));
    await Promise.all([opening, closing]);
    assert.deepEqual(received, ['tema nuevo']);
  }
});

test('al perder el tema se eliminan sus tokens sin modificar la elección guardada', (t) => {
  const styles = new Map<string, string>();
  const dataset: Record<string, string> = { skin: 'calido' };
  let saved = 'calido';
  const stubs = {
    document: { documentElement: { dataset, style: {
      setProperty: styles.set.bind(styles), removeProperty: styles.delete.bind(styles),
    } } },
    window: { addEventListener() {} },
    localStorage: { getItem: () => saved, setItem: (_: string, value: string) => { saved = value; } },
  };
  const original = Object.getOwnPropertyDescriptors(globalThis);
  for (const [key, value] of Object.entries(stubs)) {
    Object.defineProperty(globalThis, key, { value, configurable: true });
  }
  t.after(() => {
    for (const key of Object.keys(stubs)) {
      if (original[key]) Object.defineProperty(globalThis, key, original[key]);
      else Reflect.deleteProperty(globalThis, key);
    }
  });
  const theme = omarchyTheme({ colors, font: 'Fuente 2' });
  const secondTheme = omarchyTheme({
    colors: { background: '#eeeeee', foreground: '#111111', accent: '#005599' },
    font: 'Fuente Dos',
  });
  assert.ok(theme && secondTheme);
  initSkin();
  updateOmarchyTheme(theme);
  assert.equal(dataset.skin, 'calido');
  assert.equal(styles.size, 0);
  setSkin('omarchy');
  assert.equal(styles.get('--bg'), colors.background);
  assert.equal(styles.get('--sans'), '"Fuente 2", system-ui, sans-serif');
  updateOmarchyTheme(secondTheme);
  assert.equal(styles.get('--bg'), '#eeeeee');
  assert.equal(styles.get('--sans'), '"Fuente Dos", system-ui, sans-serif');
  updateOmarchyTheme(null);
  assert.equal(dataset.skin, 'noche');
  assert.equal(styles.size, 0);
  assert.equal(saved, 'omarchy');
  updateOmarchyTheme(theme);
  assert.equal(dataset.skin, 'omarchy');
  assert.equal(styles.get('--bg'), colors.background);
  assert.equal(styles.get('--sans'), '"Fuente 2", system-ui, sans-serif');
  setSkin('grafito');
  assert.equal(dataset.skin, 'grafito');
  assert.equal(styles.size, 0);
  updateOmarchyTheme(secondTheme);
  assert.equal(dataset.skin, 'grafito');
  assert.equal(styles.size, 0);
});
