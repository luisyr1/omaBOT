import assert from 'node:assert/strict';
import test from 'node:test';
import { addComment, anyVersionDraft, createDraft, documentDraftShape, draftStorageKey, editDraft, hasOwnWork, keepBoth, restoreDraft, saveVersion, type DocumentDraft } from '../src/lib/document-draft.ts';
import { draftKeeper, draftPlace, forgetUnsaved, hasPending, savePending, unsavedDrafts, unsavedKeys, unsavedText, watchPending, watchUnsaved, type DraftView } from '../src/lib/draft-keeper.ts';
import { closeGuard } from '../src/lib/close-guard.ts';
import { addSheetComment, createSpreadsheetDraft, editCell, keepBothSheets, sanitizeSpreadsheetRevisions, spreadsheetDraftShape, type SpreadsheetDraft } from '../src/lib/spreadsheet-draft.ts';
import { draftSlots, draftStorage, fingerprint, removeDraft, type DraftKin } from '../src/lib/draft-storage.ts';

/** Almacenamiento con un tope de caracteres, como el del navegador. */
function limited(quota: number) {
  const data = new Map<string, string>();
  let capacity = quota;
  const used = () => [...data].reduce((sum, [key, value]) => sum + key.length + value.length, 0);
  return {
    data,
    get length() { return data.size; },
    key: (at: number) => [...data.keys()][at] ?? null,
    getItem: (key: string) => data.get(key) ?? null,
    removeItem: (key: string) => { data.delete(key); },
    setItem: (key: string, value: string) => {
      if (used() - (data.get(key)?.length ?? -key.length) + value.length > capacity) throw new DOMException('lleno', 'QuotaExceededError');
      data.set(key, value);
    },
    setCapacity: (next: number) => { capacity = next; },
  };
}
const page = { id: 'p', version: 5, markdown: `Inicio.\n${'x'.repeat(1000)}\n` };
const open = (storage: ReturnType<typeof limited>, key = 'k') => draftStorage<DocumentDraft>(() => storage, key, documentDraftShape);
const reload = (storage: ReturnType<typeof limited>, key = 'k') => restoreDraft(open(storage, key).read(), page);

test('con el almacenamiento lleno suelta versiones antiguas y lo escrito siempre queda guardado', () => {
  const storage = limited(14_000);
  const store = open(storage);
  let draft = createDraft(page, 1);
  let trimmed = 0;
  for (let i = 0; i < 40; i++) {
    draft = saveVersion(editDraft(draft, `${page.markdown}paso ${i}`), `v${i}`, i + 2);
    const result = store.save(draft);
    if (result.state === 'trimmed') trimmed += 1;
    assert.ok(['saved', 'trimmed'].includes(result.state));
    draft = result.draft;
    const back = reload(storage);
    assert.equal(back.markdown, `${page.markdown}paso ${i}`);
    assert.deepEqual(back.history.map((version) => version.label), draft.history.map((version) => version.label), 'el historial guardado es el que se ve');
    assert.equal(back.history[0].markdown, page.markdown, 'la página de partida no se suelta nunca');
    assert.equal(back.history.at(-1)?.label, `v${i}`, 'ni la última versión');
  }
  assert.ok(trimmed > 0);
});

test('si no cabe el historial, el texto se guarda igual y se dice', () => {
  const storage = limited(4_000);
  const store = open(storage);
  let draft = saveVersion(createDraft(page, 1), 'x', 2);
  draft = saveVersion(editDraft(draft, `${page.markdown}${'y'.repeat(300)}`), 'dos', 3);
  assert.equal(store.save(draft).state, 'partial');
  assert.equal(reload(storage).markdown, draft.markdown);
  // Al hacerse sitio otra vez, el historial vuelve a guardarse.
  const roomy = limited(1e6);
  for (const [key, value] of storage.data) roomy.setItem(key, value);
  const again = open(roomy);
  again.read();
  assert.equal(again.save(draft).state, 'saved');
  assert.equal(reload(roomy).history.length, draft.history.length);
});

