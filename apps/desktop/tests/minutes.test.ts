import assert from 'node:assert/strict';
import test from 'node:test';
import { chooseMinutesEntry, parseTextMinutes } from '../src/lib/minutes.ts';

test('cita líneas explícitas y deja campos desconocidos sin confirmar', async () => {
  const draft = await parseTextMinutes('reunion-ficticia.txt', 'ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha');
  assert.equal(draft.entries.length, 2);
  assert.equal(draft.source_text, 'ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha');
  assert.deepEqual(draft.entries[0], {
    status: 'accepted', text: 'Enviar el resumen', line_start: 1, line_end: 1, excerpt: 'ACUERDO: Enviar el resumen',
  });
  assert.equal(draft.entries[1].status, 'pending');
  assert.equal(draft.partial_transcript, false);
});

test('conserva entradas vacías o parciales para confirmar y permite corregir una selección', async () => {
  const empty = await parseTextMinutes('vacía.txt', '  ');
  assert.deepEqual(empty.entries, []);
  assert.equal(empty.partial_transcript, true);
  const partial = await parseTextMinutes('parcial.txt', 'ACUERDO: \nPENDIENTE: Confirmar fecha\nTexto sin etiqueta');
  assert.equal(partial.partial_transcript, true);
  const reviewed = chooseMinutesEntry(partial.entries.concat({
    status: 'pending', text: 'Confirmar sala', line_start: 4, line_end: 4, excerpt: 'PENDIENTE: Confirmar sala',
  }), 0, 'accepted');
  assert.equal(reviewed[0].status, 'accepted');
  assert.equal(reviewed[1].status, 'pending');
});

test('usa versiones SHA-256 estables y distingue el texto corregido', async () => {
  const text = 'ACUERDO: Enviar el resumen';
  assert.equal((await parseTextMinutes('acta.txt', text)).version, (await parseTextMinutes('acta.txt', text)).version);
  assert.match((await parseTextMinutes('acta.txt', text)).version, /^sha256:[0-9a-f]{64}$/);
  assert.notEqual((await parseTextMinutes('acta.txt', `${text} mañana`)).version, (await parseTextMinutes('acta.txt', text)).version);
});
