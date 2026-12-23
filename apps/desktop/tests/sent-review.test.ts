import assert from 'node:assert/strict';
import test from 'node:test';
import { draftSlots, draftStorage, type LocalStorageLike } from '../src/lib/draft-storage.ts';
import { removeSent, SENT_LIMIT, sentReview } from '../src/lib/sent-review.ts';

function memory(room = Infinity) {
  const items = new Map<string, string>();
  const storage: LocalStorageLike = {
    get length() { return items.size; }, key: (i) => [...items.keys()][i] ?? null, getItem: (name) => items.get(name) ?? null,
    setItem(name, value) { if (value.length > room) throw new Error('QuotaExceededError'); items.set(name, value); }, removeItem: (name) => void items.delete(name),
  };
  return { items, make: () => sentReview<string[]>(() => storage, (value): value is string[] => Array.isArray(value) && value.every((item) => typeof item === 'string')), storage };
}

test('lo enviado sobrevive a cerrar la revisión y se borra al terminar', () => {
  const { items, make, storage } = memory();
  const first = make();
  assert.deepEqual(first.open('b'), []);
  assert.deepEqual(first.base(true, 'nueva 1'), { content: undefined, sure: false }, 'sin envío no se sabe qué leyó el bot');
  first.remember(['uno'], ['r1']);
  assert.ok(items.has('b:enviado'));
  const again = make();
  assert.deepEqual(again.open('b'), ['r1'], 'también qué respuesta se espera');
  assert.deepEqual(again.base(true, 'nueva 2'), { content: ['uno'], sure: true });
  again.finish();
  assert.equal(items.has('b:enviado'), false);
  assert.equal(again.base(true, 'nueva 3').sure, true, 'en la misma vista se sigue sabiendo');
  again.reopen();
  assert.equal(items.has('b:enviado'), true, 'al deshacer vuelve a hacer falta');
  removeSent(() => storage, 'b');
  assert.equal(items.size, 0);
});

test('con dos envíos distintos sin revisar, una respuesta pegada puede ser de cualquiera', () => {
  const { make } = memory();
  const sent = make();
  sent.open('b');
  sent.remember(['uno'], ['r1']);
  sent.remember(['uno'], ['r2']);
  assert.equal(sent.base(true, 'nueva 4').sure, true, 'lo mismo dos veces no confunde');
  sent.remember(['dos'], ['r3']);
  assert.equal(sent.base(true, 'nueva 5').sure, false);
  assert.deepEqual(sent.base(false, 'nueva 6'), { content: ['dos'], sure: true }, 'la que se trae del chat sí se sabe de cuál es');
  const again = make();
  again.open('b');
  assert.equal(again.base(true, 'nueva 7').sure, false, 'ni al volver a abrir');
  sent.finish();
  sent.remember(['tres'], ['r4']);
  assert.equal(sent.base(true, 'nueva 8').sure, true, 'terminada una, la siguiente empieza de nuevo');
});

test('otra ventana, sin sitio, demasiado grande o ilegible: nunca se da por sabido lo que no se sabe', () => {
  const shared = memory();
  const [here, there] = [shared.make(), shared.make()];
  here.open('b'); there.open('b');
  here.remember(['uno'], ['r1']);
  assert.deepEqual(there.base(true, 'nueva 9'), { content: ['uno'], sure: true }, 'lo que envió la otra se ve al pegar');
  there.remember(['dos'], ['r2']);
  assert.equal(here.base(true, 'nueva 10').sure, false);
  here.finish();
  assert.equal(shared.items.has('b:enviado'), true, 'terminar aquí no borra lo de la otra');

  const full = memory(5);
  full.make().open('b');
  const cramped = full.make();
  cramped.open('b');
  cramped.remember(['uno'], ['r1']);
  assert.equal(cramped.base(true, 'nueva 11').sure, true);
  assert.equal(full.items.size, 0);

  const big = memory();
  const large = big.make();
  large.open('b');
  large.remember(['uno'], ['r1']);
  large.remember(['x'.repeat(SENT_LIMIT)], ['r2']);
  assert.equal(big.items.has('b:enviado'), false, 'no queda lo de otro envío');
  const back = big.make();
  back.open('b');
  assert.equal(back.base(true, 'nueva 12').sure, false);

  for (const raw of ['{roto', '{}', '{"content":[1],"replies":[]}', '{"content":["a"],"replies":[2]}']) {
    big.items.set('b:enviado', raw);
    assert.deepEqual(back.open('b'), []);
    assert.equal(back.base(false, 'nueva 13').sure, false, raw);
  }
});

