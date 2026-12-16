import assert from 'node:assert/strict';
import test from 'node:test';
import { loadDrafts, saveComposer, withDraft, type KeyValue } from '../src/lib/chat.ts';

// Modelo local del contrato de acuse de Chat.svelte; los casos no montan ni invocan Chat.
function simulateAsideDraftFlow() {
  const pending = new Map<string, { revision: number }>();
  return {
    isPending: (channel: string | undefined) => !!channel && pending.has(channel),
    edited(channel: string | undefined) {
      if (channel) {
        const request = pending.get(channel);
        if (request) request.revision++;
      }
    },
    async submit({ channel, text, ask, draft, accepted }: {
      channel: string; text: string; ask: () => Promise<boolean>;
      draft: () => { text: string; replyTo?: string } | undefined;
      accepted: (draft: { text: string; replyTo?: string }) => void;
    }) {
      if (pending.has(channel)) return 'busy' as const;
      const request = { revision: 0 };
      pending.set(channel, request);
      try {
        if (!await ask()) return 'rejected' as const;
        const current = draft();
        if (!current || request.revision !== 0 || current.text !== text) return 'edited' as const;
        accepted(current);
        return 'accepted' as const;
      } finally {
        if (pending.get(channel) === request) pending.delete(channel);
      }
    },
  };
}

class MemoryStorage implements KeyValue {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

test('modelo Node de /aparte: acuse, edición, canal y cita al remontar el compositor', async () => {
  const storage = new MemoryStorage();
  const flow = simulateAsideDraftFlow();
  let drafts = withDraft({}, 'general', '/aparte ¿Cómo va?', 'cita-original', 1);
  assert.equal(saveComposer(storage, drafts, []), true);
  drafts = loadDrafts(storage, 2);
  let resolve!: (accepted: boolean) => void;
  let asks = 0;
  const pendingAsk = () => { asks++; return new Promise<boolean>(done => { resolve = done; }); };
  const submit = (channel = 'general') => flow.submit({
    channel,
    text: drafts[channel]?.text ?? '',
    ask: pendingAsk,
    draft: () => drafts[channel],
    accepted: draft => { drafts = withDraft(drafts, channel, '', draft.replyTo, 3); },
  });

  const first = submit();
  assert.equal(flow.isPending('general'), true);
  const duplicate = await submit();
  assert.equal(duplicate, 'busy');
  assert.equal(asks, 1);
  drafts = withDraft(drafts, 'general', 'Siguiente encargo', 'cita-original', 4);
  flow.edited('general');
  resolve(true);
  assert.equal(await first, 'edited');
  assert.equal(drafts.general.text, 'Siguiente encargo');
  assert.equal(drafts.general.replyTo, 'cita-original');
  assert.equal(flow.isPending('general'), false);

  const sameTextEdit = submit();
  flow.edited('general'); // la persona volvió a editarlo aunque el texto final coincidiera
  resolve(true);
  assert.equal(await sameTextEdit, 'edited');
  assert.equal(drafts.general.text, 'Siguiente encargo');

  // La consulta enviada todavía es la que quedó guardada antes del remontaje.
  drafts = withDraft(drafts, 'general', '/btw ¿Cómo va?', 'cita-original', 5);
  assert.equal(saveComposer(storage, drafts, []), true);
  drafts = loadDrafts(storage, 6);
  const immediate = await flow.submit({
    channel: 'general', text: drafts.general.text, ask: async () => true,
    draft: () => drafts.general,
    accepted: draft => { drafts = withDraft(drafts, 'general', '', draft.replyTo, 7); },
  });
  assert.equal(immediate, 'accepted');
  assert.equal(drafts.general.text, '');
  assert.equal(drafts.general.replyTo, 'cita-original');
});

test('modelo Node de /btw: el acuse tardío no pisa el borrador reemplazado y rechazo conserva texto', async () => {
  const flow = simulateAsideDraftFlow();
  let drafts = {
    general: { text: '/btw ¿Cómo va?', replyTo: 'cita', updated_at_ms: 1 },
    otro: { text: 'Nota para otro chat', updated_at_ms: 2 },
  };
  let resolve!: (accepted: boolean) => void;
  const waiting = flow.submit({
    channel: 'general', text: drafts.general.text,
    ask: () => new Promise<boolean>(done => { resolve = done; }),
    draft: () => drafts.general,
    accepted: draft => { drafts = { ...drafts, general: { text: '', replyTo: draft.replyTo, updated_at_ms: 3 } }; },
  });
  drafts = { ...drafts, general: { text: 'Borrador nuevo', replyTo: 'cita-nueva', updated_at_ms: 4 } };
  flow.edited('general');
  resolve(true);
  assert.equal(await waiting, 'edited');
  assert.equal(drafts.general.text, 'Borrador nuevo');
  assert.equal(drafts.otro.text, 'Nota para otro chat');

  const rejected = await flow.submit({
    channel: 'general', text: drafts.general.text, ask: async () => false,
    draft: () => drafts.general,
    accepted: () => { throw new Error('Un rechazo no debe limpiar el borrador'); },
  });
  assert.equal(rejected, 'rejected');
  assert.equal(drafts.general.text, 'Borrador nuevo');
});
