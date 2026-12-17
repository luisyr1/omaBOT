import assert from 'node:assert/strict';
import test from 'node:test';
import { checkSkillFileReply } from '../src/lib/skill-file.ts';

test('el daemon antiguo devuelve la skill sin la vista previa y la app pide actualizarlo', () => {
  assert.throws(() => checkSkillFileReply({}, 'notas.md'), /Actualiza el servicio de omaBOT/);
  const empty = { file: 'notas.md', file_content: '' };
  assert.equal(checkSkillFileReply(empty, 'notas.md'), empty);
});