test('el historial guardado cede su sitio al texto; si ni así cabe, no se pierde lo de antes', () => {
  const storage = limited(9_000);
  const store = open(storage);
  let draft = createDraft(page, 1);
  for (let i = 0; i < 3; i++) draft = saveVersion(editDraft(draft, `${page.markdown}${i}`), `v${i}`, i);
  assert.equal(store.save(draft).state, 'saved');
  const long = editDraft(draft, `${page.markdown}${'z'.repeat(3_500)}`);
  assert.notEqual(store.save(long).state, 'failed');
  assert.equal(reload(storage).markdown, long.markdown);
  const huge = editDraft(long, 'w'.repeat(20_000));
  assert.equal(store.save(huge).state, 'failed');
  assert.equal(reload(storage).markdown, long.markdown, 'queda lo último que cupo');
});

test('escribir solo reescribe el texto, y al recuperar se junta con su historial y comentarios', () => {
  const storage = limited(1e6);
  const store = open(storage);
  let draft = addComment(saveVersion(createDraft(page, 1), 'x', 2), 0, 6, 'nota');
  store.save(draft);
  const full = storage.data.get('k');
  draft = editDraft(draft, `${page.markdown}más`);
  store.save(draft);
  assert.equal(storage.data.get('k'), full, 'el historial no se vuelve a escribir en cada tecla');
  assert.deepEqual([reload(storage).markdown, reload(storage).comments, reload(storage).history], [draft.markdown, draft.comments, draft.history]);
});

test('lee borradores guardados antes de este cambio y dice que falla si no hay almacenamiento', () => {
  const storage = limited(1e6);
  const old = editDraft(createDraft(page, 1), 'texto antiguo');
  storage.setItem('k', JSON.stringify(old));
  assert.equal(reload(storage).markdown, 'texto antiguo');
  const none = draftStorage<DocumentDraft>(() => { throw new Error('bloqueado'); }, 'k', documentDraftShape);
  assert.equal(none.read(), null);
  assert.equal(none.save(old).state, 'failed');
});

test('una versión nueva de la página va en su propia clave y el borrador de la anterior sigue entero', () => {
  const storage = limited(1e6);
  const at = (key: string) => {
    const store = draftStorage<DocumentDraft>(() => storage, key, documentDraftShape);
    // Como la vista: se lee antes de guardar.
    store.read();
    return store;
  };
  const slots = (version: number) => draftSlots(() => storage, 'k', version, (key): DraftKin => {
    const found = anyVersionDraft(at(key).read(), page);
    return !found ? 'none' : found.baseVersion === version ? 'same' : hasOwnWork(found) ? 'other' : 'none';
  });
  assert.deepEqual(slots(5), { home: 'k', others: [] });
  // Abrir sin tocar nada no deja un borrador que ofrecer.
  at('k').save(createDraft(page, 1));
  assert.deepEqual(slots(6), { home: 'k', others: [] });
  const mine = editDraft(createDraft(page, 1), 'lo mío');
  at('k').save(mine);
  assert.deepEqual(slots(5), { home: 'k', others: [] });
  assert.deepEqual(slots(6), { home: 'k:v6', others: ['k'] });
  at('k:v6').save(editDraft(createDraft({ ...page, version: 6 }, 1), 'sobre la seis'));
  assert.equal(anyVersionDraft(at('k').read(), page)?.markdown, 'lo mío');
  assert.deepEqual(slots(7), { home: 'k:v7', others: ['k:v6', 'k'] });
  assert.deepEqual(slots(6), { home: 'k:v6', others: ['k'] });
  assert.deepEqual(slots(5), { home: 'k', others: ['k:v6'] });
  removeDraft(() => storage, 'k');
  assert.deepEqual(slots(6), { home: 'k:v6', others: [] });
  assert.deepEqual([...storage.data.keys()], ['k:v6:actual', 'k:v6:marca', 'k:v6']);
  // Otra página cuyo nombre empieza igual no se mezcla.
  at('k:v6x').save(mine);
  assert.deepEqual(slots(7).others, ['k:v6']);
});