test('lo enviado no se confunde con un borrador de otra versión', () => {
  const { storage, items } = memory();
  items.set('b:v4:enviado', '{}');
  items.set('b:enviado', '{}');
  assert.deepEqual(draftSlots(() => storage, 'b', 5, () => 'none'), { home: 'b', others: [] });
});

test('una respuesta ya revisada no se toma por la del envío siguiente, aunque se cierre entretanto', () => {
  const { make } = memory();
  const first = make();
  first.open('b');
  first.remember(['uno'], ['r1']);
  assert.equal(first.base(true, ['respuesta']).sure, true);
  assert.equal(first.base(true, ['respuesta']).sure, true, 'mirarla dos veces sin volver a enviar no confunde');
  first.finish();
  const again = make();
  again.open('b');
  again.remember(['dos'], ['r2']);
  assert.deepEqual(again.base(true, ['respuesta']), { content: ['dos'], sure: false });
  assert.equal(again.base(true, ['otra']).sure, true);
  assert.equal(again.base(false, ['respuesta']).sure, true, 'la que se trae del chat sí es la de este envío');
});

test('un borrador nunca se queda sin guardar por lo enviado: se sueltan copias de la más antigua a la más nueva', () => {
  const items = new Map<string, string>();
  const used = () => [...items].reduce((sum, [name, value]) => sum + name.length + value.length, 0);
  const storage: LocalStorageLike = {
    get length() { return items.size; }, key: (i) => [...items.keys()][i] ?? null, getItem: (name) => items.get(name) ?? null, removeItem: (name) => void items.delete(name),
    setItem(name, value) { const old = items.get(name); if (used() - (old === undefined ? 0 : name.length + old.length) + name.length + value.length > 2000) throw new Error('QuotaExceededError'); items.set(name, value); },
  };
  const copy = (at: number) => JSON.stringify({ at, content: ['x'.repeat(400)], replies: [] });
  storage.setItem('omabot.spreadsheet-draft.v1:c:nueva:enviado', copy(30));
  storage.setItem('omabot.spreadsheet-draft.v1:c:vieja:enviado', copy(10));
  storage.setItem('omabot.presentation-draft.c:enviado', copy(20));
  // Una página que se llama igual que la copia: es un borrador, no se toca.
  const twin = 'omabot.document-draft.v1:c:enviado';
  storage.setItem(twin, '{"markdown":"mío"}');
  const documents = draftStorage<{ markdown: string }>(() => storage, 'omabot.document-draft.v1:c:pagina');
  documents.read();
  assert.equal(documents.save({ markdown: 'y'.repeat(900) }).state, 'saved');
  assert.deepEqual([...items.keys()].filter((name) => name.endsWith(':enviado')).sort(), [twin, 'omabot.spreadsheet-draft.v1:c:nueva:enviado'].sort(), 'solo las que hacían falta');
  assert.equal(documents.save({ markdown: 'y'.repeat(1500) }).state, 'saved');
  assert.equal(items.get(twin), '{"markdown":"mío"}');
  assert.equal(documents.save({ markdown: 'y'.repeat(3000) }).state, 'failed', 'sin copias que soltar, se dice');
});
