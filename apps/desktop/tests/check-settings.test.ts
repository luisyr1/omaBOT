import assert from 'node:assert/strict';
import { test } from 'node:test';
import { prepareCheckSettings } from '../src/lib/check-settings.ts';
import type { CheckSettings } from '../src/lib/types.ts';

const settings: CheckSettings = {
  parallel: 1, running_parallel: 1, jobs: 2, low_priority: true,
  min_mem_mb: 4096, pressure: true, memory_avg10: 10, cpu_avg10: 25,
  linux: true, environment: ['jobs'], limits: { parallel: 2, jobs: 4, min_mem_mb: 8192 },
};

test('un daemon antiguo no habilita el envío de ajustes', () => {
  assert.equal(prepareCheckSettings(undefined, { jobs: 0 }), null);
  assert.deepEqual(prepareCheckSettings(settings, { ...settings, check_where: 'ci' }), {
    invalid: null, patch: {},
  });
});

test('se puede elegir la CI y volver a los controles de este equipo', () => {
  const local = { ...settings, check_where: 'local', ci_available: true } as const;
  const ci = { ...local, check_where: 'ci' } as const;
  assert.deepEqual(prepareCheckSettings(local, ci), { invalid: null, patch: { check_where: 'ci' } });
  assert.deepEqual(prepareCheckSettings(ci, local), { invalid: null, patch: { check_where: 'local' } });
  assert.deepEqual(prepareCheckSettings({ ...local, ci_available: false }, ci), {
    invalid: 'check_where', patch: {},
  });
  assert.deepEqual(prepareCheckSettings({ ...local, environment: ['check_where'] }, ci), {
    invalid: null, patch: {},
  });
});

test('el parche omite campos fijados por el entorno, incluso si exceden el límite', () => {
  assert.deepEqual(prepareCheckSettings(settings, { ...settings, jobs: 99, min_mem_mb: 0 }), {
    invalid: null, patch: { min_mem_mb: 0 },
  });
});

test('el parche valida cambios con los rangos del daemon y permite los ceros documentados', () => {
  const unlocked = { ...settings, environment: [] };
  for (const [field, value] of [
    ['parallel', 3], ['parallel', 0], ['jobs', 5], ['min_mem_mb', 8193], ['cpu_avg10', 100.1],
  ] as const) {
    assert.deepEqual(prepareCheckSettings(unlocked, { ...unlocked, [field]: value }), {
      invalid: field, patch: {},
    });
  }
  assert.deepEqual(prepareCheckSettings(unlocked, { ...unlocked, jobs: 0, cpu_avg10: 0 }), {
    invalid: null, patch: { jobs: 0, cpu_avg10: 0 },
  });
  const existing = { ...unlocked, min_mem_mb: 4096, limits: { ...unlocked.limits, min_mem_mb: 3000 } };
  assert.deepEqual(prepareCheckSettings(existing, { ...existing, cpu_avg10: 0 }), {
    invalid: null, patch: { cpu_avg10: 0 },
  });
});