test('dos ventanas: la segunda no escribe encima de la primera y nada se pierde al elegir', () => {
  const storage = limited(1e6);
  open(storage).save(editDraft(createDraft(page, 1), 'común'));
  const [a, b] = [open(storage), open(storage)];
  let [draftA, draftB] = [a, b].map((store) => restoreDraft(store.read(), page));
  draftA = editDraft(draftA, 'desde A');
  assert.equal(a.save(draftA).state, 'saved');
  assert.equal(b.foreign(), true);
  draftB = editDraft(draftB, 'desde B');
  assert.equal(b.save(draftB).state, 'conflict');
  assert.equal(reload(storage).markdown, 'desde A', 'no se ha escrito encima');
  const kept = keepBoth(draftB, restoreDraft(b.read(), page), 'Lo que había en la otra ventana', 9);
  // Leerlo pone la marca al día; guardar ya no pisa nada sin saberlo.
  assert.equal(b.save(kept).state, 'saved');
  assert.deepEqual([reload(storage).markdown, reload(storage).history.at(-1)?.markdown], ['desde B', 'desde A']);
  assert.equal(a.save(editDraft(draftA, 'otra vez A')).state, 'conflict', 'y ahora es A quien se entera');
  assert.equal(a.save(editDraft(draftA, 'decido A'), true).state, 'saved');
  assert.equal(reload(storage).markdown, 'decido A');
  // La misma ventana puede guardar cuantas veces quiera.
  assert.equal(a.save(editDraft(draftA, 'sigo en A')).state, 'saved');
});

/** Un editor sin pantalla: lo que hacen los componentes con `draftKeeper`. */
function editor(storage: ReturnType<typeof limited>, key = 'k') {
  let draft = createDraft(page, 1);
  let view!: DraftView;
  const parse = (raw: string | null) => anyVersionDraft(raw, page);
  const keeper = draftKeeper<DocumentDraft>({
    getStorage: () => storage, shape: documentDraftShape, get: () => draft, set: (next) => { draft = next; }, show: (next) => { view = next; },
    open: (raw) => parse(raw) ?? createDraft(page, 1), parse, merge: keepBoth, count: (item) => item.history.length,
  });
  draft = keeper.load(key);
  view = keeper.view();
  keeper.begin();
  return {
    keeper, view: () => view, draft: () => draft,
    edit: (text: string) => { draft = editDraft(draft, text); keeper.touch(); },
    type: (text: string) => { draft = editDraft(draft, text); keeper.persist(); },
  };
}
/** Lo que hace la versión anterior: lee la clave principal, cambia el texto y la vuelve a escribir. */
const oldApp = (storage: ReturnType<typeof limited>, change: (draft: DocumentDraft) => DocumentDraft = (draft) => draft, at = page) =>
  storage.setItem('k', JSON.stringify(change(restoreDraft(storage.getItem('k'), at))));

test('lo que no se ha podido guardar no se da por guardado', () => {
  const storage = limited(9_000);
  const a = editor(storage);
  a.type('w'.repeat(20_000));
  assert.equal(a.view().state, 'failed');
  editor(storage).type('de la otra');
  a.keeper.refresh(true);
  assert.equal(a.view().state, 'conflict');
  assert.equal(a.draft().markdown.length, 20_000, 'sigue a la vista');
  assert.equal(a.keeper.leave('switch'), false);
  assert.equal(a.view().blocked, 'switch');
});

test('sin sitio, un aviso de otra ventana no escribe nada; al cerrar la vista se conserva en memoria', () => {
  const storage = limited(6_000);
  const a = editor(storage);
  a.type('corto');
  a.type('w'.repeat(7_000));
  assert.equal(a.view().state, 'failed');
  let writes = 0;
  const { setItem, removeItem } = storage;
  storage.setItem = (key, value) => { setItem(key, value); writes += 1; };
  storage.removeItem = (key) => { writes += 1; removeItem(key); };
  a.keeper.refresh(true);
  assert.equal(writes, 0, 'dos ventanas sin sitio no se avisan sin parar');
  a.keeper.release();
  assert.deepEqual(unsavedKeys(), ['k']);
  const again = editor(storage);
  assert.equal(again.draft().markdown.length, 7_000);
  assert.deepEqual(unsavedKeys(), []);
  assert.equal(again.keeper.leave('close'), false);
  again.type('ya cabe');
  assert.equal(again.view().blocked, undefined);
  assert.equal(again.keeper.leave('close'), true);
  again.keeper.release();
  assert.deepEqual(unsavedKeys(), []);
  forgetUnsaved('k');
});

