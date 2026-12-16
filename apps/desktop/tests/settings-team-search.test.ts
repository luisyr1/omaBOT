import assert from 'node:assert/strict';
import { test } from 'node:test';
import { matchesSetting, SETTINGS_PAGES } from '../src/lib/settings.ts';

const search = (query: string) => SETTINGS_PAGES.filter((page) => matchesSetting(query, page)).map((page) => page.kind);

for (const query of ['crear equipo', 'añadir compañero', 'agregar bots', 'preparar equipo']) {
  test(`«${query}» encuentra «Preparar el equipo» en Ajustes`, () => {
    assert.deepEqual(search(query), ['team']);
  });
}

test('«cambiar contraseña» no ofrece preparar el equipo', () => {
  assert.ok(!search('cambiar contraseña').includes('team'));
});
