// Comando sugerido para instalar o actualizar las CLIs de motor (#230), sin interfaz.
// `npm run test:unit` (node --test con los tipos borrados).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { INSTALL_DISCLAIMER, installLead } from '../src/lib/engineinstall.ts';

const cases = [
  ['install', 'omarchy', 'Omarchy'],
  ['update', 'omarchy', 'Omarchy'],
  ['install', 'npm', 'npm'],
  ['update', 'npm', 'npm'],
  ['install', 'pacman', 'pacman'],
  ['update', 'pacman', 'pacman'],
  ['install', 'official', 'instalador oficial'],
  ['update', 'official', 'instalador oficial'],
] as const;

for (const [action, method, label] of cases) {
  test(`presenta ${action} para el origen ${method}`, () => {
    const verb = action === 'install' ? 'instalarla' : 'actualizarla';
    assert.equal(
      installLead({ action, method, command: 'comando ficticio' }),
      `Para ${verb} (${label}):`,
    );
  });
}

test('deja claro que omaBOT no ejecuta el comando', () => {
  assert.match(INSTALL_DISCLAIMER, /no lo ejecuta/);
  assert.match(INSTALL_DISCLAIMER, /cópialo y pégalo en una terminal/);
});