test('el cierre reintenta antes de preguntar; al volver al borrador se puede editar y guardar', async () => {
  const previousWindow = globalThis.window;
  const previousDocument = globalThis.document;
  const listeners = new Map<string, Set<(event: any) => void>>();
  const target = {
    addEventListener(name: string, run: (event: any) => void) { if (!listeners.has(name)) listeners.set(name, new Set()); listeners.get(name)!.add(run); },
    removeEventListener(name: string, run: (event: any) => void) { listeners.get(name)?.delete(run); },
    fire(name: string, event: any) { for (const run of listeners.get(name) ?? []) run(event); },
  };
  Object.assign(globalThis, { window: target, document: { ...target, visibilityState: 'visible' } });
  let guard: ReturnType<typeof closeGuard> | undefined;
  let stopPending: (() => void) | undefined;
  let stopEditor: (() => void) | undefined;
  try {
    const storage = limited(10);
    let writes = 0;
    const setItem = storage.setItem;
    storage.setItem = (key, value) => { writes += 1; setItem(key, value); };
    const a = editor(storage);
    stopEditor = a.keeper.listen();
    let closeHandler: ((event: { preventDefault: () => void }) => void | Promise<void>) | undefined;
    let closed = false;
    let questionOpen = false;
    const asked: { state: DraftView['state']; pending: boolean; writes: number }[] = [];
    guard = closeGuard({
      window: () => ({
        onCloseRequested: async (run) => { closeHandler = run; return () => { closeHandler = undefined; }; },
        destroy: async () => { closed = true; },
      }),
      pending: hasPending,
      save: savePending,
      ask: () => { asked.push({ state: a.view().state, pending: hasPending(), writes }); questionOpen = true; return true; },
      linger: 0,
    });
    stopPending = watchPending(() => guard?.update());
    // Simula la edición de DocumentDraft: actualiza el estado pendiente, pero el guardado queda diferido.
    a.edit('escrito y cierro enseguida');
    assert.equal(writes, 0, 'editar solo llama a touch; aún no se ha intentado persistir');
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.ok(closeHandler, 'el guardia nativo queda escuchando al detectar el borrador');
    const close = async () => {
      let prevented = false;
      await closeHandler?.({ preventDefault() { prevented = true; } });
      return prevented;
    };
    assert.equal(await close(), true);
    assert.deepEqual([asked[0].state, asked[0].pending], ['failed', true], 'savePending falla antes de mostrar la pregunta y no marca el editor como guardado');
    assert.ok(asked[0].writes > 0, 'el guardado final hizo intentos de escritura antes de preguntar');
    assert.deepEqual([questionOpen, closed], [true, false]);
    assert.equal(a.draft().markdown, 'escrito y cierro enseguida', 'cancelar conserva el texto antes de seguir editando');

    questionOpen = false; // Simula «Volver al borrador» y cancelar el cierre.
    a.edit('segunda edición mientras storage sigue lleno');
    assert.equal(await close(), true);
    assert.deepEqual([asked[1].state, asked[1].pending], ['failed', true]);
    assert.ok(asked[1].writes > asked[0].writes, 'el segundo cierre vuelve a intentar guardar la nueva edición');
    assert.deepEqual([asked.length, questionOpen, closed], [2, true, false]);
    assert.equal(a.draft().markdown, 'segunda edición mientras storage sigue lleno', 'el segundo intento también conserva la edición');

    questionOpen = false;
    storage.setCapacity(100_000);
    a.edit('última edición que sí se guarda');
    assert.equal(await close(), true);
    assert.deepEqual([asked.length, closed, hasPending()], [2, true, false], 'con espacio el último intento guarda y ya no pregunta');
    assert.equal(reload(storage).markdown, 'última edición que sí se guarda');
  } finally {
    guard?.stop();
    stopPending?.();
    stopEditor?.();
    forgetUnsaved('k');
    Object.assign(globalThis, { window: previousWindow, document: previousDocument });
  }
});

