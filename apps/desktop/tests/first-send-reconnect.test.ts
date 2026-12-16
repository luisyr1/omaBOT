import assert from 'node:assert/strict';
import test from 'node:test';
import { loadOutbox, saveComposer, withDraft, type KeyValue, type PendingSend } from '../src/lib/chat.ts';

// Los puertos siguientes modelan el contrato de store.svelte.ts; no invocan OmabotStore.
// Las únicas unidades de producto probadas directamente aquí son loadOutbox/saveComposer/withDraft.

class MemoryStorage implements KeyValue {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

const pending = (channel_id: string, status: PendingSend['status']): PendingSend => ({
  client_id: 'envio-reintentable', channel_id, text: 'Primer encargo', mode: 'queue',
  attachments: [], created_at_ms: 10, status,
});

type Receipt = { channel_id: string; delivery: 'started' | 'queued' | 'steered' | 'stopped'; bot_id?: string; reply_id?: string };

function modelConfirm(outbox: PendingSend[], messages: { author: { kind: string }; channel_id: string; client_id?: string }[]) {
  return outbox.filter(p => p.status === 'unsent' || !messages.some(m =>
    m.author.kind === 'human' && m.channel_id === p.channel_id && !!m.client_id && m.client_id === p.client_id));
}

function modelRemove(outbox: PendingSend[], target: PendingSend) {
  return outbox.filter(p => p.channel_id !== target.channel_id || p.client_id !== target.client_id);
}

async function simulateDelivery(target: PendingSend, ports: {
  connected: () => boolean;
  revision: () => number;
  save: () => boolean;
  send: (pending: PendingSend) => Promise<Receipt>;
  remove: (pending: PendingSend) => void;
  ensureReply: (channel: string, replyId: string, botId: string) => void;
}) {
  if (!ports.connected()) {
    if (target.status === 'uncertain') return false;
    target.status = 'unsent';
    ports.save();
    return false;
  }
  if (target.status !== 'sending') {
    target.status = 'sending';
    if (!ports.save()) return false;
  }
  const revision = ports.revision();
  try {
    const receipt = await ports.send(target);
    if (receipt.delivery !== 'stopped' && receipt.channel_id !== target.channel_id) throw new Error('Canal de acuse incorrecto');
    ports.remove(target);
    ports.save();
    if (revision !== ports.revision() || receipt.delivery !== 'started') return true;
    if (receipt.reply_id && receipt.bot_id) ports.ensureReply(target.channel_id, receipt.reply_id, receipt.bot_id);
    return true;
  } catch (error) {
    target.status = 'uncertain';
    target.error = String(error);
    ports.save();
    return false;
  }
}

test('modelo Node de acuse/evento/historial: no duplica ni confirma texto o canal ajenos', () => {
  const storage = new MemoryStorage();
  const first = pending('canal-coordi', 'sending');
  const other = pending('canal-redactor', 'uncertain');
  let outbox = [first, other];
  assert.equal(saveComposer(storage, {}, outbox), true);
  assert.deepEqual(loadOutbox(storage), [{ ...first, status: 'uncertain' }, other],
    'al reabrir, sending se recupera como incierto con su client_id');

  // El evento de otro canal conserva el envío aunque reutilice ID y texto.
  const unrelated = { author: { kind: 'human' }, channel_id: 'canal-ajeno', client_id: first.client_id, text: first.text };
  outbox = modelConfirm(outbox, [unrelated]);
  assert.equal(outbox.length, 2);
  outbox = modelConfirm(outbox, [{ author: { kind: 'human' }, channel_id: first.channel_id, text: first.text }]);
  outbox = modelConfirm(outbox, [{ author: { kind: 'bot' }, channel_id: first.channel_id, client_id: first.client_id }]);
  assert.equal(outbox.length, 2, 'texto sin identidad y mensajes de bot no prueban el envío');

  // El evento puede llegar antes del acuse; el historial repetido es idempotente.
  const message = { author: { kind: 'human' }, channel_id: first.channel_id, client_id: first.client_id, text: first.text };
  outbox = modelConfirm(outbox, [message]);
  outbox = modelConfirm(outbox, [message]);
  assert.deepEqual(outbox, [other]);
  // Un acuse tardío del mismo envío no resucita ni duplica el registro.
  outbox = modelRemove(outbox, first);
  assert.deepEqual(outbox, [other]);
  assert.equal(saveComposer(storage, {}, outbox), true);

  const recovered = loadOutbox(storage);
  assert.deepEqual(recovered, [other]);
});

test('modelo Node de acuses tempranos/tardíos: un envío y respuesta solo para started vigente', async () => {
  for (const delivery of ['queued', 'started'] as const) for (const eventFirst of [true, false]) {
    const sent = pending('canal-coordi', 'sending');
    const other = pending('canal-redactor', 'uncertain');
    let outbox = [sent, other];
    let revision = 1;
    let sends = 0;
    const replies: string[] = [];
    let accept!: (receipt: SendReceipt) => void;
    const delivering = simulateDelivery(sent, {
      connected: () => true,
      revision: () => revision,
      save: () => true,
      send: () => { sends++; return new Promise<SendReceipt>(resolve => { accept = resolve; }); },
      remove: item => { outbox = modelRemove(outbox, item); },
      notice: () => {},
      ensureReply: (_channel, replyId) => replies.push(replyId),
    });
    assert.equal(sent.status, 'sending');
    const message = { author: { kind: 'human' }, channel_id: sent.channel_id, client_id: sent.client_id };
    if (eventFirst) {
      outbox = modelConfirm(outbox, [message]);
      outbox = modelConfirm(outbox, [message]); // el historial repite el evento
      assert.deepEqual(outbox, [other]);
      revision++; // la conexión cambia antes de que llegue el acuse tardío
    }
    accept({ delivery, channel_id: sent.channel_id, bot_id: 'coordi', reply_id: 'turno' });
    assert.equal(await delivering, true);
    if (!eventFirst) outbox = modelConfirm(outbox, [message]);
    assert.deepEqual(outbox, [other]);
    assert.equal(sends, 1);
    assert.deepEqual(replies, delivery === 'started' && !eventFirst ? ['turno'] : []);
  }
});

test('modelo Node: fallo tras reconectar conserva el ID incierto para el siguiente intento', async () => {
  const sent = pending('canal-coordi', 'sending');
  let outbox = [sent];
  let revision = 1;
  const ids: string[] = [];
  let reject!: (error: Error) => void;
  const ports = {
    connected: () => true,
    revision: () => revision,
    save: () => true,
    send: (item: PendingSend) => {
      ids.push(item.client_id);
      return ids.length === 1
        ? new Promise<Receipt>((_, fail) => { reject = fail; })
        : Promise.resolve({ delivery: 'queued' as const, channel_id: item.channel_id });
    },
    remove: (item: PendingSend) => { outbox = modelRemove(outbox, item); },
    ensureReply: () => { throw new Error('Un acuse queued no crea un turno adicional'); },
  };
  const oldAttempt = simulateDelivery(sent, ports);
  revision++;
  reject(new Error('socket anterior cerrado'));
  assert.equal(await oldAttempt, false);
  assert.equal(sent.status, 'uncertain');
  assert.deepEqual(outbox, [sent]);

  assert.equal(await simulateDelivery(sent, ports), true);
  assert.deepEqual(ids, [sent.client_id, sent.client_id]);
  assert.deepEqual(outbox, []);
});

test('modelo Node: fallo/acuse de otro canal deja el envío reintentable', async () => {
  const sent = pending('canal-coordi', 'uncertain');
  let outbox = [sent];
  let calls = 0;
  const sentIds: string[] = [];
  const deliverAgain = (receipt: Promise<Receipt>) => simulateDelivery(sent, {
    connected: () => true, revision: () => 1, save: () => true,
    send: pending => { calls++; sentIds.push(pending.client_id); return receipt; },
    remove: item => { outbox = modelRemove(outbox, item); }, ensureReply: () => {},
  });
  assert.equal(await deliverAgain(Promise.reject(new Error('corte'))), false);
  assert.equal(sent.status, 'uncertain');
  assert.equal(sent.error, 'Error: corte');
  assert.equal(outbox[0].client_id, 'envio-reintentable');
  const retryResult = await deliverAgain(Promise.resolve({ delivery: 'queued', channel_id: 'canal-otro' }));
  assert.equal(retryResult, false);
  assert.equal(sent.status, 'uncertain');
  assert.equal(calls, 2);
  assert.equal(outbox.length, 1);
  assert.equal(outbox[0].client_id, sent.client_id);
  assert.equal(await deliverAgain(Promise.resolve({ delivery: 'queued', channel_id: sent.channel_id })), true);
  assert.equal(calls, 3);
  assert.deepEqual(sentIds, [sent.client_id, sent.client_id, sent.client_id]);
  assert.equal(outbox.length, 0);
});

test('helpers reales del borrador y modelo Node de editar/descartar por envío', () => {
  const edit = pending('canal-coordi', 'uncertain');
  const other = pending('canal-redactor', 'uncertain');
  const restored = {
    drafts: withDraft({}, edit.channel_id, edit.text, edit.reply_to, 42),
    outbox: edit.attachments.length ? [edit, other] : modelRemove([edit, other], edit),
  };
  assert.equal(restored.drafts[edit.channel_id].text, edit.text);
  assert.deepEqual(restored.outbox, [other]);
  assert.deepEqual(modelRemove([edit, other], other), [edit]);

  const withAttachment = { ...edit, attachments: ['adjunto'] };
  const attachmentEdit = {
    drafts: withDraft({}, withAttachment.channel_id, withAttachment.text, withAttachment.reply_to, 43),
    outbox: withAttachment.attachments.length ? [withAttachment, other] : modelRemove([withAttachment, other], withAttachment),
  };
  assert.deepEqual(attachmentEdit.outbox, [withAttachment, other]);
});
