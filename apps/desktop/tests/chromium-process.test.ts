import assert from 'node:assert/strict';
import test from 'node:test';
import { chromiumFailure, chromiumTitle, chromiumUnavailable } from './chromium-process.ts';

test('solo omite la falta de Chromium o un bloqueo de arranque acreditado', () => {
  assert.equal(chromiumUnavailable({ error: { code: 'ENOENT' }, status: null }), true);
  assert.equal(chromiumUnavailable({
    error: { code: 'EPERM' }, status: null,
    stderr: 'setsockopt: Operation not permitted',
  }), true);
  assert.equal(chromiumUnavailable({
    error: { code: 'ETIMEDOUT' }, status: null,
    stderr: 'setsockopt: Operation not permitted',
  }), false);
  assert.equal(chromiumUnavailable({ error: { code: 'ETIMEDOUT' }, status: null }), false);
});

test('el diagnóstico tolera stdout ausente en un error de arranque', () => {
  const run = { error: { code: 'EACCES' }, status: null, stderr: 'Permiso denegado' };
  assert.equal(chromiumTitle(run.stdout), '(vacío)');
  assert.match(chromiumFailure(run), /EACCES/);
  assert.match(chromiumFailure(run), /Permiso denegado/);
});