test('tras cambiar de canal el aviso global frena el cierre y recuperar sitio permite reabrir el texto', () => {
  const previousWindow = globalThis.window;
  const previousDocument = globalThis.document;
  const listeners = new Map<string, Set<(event: any) => void>>();
  const target = {
    addEventListener(name: string, run: (event: any) => void) { if (!listeners.has(name)) listeners.set(name, new Set()); listeners.get(name)!.add(run); },
    removeEventListener(name: string, run: (event: any) => void) { listeners.get(name)?.delete(run); },
    fire(name: string, event: any) { for (const run of listeners.get(name) ?? []) run(event); },
  };
  Object.assign(globalThis, { window: target, document: { ...target, visibilityState: 'visible' } });
  let stop: (() => void) | undefined;
  let keeper: ReturnType<typeof draftKeeper<DocumentDraft>> | undefined;
  const key = draftStorageKey('channel', page.id);
  try {
    const storage = limited(100_000);
    let available = false;
    let draft = createDraft(page, 1);
    let view!: DraftView;
    keeper = draftKeeper<DocumentDraft>({
      getStorage: () => available ? storage : undefined, shape: documentDraftShape, get: () => draft,
      set: (next) => { draft = next; }, show: (next) => { view = next; },
      open: (raw) => anyVersionDraft(raw, page) ?? createDraft(page, 1), parse: (raw) => anyVersionDraft(raw, page),
    });
    keeper.load(key);
    keeper.begin();
    const notices: { key: string; cause: string }[][] = [];
    stop = watchUnsaved((pending) => notices.push(pending));
    draft = editDraft(draft, 'texto tras cambiar de canal');
    keeper.persist();
    keeper.release(); // Simula salir del editor al cambiar de canal.
    const place = draftPlace(key);
    assert.deepEqual(place, { key, kind: 'documento', channelId: 'channel', pageId: page.id });
    assert.deepEqual(unsavedKeys(), [key]);
    assert.deepEqual(notices.at(-1), [{ key, cause: 'failed' }], 'App recibe el aviso de un borrador que puede abrir');
    let prevented = false;
    target.fire('beforeunload', { preventDefault() { prevented = true; } });
    assert.equal(prevented, true, 'la cancelación del cierre conserva el borrador en memoria');
    available = true;
    target.fire('focus', {}); // La ventana recupera acceso al storage y reintenta.
    assert.deepEqual(unsavedKeys(), []);
    assert.deepEqual(notices.at(-1), [], 'App recibe que el aviso se ha resuelto al recuperar el foco');
    if (!place?.pageId) assert.fail('draftPlace debe devolver la página que se puede abrir');
    const reopenedKey = draftStorageKey(place.channelId, place.pageId);
    assert.equal(reload(storage, reopenedKey).markdown, 'texto tras cambiar de canal');
  } finally {
    keeper?.release();
    stop?.();
    forgetUnsaved(key);
    Object.assign(globalThis, { window: previousWindow, document: previousDocument });
  }
});

test('si otra ventana lo borra, lo pendiente se guarda entero y lo ya guardado se avisa', () => {
  const storage = limited(1e6);
  const a = editor(storage);
  a.type('uno');
  removeDraft(() => storage, 'k');
  a.keeper.refresh(true);
  assert.equal(a.view().gone, true);
  assert.equal(storage.data.size, 0, 'no deshace el borrado por su cuenta');
  a.type('dos');
  assert.equal(a.view().gone, false);
  assert.deepEqual([reload(storage).markdown, reload(storage).history.length], ['dos', 1]);
  assert.ok(storage.data.has('k'), 'vuelve a guardarse también el historial');
});

