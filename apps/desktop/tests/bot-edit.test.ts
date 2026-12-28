import assert from 'node:assert/strict';
import test from 'node:test';
import { effectiveEdit, initialValues, reviewEdit, type EditDraft } from '../src/lib/bot-edit.ts';

const draft: EditDraft = {
  bot_id: 'faro', request_id: 'primera',
  before: { soul: 'Breve', instructions: 'Lee', engine: 'claude', model: 'anterior', add: [], remove: [] },
  edit: { soul: 'Muy breve', engine: 'codex', add: ['web', 'plugin:retirado'], remove: ['memory'] },
};

test('recalcula el cambio normalizado y deja los permisos fuera hasta elegirlos', () => {
  const values = initialValues(draft);
  assert.deepEqual(effectiveEdit(draft, values, []), { soul: 'Muy breve', engine: 'codex', model: '', add: [], remove: [] });
  values.soul = ' Breve ';
  values.instructions = ' Resume ';
  assert.deepEqual(effectiveEdit(draft, values, ['web', 'memory', 'plugin:retirado']), {
    instructions: 'Resume', engine: 'codex', model: '', add: ['web'], remove: ['memory'],
  });
});

test('una autorización de otro borrador no añade permisos ocultos o retirados', () => {
  const other = { ...draft, edit: { add: ['dev'], remove: [] } };
  assert.deepEqual(effectiveEdit(other, initialValues(other), ['web', 'memory']), { add: [], remove: [] });
});

test('deshacer las correcciones deja la revisión vacía hasta elegir un permiso visible', () => {
  const original = initialValues({ ...draft, edit: { add: [], remove: [] } });
  assert.equal(reviewEdit(draft, original, ['plugin:retirado']).empty, true);
  const removal = reviewEdit(draft, original, ['memory']);
  assert.equal(removal.empty, false);
  assert.deepEqual(removal.changed, []);
  assert.deepEqual(removal.edit, { add: [], remove: ['memory'] });
});

test('el cambio de motor muestra el modelo que se pierde y omite un valor ya vacío', () => {
  const values = initialValues(draft);
  assert.deepEqual(reviewEdit(draft, values, []).changed, ['soul', 'engine', 'model']);
  const noModel = { ...draft, before: { ...draft.before, model: null } };
  assert.deepEqual(reviewEdit(noModel, values, []).changed, ['soul', 'engine']);
});
