import assert from 'node:assert/strict';
import test from 'node:test';
import type { CampaignPiece } from '../src/lib/brand-campaign.ts';
import { diffOffer, proposeOfferChanges, type CampaignOffer, type PieceText } from '../src/lib/campaign-offer-change.ts';

const before: CampaignOffer = { offer: '2x1 en muestras', price: '10 €', date: '15 de abril' };

function piece(id: string, title: string, body: string): CampaignPiece {
  return {
    id, campaignId: 'cmp-ficticia', channel: 'post', proposedDate: '2027-03-30', audience: 'Estudiantes',
    cta: 'Pide tu muestra', destinationUrl: 'https://example.com/muestra', title, body, review: [],
  };
}

function pieces(): CampaignPiece[] {
  return [
    piece('landing', 'Oferta 2x1 en muestras', 'Solo 10 € hasta el 15 de abril.'),
    piece('email', 'Asunto: novedades', 'Desde 10 € la caja.'),
    piece('post', 'Sur Snacks', 'Ya está aquí el nuevo sabor.'),
  ];
}

test('diffOffer devuelve solo los campos que cambian', () => {
  assert.deepEqual(diffOffer(before, { ...before, price: ' 10 € ' }), []);
  assert.deepEqual(diffOffer(before, { ...before, price: '12 €', date: '30 de abril' }), [
    { field: 'price', before: '10 €', after: '12 €' },
    { field: 'date', before: '15 de abril', after: '30 de abril' },
  ]);
});

test('marca solo las piezas que mencionan el valor anterior y propone el texto nuevo', () => {
  const report = proposeOfferChanges(pieces(), {}, before, { ...before, price: '12 €' });
  assert.deepEqual(report.pieces.map(p => p.status), ['proposed', 'proposed', 'unaffected']);
  assert.deepEqual(report.pieces[0].proposed, { title: 'Oferta 2x1 en muestras', body: 'Solo 12 € hasta el 15 de abril.' });
  assert.deepEqual(report.pieces[1].proposed, { title: 'Asunto: novedades', body: 'Desde 12 € la caja.' });
  assert.equal(report.pieces[2].proposed, undefined);
  assert.deepEqual(report.unplaced, []);
});

test('una pieza afectada solo por la fecha no recibe el cambio de precio', () => {
  const report = proposeOfferChanges(pieces(), {}, before, { ...before, date: '30 de abril', offer: '3x2 en muestras' });
  const [landing, email, post] = report.pieces;
  assert.deepEqual(landing.changes.map(c => c.field), ['offer', 'date']);
  assert.deepEqual(landing.proposed, { title: 'Oferta 3x2 en muestras', body: 'Solo 10 € hasta el 30 de abril.' });
  assert.equal(email.status, 'unaffected');
  assert.equal(post.status, 'unaffected');
});

test('conserva el original y propone sobre la edición de la persona', () => {
  const input = pieces();
  const edits: Record<string, PieceText> = { email: { title: 'Asunto: ¡vuelve el sabor!', body: 'Mi texto: desde 10 € la caja, sin prisa.' } };
  const snapshot = structuredClone({ input, edits });
  const report = proposeOfferChanges(input, edits, before, { ...before, price: '12 €' });
  const email = report.pieces[1];
  assert.equal(email.status, 'proposed');
  assert.deepEqual(email.original, { title: 'Asunto: novedades', body: 'Desde 10 € la caja.' });
  assert.deepEqual(email.edited, edits.email);
  assert.deepEqual(email.proposed, { title: 'Asunto: ¡vuelve el sabor!', body: 'Mi texto: desde 12 € la caja, sin prisa.' });
  // No se modifica nada de lo recibido ni se comparten referencias con la entrada.
  assert.deepEqual({ input, edits }, snapshot);
  assert.notEqual(email.edited, edits.email);
});