test('volver a la versión anterior de la aplicación: solo se pregunta si escribió algo distinto', () => {
  const storage = limited(1e6);
  const a = editor(storage);
  a.type('uno');
  a.type('con la nueva');
  oldApp(storage);
  assert.equal(editor(storage).view().state, 'saved', 'abrirla no es escribir');
  assert.equal(editor(storage).draft().markdown, 'con la nueva');
  oldApp(storage, (draft) => editDraft(saveVersion(draft, 'v', 5), 'con la anterior'));
  const b = editor(storage);
  assert.deepEqual([b.view().state, b.view().split, b.draft().markdown], ['conflict', true, 'con la nueva']);
  b.type('con la nueva y más');
  assert.equal(b.view().state, 'conflict');
  assert.equal(editor(storage).view().state, 'conflict', 'cerrar sin elegir no resuelve nada');
  b.keeper.settle(false);
  assert.equal(b.view().state, 'saved');
  const back = reload(storage);
  assert.equal(back.markdown, 'con la anterior');
  assert.equal(back.history.at(-1)?.markdown, 'con la nueva y más');
  assert.equal(editor(storage).view().state, 'saved');
  // Y también si escribe mientras esta está abierta.
  const c = editor(storage);
  oldApp(storage, (draft) => editDraft(draft, 'a la vez'));
  c.type('aquí');
  assert.equal(editor(storage).view().state, 'conflict');
});

test('la versión anterior pisa la clave principal con la página nueva: cada borrador va a su sitio', () => {
  const storage = limited(1e6);
  const next = { ...page, version: 6, markdown: 'Publicado seis' };
  const slots = () => draftSlots(() => storage, 'k', 6, (key): DraftKin => {
    const found = anyVersionDraft(draftStorage<DocumentDraft>(() => storage, key, documentDraftShape).read(), next);
    if (!found) return 'none';
    return found.baseVersion === 6 ? (hasOwnWork(found) ? 'same' : 'blank') : hasOwnWork(found) ? 'other' : 'none';
  }, documentDraftShape);
  editor(storage).type('mío cinco');
  oldApp(storage, (draft) => editDraft(draft, 'seis con la anterior'), next);
  assert.deepEqual(slots(), { home: 'k', others: ['k:v5'] });
  const at = (key: string) => anyVersionDraft(draftStorage<DocumentDraft>(() => storage, key, documentDraftShape).read(), next)?.markdown;
  assert.deepEqual([at('k'), at('k:v5')], ['seis con la anterior', 'mío cinco']);
  // Si además había uno de la seis hecho con la nueva, no queda escondido.
  storage.setItem('k:v6', JSON.stringify(editDraft(createDraft(next, 1), 'seis con la nueva')));
  assert.deepEqual(slots(), { home: 'k:v6', others: ['k:v5', 'k'] });
});

test('la hoja: la versión anterior no hace saltar la pregunta por abrirla, y nada se pierde al elegir', () => {
  const storage = limited(1e6);
  const make = () => draftStorage<SpreadsheetDraft>(() => storage, 'h', spreadsheetDraftShape);
  const start = { ...createSpreadsheetDraft('A,B\n1,2', 'csv'), pageVersion: 3 };
  const store = make();
  let mine = editCell(start, 1, 1, '3');
  store.save(mine);
  mine = addSheetComment(mine, 'A1', 'nota');
  store.save(mine);
  const old = (change: (draft: SpreadsheetDraft) => SpreadsheetDraft) => {
    const value = JSON.parse(storage.getItem('h')!);
    const initial = createSpreadsheetDraft('A,B\n1,2', 'csv');
    storage.setItem('h', JSON.stringify(change({ ...initial, ...value, ...sanitizeSpreadsheetRevisions(value.revisions, value.nextRevisionId) })));
  };
  old((draft) => draft);
  const calm = make();
  assert.equal(JSON.parse(calm.read()!).comments.length, 1);
  assert.equal(calm.foreign(), false);
  old((draft) => editCell(draft, 1, 1, '4'));
  const asks = make();
  asks.read();
  assert.equal(asks.split(), true);
  const [theirs] = asks.others().map((raw) => JSON.parse(raw) as SpreadsheetDraft);
  const kept = keepBothSheets(mine, theirs, 'otra');
  assert.deepEqual([kept.rows[1][1], kept.revisions.at(-1)?.rows[1][1], kept.comments.length], ['3', '4', 1]);
  assert.equal(new Set(kept.revisions.map((item) => item.id)).size, kept.revisions.length);
});

