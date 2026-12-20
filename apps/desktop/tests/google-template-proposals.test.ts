import assert from 'node:assert/strict';
import test from 'node:test';
import { MemoryProposalAdapter, type LocalTemplate } from '../src/lib/google-template-proposals.ts';

const template = (id: string): LocalTemplate => ({
  id, name: 'Lanzamiento', kind: 'slides', revision: 4, permissions: ['solo-lectura:equipo'], aspectRatio: '16:9',
  blocks: [
    { location: 'body', text: [{ text: 'Cliente {{cliente}}', style: { bold: 'true' } }], images: [] },
    { location: 'table', text: [{ text: 'Fecha {{fecha}} · {{importe}}' }], images: [] },
    { location: 'slide', slide: 1, text: [{ text: '{{cliente}}' }], images: [{ alt: 'logo' }] },
    { location: 'slide', slide: 2, text: [{ text: '{{fecha}}' }], images: [] },
    { location: 'slide', slide: 3, text: [{ text: '{{importe}}' }], images: [] },
    { location: 'notes', slide: 3, text: [{ text: 'Notas {{cliente}}' }], images: [] },
  ],
});

const values = { text: { cliente: 'Acme', fecha: '18/12/2026', importe: '25 €' }, images: { logo: 'logo-local' } };

test('selecciona por ID pese a títulos homónimos y previsualiza cuerpo, tabla y diapositivas', () => {
  const adapter = new MemoryProposalAdapter([template('tpl-a'), template('tpl-b')]);
  assert.deepEqual(adapter.listTemplates().map(({ id }) => id), ['tpl-a', 'tpl-b']);
  const preview = adapter.preview('tpl-b', values);
  assert.equal(preview.templateId, 'tpl-b');
  assert.deepEqual(preview.changes.filter(({ location }) => location !== 'notes').map(({ location, slide }) => [location, slide]), [
    ['body', undefined], ['table', undefined], ['slide', 1], ['slide', 1], ['slide', 2], ['slide', 3],
  ]);
  assert.equal(preview.changes[0].after, 'Cliente Acme');
  assert.equal(preview.changes[1].after, 'Fecha 18/12/2026 · 25 €');
  assert.equal(preview.changes.find(({ imageAlt }) => imageAlt)?.imageValue, 'logo-local');
  assert.throws(() => adapter.preview('tpl-b', { ...values, images: { desconocida: 'local' } }), /diapositiva 1/);
});

test('rechaza imágenes obligatorias omitidas en preview y apply, sin completar una copia', () => {
  const adapter = new MemoryProposalAdapter([template('source')]);
  const valuesWithoutLogo = { text: values.text, images: {} };
  assert.throws(() => adapter.preview('source', valuesWithoutLogo), /imagen obligatoria «logo» en la diapositiva 1/);

  const previewWithoutLogo = {
    templateId: 'source', revision: 4, values: valuesWithoutLogo, changes: [],
  };
  assert.throws(() => adapter.apply(previewWithoutLogo, 'op-missing-image', true), /imagen obligatoria «logo» en la diapositiva 1/);
  assert.equal(adapter.getCopy('op-missing-image'), undefined);

  const validPreview = adapter.preview('source', values);
  assert.throws(() => adapter.apply({ ...validPreview, values: valuesWithoutLogo }, 'op-resume-missing-image'), /imagen obligatoria «logo» en la diapositiva 1/);
  assert.equal(adapter.getCopy('op-resume-missing-image'), undefined);
});

test('invalida la vista previa al editar la plantilla y conserva plantilla y permisos en la copia', () => {
  const source = template('source');
  const adapter = new MemoryProposalAdapter([source]);
  const preview = adapter.preview(source.id, values);
  adapter.editTemplate(source.id, (item) => { item.blocks[0].text[0].text = 'Actualizado'; });
  assert.throws(() => adapter.apply(preview, 'op-1'), /vista previa quedó invalidada/);
  const unchanged = adapter.getTemplate(source.id)!;
  assert.equal(unchanged.blocks[0].text[0].text, 'Actualizado');
  assert.deepEqual(unchanged.permissions, source.permissions);

  const fresh = adapter.preview(source.id, values);
  const copy = adapter.apply(fresh, 'op-2');
  assert.equal(copy.blocks[0].text[0].text, 'Actualizado');
  assert.deepEqual(copy.blocks[0].text[0].style, { bold: 'true' });
  assert.equal(copy.aspectRatio, '16:9');
  assert.equal(copy.blocks.find(({ location }) => location === 'notes')?.text[0].text, 'Notas Acme');
  assert.deepEqual(copy.permissions, source.permissions);
  assert.deepEqual(adapter.getTemplate(source.id)?.permissions, source.permissions);
});

test('reanuda tras un fallo después de crear la copia sin duplicarla', () => {
  const adapter = new MemoryProposalAdapter([template('source')]);
  const preview = adapter.preview('source', values);
  assert.throws(() => adapter.apply(preview, 'op-resume', true), /Fallo después de crear/);
  assert.equal(adapter.getCopy('op-resume')?.completed, false);
  const resumed = adapter.apply(preview, 'op-resume');
  assert.equal(resumed.completed, true);
  assert.equal(resumed.blocks[0].text[0].text, 'Cliente Acme');
  assert.equal(adapter.apply(preview, 'op-resume').id, resumed.id);
  assert.equal(resumed.id, 'copy:op-resume');
  assert.throws(() => adapter.apply({ ...preview, values: { text: { cliente: 'Otro' }, images: {} } }, 'op-resume'), /otros datos/);
});