test('si la edición quitó el valor anterior, pide revisión en vez de proponer', () => {
  const edits = { email: { title: 'Asunto: novedades', body: 'Escríbenos para conocer el precio.' } };
  const report = proposeOfferChanges(pieces(), edits, before, { ...before, price: '12 €' });
  const email = report.pieces[1];
  assert.equal(email.status, 'review_edit');
  assert.equal(email.proposed, undefined);
  assert.deepEqual(email.changes, [{ field: 'price', before: '10 €', after: '12 €' }]);
});

test('no confunde un valor con otro que lo contiene', () => {
  const input = [piece('a', 'Precio', 'Antes 110 €, ahora 10 €.')];
  const report = proposeOfferChanges(input, {}, before, { ...before, price: '12 €' });
  assert.equal(report.pieces[0].proposed?.body, 'Antes 110 €, ahora 12 €.');
});

test('no casa dentro de un decimal, pero sí ante un punto o una coma sueltos', () => {
  const input = [
    piece('envio', 'Envío', 'Envío 1,10 €.'),
    piece('decimal', 'Precio', 'Ahora 10,50 o 10.5.'),
    piece('suelto', 'Solo 10.', '10, claro.'),
  ];
  const report = proposeOfferChanges(input, {}, { ...before, price: '10 €' }, { ...before, price: '12 €' });
  assert.equal(report.pieces[0].status, 'unaffected');
  const plain = proposeOfferChanges(input, {}, { ...before, price: '10' }, { ...before, price: '12' });
  assert.deepEqual(plain.pieces.map(p => p.status), ['unaffected', 'unaffected', 'proposed']);
  assert.deepEqual(plain.pieces[2].proposed, { title: 'Solo 12.', body: '12, claro.' });
});

test('sustituye en una sola pasada, sin encadenar reemplazos', () => {
  const input = [piece('a', 'Precio', 'Del 10 € al 12 €.')];
  const old = { ...before, offer: '10 €', price: '12 €' };
  const report = proposeOfferChanges(input, {}, old, { ...old, offer: '12 €', price: '15 €' });
  assert.equal(report.pieces[0].proposed?.body, 'Del 12 € al 15 €.');
});

test('si dos campos comparten valor anterior con nuevos distintos, pide revisión', () => {
  const input = [piece('a', 'Precio', 'Desde 10 €.'), piece('b', 'Otra', 'Sin cifras.')];
  const old = { ...before, offer: '10 €', price: '10 €' };
  const report = proposeOfferChanges(input, {}, old, { ...old, offer: '8 €', price: '12 €' });
  assert.deepEqual(report.pieces.map(p => p.status), ['review_conflict', 'unaffected']);
  assert.equal(report.pieces[0].proposed, undefined);
  assert.equal(report.pieces[0].changes.length, 2);
});

test('trata los valores como texto literal, también con símbolos y «$»', () => {
  const input = [piece('a', 'Precio', 'Cuesta $5 (IVA incl.).')];
  const old = { ...before, price: '$5 (IVA incl.)' };
  const report = proposeOfferChanges(input, {}, old, { ...old, price: '$6 (IVA incl.)' });
  assert.equal(report.pieces[0].proposed?.body, 'Cuesta $6 (IVA incl.).');
});

test('informa de los cambios que no aparecen en ninguna pieza', () => {
  const report = proposeOfferChanges(pieces(), {}, { ...before, price: '' }, { ...before, price: '9 €', date: '1 de mayo' });
  assert.deepEqual(report.unplaced, [{ field: 'price', before: '', after: '9 €' }]);
  assert.deepEqual(report.pieces.map(p => p.status), ['proposed', 'unaffected', 'unaffected']);
});

test('sin cambios, ninguna pieza queda marcada', () => {
  const report = proposeOfferChanges(pieces(), {}, before, { ...before });
  assert.deepEqual(report.changes, []);
  assert.ok(report.pieces.every(p => p.status === 'unaffected' && p.changes.length === 0));
});