test('elegir un borrador conserva las versiones y la propuesta del otro', () => {
  const base = createDraft(page, 1);
  const mine = editDraft(saveVersion(editDraft(base, 'mía guardada'), 'mía', 2), 'mío');
  const theirs = editDraft(saveVersion(editDraft(base, 'suya guardada'), 'suya', 3), 'suyo');
  const kept = keepBoth(mine, theirs, 'otra', 4);
  assert.deepEqual(kept.history.map((item) => item.markdown), [page.markdown, 'suya guardada', 'mía guardada', 'suyo']);
  assert.equal(new Set(kept.history.map((item) => item.id)).size, 4);
  const proposal = { ...mine, proposal: { stale: false, hunks: [] } } as unknown as DocumentDraft;
  assert.equal(keepBoth(mine, proposal, 'otra', 4).history.at(-1)?.proposal, proposal.proposal);
});

test('el historial de la página anterior no se mezcla si el completo de la nueva no cupo', () => {
  const storage = limited(1e6);
  open(storage).save(createDraft(page, 1));
  const next = createDraft({ ...page, version: 6, markdown: 'seis' }, 2);
  const { setItem } = storage;
  storage.setItem = (key, value) => { if (key === 'k') throw new Error('lleno'); setItem(key, value); };
  const store = open(storage);
  store.read();
  assert.equal(store.save(editDraft(next, 'seis mío')).state, 'partial');
  assert.equal(JSON.parse(open(storage).read()!).history[0].markdown, 'seis');
});

test('lo ilegible se aparta antes de escribir', () => {
  const storage = limited(1e6);
  storage.setItem('k', '{roto');
  storage.setItem('k:actual', '{"markdown":3}');
  const a = editor(storage);
  assert.equal(a.view().damaged, true);
  a.type('nuevo');
  assert.deepEqual([storage.getItem('k:ilegible'), storage.getItem('k:actual:ilegible')], ['{roto', '{"markdown":3}']);
  assert.equal(reload(storage).markdown, 'nuevo');
  storage.setItem('k', '{otra vez');
  editor(storage).type('más');
  assert.equal(storage.getItem('k:ilegible-2'), '{otra vez');
});

test('lo apartado se puede copiar o descartar, y solo se borra lo que se enseñó', () => {
  const storage = limited(1e6);
  storage.setItem('k', '{roto');
  // De otra versión de la misma página, sí; de otra página que empieza igual, no.
  storage.setItem('k:v6:actual:ilegible', '<img src=x onerror=alert(1)> & texto');
  storage.setItem('k2:ilegible', 'ajeno');
  const a = editor(storage);
  const rawHtml = '<img src=x onerror=alert(1)> & texto';
  assert.deepEqual(a.view().aside?.items.map(({ read }) => read()), [{ state: 'ok', text: rawHtml, huella: fingerprint(rawHtml) }]);
  a.type('nuevo');
  assert.deepEqual([a.view().damaged, a.view().aside?.items.map(({ read }) => read())], [false, [
    { state: 'ok', text: '{roto', huella: fingerprint('{roto') }, { state: 'ok', text: rawHtml, huella: fingerprint(rawHtml) },
  ]]);
  // Se vuelve a ofrecer al abrirlo otra vez.
  const b = editor(storage);
  assert.deepEqual(b.view().aside?.items.map(({ read }) => { const result = read(); return result.state === 'ok' ? result.text : ''; }), ['{roto', '<img src=x onerror=alert(1)> & texto']);
  // Otra ventana descarta y aparta otra cosa con el mismo nombre: la de aquí no la borra.
  assert.equal(a.view().aside?.items[0].discard(), true);
  assert.deepEqual(a.view().aside?.items.map(({ read }) => read()), [{ state: 'ok', text: rawHtml, huella: fingerprint(rawHtml) }]);
  storage.setItem('k:ilegible', 'lo último');
  assert.equal(b.view().aside?.items[0].discard(), false);
  assert.equal(storage.getItem('k:ilegible'), 'lo último');
  assert.deepEqual(b.view().aside?.items.map(({ read }) => { const result = read(); return result.state === 'ok' ? result.text : ''; }), ['lo último', '<img src=x onerror=alert(1)> & texto']);
  assert.equal(b.view().aside?.items[0].discard(), true);
  assert.deepEqual([b.view().aside?.items.map(({ read }) => { const result = read(); return result.state === 'ok' ? result.text : ''; }), storage.getItem('k2:ilegible'), reload(storage).markdown], [['<img src=x onerror=alert(1)> & texto'], 'ajeno', 'nuevo']);
});

