// El enlace a un archivo que nombra un bot (#1668): lo suyo y, si no, el adjunto de la conversación.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { attachmentNamed, openNamedFile } from '../src/lib/chat.ts';

const file = (id: string, name: string) => ({ id, name });
const messages = [
  { attachments: [file('a1', 'contrato.pdf'), file('a2', 'foto.png')] }, {},
  { attachments: [file('a3', 'foto.png'), file('a1', 'contrato.pdf')] },
];

test('el nombre vale si es de un solo adjunto; una ruta, solo si es la de su copia', () => {
  assert.deepEqual(attachmentNamed(messages, 'contrato.pdf'), { id: 'a1' });
  assert.deepEqual(attachmentNamed(messages, './contrato.pdf'), { id: 'a1' });
  assert.equal(attachmentNamed(messages, 'foto.png'), 'several');
  assert.deepEqual(attachmentNamed(messages, '/datos/attachments/a3/foto.png'), { id: 'a3' });
  assert.equal(attachmentNamed(messages, '/etc/contrato.pdf'), undefined);
  assert.equal(attachmentNamed(messages, 'a1/otro.pdf'), undefined);
  assert.equal(attachmentNamed(messages, 'nada.pdf'), undefined);
});

test('primero el archivo del bot; el adjunto, solo si no está, y siempre por su identificador', async () => {
  const run = async (path: string, own?: string, attachment?: string) => {
    const opened: string[] = [];
    const why = await openNamedFile(path, messages, {
      own: async () => { if (own) throw own; opened.push('propio'); },
      attachment: async (id) => { if (attachment) throw attachment; opened.push(id); },
    });
    return [opened, why?.key ?? null];
  };
  const MISSING = 'no se encuentra el fichero de la biblioteca';
  assert.deepEqual(await run('contrato.pdf'), [['propio'], null]);
  assert.deepEqual(await run('contrato.pdf', MISSING), [['a1'], null]);
  assert.deepEqual(await run('foto.png', MISSING), [[], 'attachment.several']);
  assert.deepEqual(await run('nada.pdf', MISSING), [[], 'attachment.missing']);
  assert.deepEqual(await run('contrato.pdf', 'el visor del sistema no pudo abrir el fichero'), [[], 'attachment.refused']);
  assert.deepEqual(await run('contrato.pdf', MISSING, 'supera los 50 MiB'), [[], 'attachment.refused']);
});
