// Pruebas de scripts/licencias-npm.mjs: node --test scripts/licencias-npm.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { admitida, revisar } from './licencias-npm.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

test('admite licencias permisivas y alternativas con OR', () => {
  assert.ok(admitida('MIT'));
  assert.ok(admitida('Apache-2.0 OR MIT'));
  assert.ok(admitida('(MIT OR GPL-3.0-only)'));
  assert.ok(admitida('MIT AND ISC'));
  assert.ok(admitida('OFL-1.1'));
});

test('rechaza copyleft, licencias ausentes y AND con una no admitida', () => {
  assert.ok(!admitida('GPL-3.0-only'));
  assert.ok(!admitida('AGPL-3.0-or-later'));
  assert.ok(!admitida('MIT AND GPL-2.0-only'));
  assert.ok(!admitida(undefined));
  assert.ok(!admitida(''));
  assert.ok(!admitida('(MIT AND ISC) OR GPL-3.0-only'));
});

test('revisa el lockfile ignorando la raíz y los enlaces locales', () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      '': { license: 'GPL-3.0-only' },
      'node_modules/bueno': { version: '1.0.0', license: 'MIT' },
      'node_modules/a/node_modules/malo': { version: '2.0.0', license: 'GPL-3.0-only' },
      'node_modules/local': { link: true },
    },
  };
  assert.deepEqual(revisar(lock), ['malo@2.0.0: GPL-3.0-only']);
});

test('admite axe-core solo como dependencia de desarrollo', () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      '': { devDependencies: { 'axe-core': '4.14.1' } },
      'node_modules/axe-core': { version: '4.14.1', license: 'MPL-2.0', dev: true },
    },
  };
  assert.deepEqual(revisar(lock), []);
});

test('rechaza axe-core si pasa a producción o deja de ser solo de desarrollo', () => {
  const base = {
    lockfileVersion: 3,
    packages: {
      '': { devDependencies: { 'axe-core': '4.14.1' } },
      'node_modules/axe-core': { version: '4.14.1', license: 'MPL-2.0', dev: true },
    },
  };
  const productionDependency = structuredClone(base);
  productionDependency.packages[''].dependencies = { 'axe-core': '4.14.1' };
  assert.equal(revisar(productionDependency).length, 1);

  const notDev = structuredClone(base);
  notDev.packages['node_modules/axe-core'].dev = false;
  assert.equal(revisar(notDev).length, 1);
});

test('rechaza otros paquetes MPL-2.0', () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      '': {},
      'node_modules/otro-paquete': { version: '1.0.0', license: 'MPL-2.0', dev: true },
    },
  };
  assert.deepEqual(revisar(lock), ['otro-paquete@1.0.0: MPL-2.0']);
});

test('impide importar axe-core desde el código de la app distribuida', () => {
  const source = join(root, 'apps/desktop/src');
  const files = [];
  function collect(directory) {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) collect(path);
      else if (/\.(?:js|ts|svelte)$/.test(entry.name)) files.push(path);
    }
  }
  collect(source);
  for (const path of files) {
    assert.ok(!readFileSync(path, 'utf8').includes('axe-core'), `${path} referencia axe-core`);
  }
});
