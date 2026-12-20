import assert from 'node:assert/strict';
import test from 'node:test';
import { MemoryGoogleDriveReader, type DriveAccountSelection, type DriveFile } from '../src/lib/google-drive-local.ts';

const ref = (value: string) => ({ value });
const file = (id: string, name: string): DriveFile => ({
  ref: ref(id), name, mimeType: 'text/plain', modifiedTime: '2026-12-19T00:00:00Z', content: `contenido:${name}`,
});
const selection = (accountId: string, refs: string[]): DriveAccountSelection => ({
  accountId, fileRefs: refs.map(ref), permissions: ['metadata:read', 'content:read'],
});

test('enumera y lee solo los archivos seleccionados, conservando la referencia opaca', () => {
  const reader = new MemoryGoogleDriveReader([{
    accountId: 'cuenta-a', files: [file('opaque-a', 'uno'), file('opaque-b', 'dos')], selection: selection('cuenta-a', ['opaque-b']),
  }]);
  assert.deepEqual(reader.list('cuenta-a').map(({ ref: source }) => source), [ref('opaque-b')]);
  assert.equal(reader.getMetadata('cuenta-a', ref('opaque-b')).name, 'dos');
  assert.equal(reader.get('cuenta-a', ref('opaque-b')).content, 'contenido:dos');
  assert.throws(() => reader.get('cuenta-a', ref('opaque-a')), /fuera de la selección/);
  assert.throws(() => reader.assertDestination('cuenta-a', ref('opaque-a')), /fuera de la selección/);
});

test('aísla referencias entre cuentas y exige permisos explícitos', () => {
  const reader = new MemoryGoogleDriveReader([
    { accountId: 'a', files: [file('shared-ref', 'de A')], selection: selection('a', ['shared-ref']) },
    { accountId: 'b', files: [file('other-ref', 'de B')], selection: selection('b', ['other-ref']) },
  ]);
  assert.throws(() => reader.get('b', ref('shared-ref')), /fuera de la selección/);
  assert.throws(() => reader.list('desconocida'), /Cuenta no seleccionada/);

  const metadataOnly = new MemoryGoogleDriveReader([{
    accountId: 'meta', files: [file('meta-ref', 'solo metadatos')],
    selection: { accountId: 'meta', fileRefs: [ref('meta-ref')], permissions: ['metadata:read'] },
  }]);
  assert.equal(metadataOnly.getMetadata('meta', ref('meta-ref')).name, 'solo metadatos');
  assert.throws(() => metadataOnly.get('meta', ref('meta-ref')), /content:read/);
});

test('rechaza selección asociada a otra cuenta y referencias desconocidas', () => {
  assert.throws(() => new MemoryGoogleDriveReader([{
    accountId: 'a', files: [file('known', 'archivo')], selection: selection('b', ['known']),
  }]), /otra cuenta/);
  assert.throws(() => new MemoryGoogleDriveReader([{
    accountId: 'a', files: [], selection: selection('a', ['missing']),
  }]), /referencia ajena/);
});