test('leer lo apartado distingue texto vacío, clave ausente y almacenamiento inaccesible', () => {
  const storage = limited(1e6);
  storage.setItem('k:ilegible', '');
  const store = open(storage);
  store.read();
  const [item] = store.aside();
  assert.deepEqual(store.asideText([item]), { state: 'ok', text: '', huella: fingerprint('') });
  storage.removeItem(item.name);
  assert.deepEqual(store.asideText([item]), { state: 'missing' });
  storage.setItem(item.name, 'texto');
  const getItem = storage.getItem;
  storage.getItem = (key) => { if (key === item.name) throw new Error('inaccesible'); return getItem(key); };
  assert.deepEqual(store.asideText([item]), { state: 'unavailable' });
  const unavailable = draftStorage<DocumentDraft>(() => undefined, 'k');
  assert.deepEqual(unavailable.asideText([{ name: 'k:ilegible', huella: fingerprint('x') }]), { state: 'unavailable' });
});

test('si falla la enumeración al descartar, conserva los demás apartados y avisa del fallo', () => {
  const storage = limited(1e6);
  storage.setItem('k:ilegible', 'primero');
  storage.setItem('k:v6:actual:ilegible', 'segundo');
  const a = editor(storage);
  const [first, second] = a.view().aside!.items;
  storage.key = () => { throw new Error('enumeración inaccesible'); };
  assert.equal(first.discard(), false, 'no confirma un borrado sin poder verificarlo');
  assert.deepEqual(a.view().aside?.items.map(({ read }) => read()), [
    { state: 'missing' }, { state: 'ok', text: 'segundo', huella: fingerprint('segundo') },
  ], 'conserva el aviso del segundo texto');
  assert.equal(storage.getItem(second.id), 'segundo');
});

test('descartar lo apartado hace sitio y se guarda lo que no cabía', () => {
  const storage = limited(8_000);
  storage.setItem('k:ilegible', 'z'.repeat(6_000));
  const a = editor(storage);
  a.type(`Inicio ${'y'.repeat(900)}`);
  assert.notEqual(a.view().state, 'saved');
  a.view().aside?.items[0].discard();
  assert.equal(a.view().state, 'saved');
  assert.match(reload(storage).markdown, /^Inicio y+$/);
});

test('si otra ventana escribe encima sin haber visto lo de aquí, no se sigue lo suyo en silencio', () => {
  const storage = limited(1e6);
  editor(storage).type('común');
  const [a, b] = [editor(storage), editor(storage)];
  a.type('desde A');
  b.keeper.refresh(true);
  assert.deepEqual([b.view().synced, b.draft().markdown], [true, 'desde A'], 'lo normal: se pone al día');
  b.type('desde B');
  // A guarda sin que le haya llegado todavía la marca de B.
  storage.data.set('k:marca', '9-otra~1-antes');
  b.keeper.refresh(true);
  assert.equal(b.view().state, 'conflict');
  assert.equal(b.draft().markdown, 'desde B');
});

test('de una hoja o una presentación sin guardar también se puede copiar el texto', () => {
  const keep = (key: string, draft: object) => {
    const keeper = draftKeeper<object>({ getStorage: () => undefined, shape: {}, get: () => draft, set() {}, show() {}, open: () => draft, parse: () => null });
    keeper.load(key);
    keeper.begin();
    draft = { ...draft };
    keeper.release();
    const text = unsavedText(key);
    assert.deepEqual(unsavedDrafts(), [{ key, cause: 'failed' }]);
    forgetUnsaved(key);
    return text;
  };
  assert.equal(keep('hoja', { rows: [['Mes', 'Nota'], ['Enero', 'dice "sí"\ny sigue']] }), 'Mes\tNota\nEnero\t"dice ""sí""\ny sigue"');
  assert.equal(keep('diapositivas', { slides: [{ title: 'Uno', elements: [{ text: 'a' }, { text: 'b' }], notes: 'n' }, { title: 'Dos', elements: [], notes: '' }] }), 'Uno\na\nb\nNotas: n\n\nDos');
  assert.equal(unsavedText('nada'), '');
});
