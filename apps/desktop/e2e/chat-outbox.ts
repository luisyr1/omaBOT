import { mount, tick, unmount } from 'svelte';
import Chat from '../src/lib/Chat.svelte';
import { api } from '../src/lib/api';
import { COMPOSER_KEY, DRAFTS_KEY, loadDrafts, loadOutbox, saveComposer, type PendingSend } from '../src/lib/chat';
import { store } from '../src/lib/store.svelte';
import type { Accepted, Message } from '../src/lib/types';

export async function checkReopenedFirstSend(target: HTMLElement) {
  const channel = { id: 'canal-de-prueba', name: 'general', created_at_ms: 0 };
  store.channels = [channel];
  store.current = channel.name;
  store.connection = { state: 'connected', socket: '' };
  const originalSend = api.sendMessage;
  const originalHistory = api.channelHistory;
  const originalReactions = api.listReactions;
  api.listReactions = async () => [];
  const result: Record<string, boolean> = {};
  try {
    for (const received of [false, true, 'evicted'] as const) {
      const history: Message[] = [];
      const receipts = new Map<string, Accepted>();
      const ids: string[] = [];
      const message = 'Primer mensaje ficticio';
      api.channelHistory = async () => ({ messages: history });
      store.outbox = [];
      store.messages = {};
      localStorage.removeItem(COMPOSER_KEY);
      api.sendMessage = (_channel, text, _attachments, _mode, opts) => {
        const id = opts!.clientId!;
        ids.push(id);
        const accept = () => {
          const cached = receipts.get(id);
          if (cached) return cached;
          const ack: Accepted = {
            channel_id: channel.id, message_id: `mensaje-${history.length + 1}`,
            bot_id: 'bot-prueba', reply_id: 'turno-prueba', delivery: 'queued',
          };
          const delivered: Message = {
            id: ack.message_id, channel_id: channel.id, author: { kind: 'human' },
            text, created_at_ms: Date.now(),
          };
          history.push(delivered);
          receipts.set(id, ack);
          store.apply({ type: 'message_created', message: delivered });
          return ack;
        };
        if (ids.length > 1) return Promise.resolve(accept());
        if (received) accept();
        return new Promise(() => {});
      };

      let view = mount(Chat, { target });
      await tick();
      const input = target.querySelector<HTMLTextAreaElement>('#msg')!;
      input.value = message;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      await tick();
      input.form!.requestSubmit();
      await tick();
      const inFlight = loadOutbox(localStorage);
      const wasSending = target.textContent!.includes('Enviando…') &&
        JSON.parse(localStorage.getItem(COMPOSER_KEY) ?? '{}').outbox?.[0]?.status === 'sending' &&
        !loadDrafts(localStorage, Date.now())[channel.id];
      await unmount(view);

      // Simula la inicialización de la webview nueva desde localStorage.
      store.outbox = loadOutbox(localStorage);
      store.messages = {};
      await store.loadHistory(channel.name);
      if (received === 'evicted') receipts.clear();
      view = mount(Chat, { target });
      try {
        await tick();
        const alert = target.querySelector('.pending [role="alert"]');
        const buttons = [...(alert?.querySelectorAll('button') ?? [])];
        const labels = buttons.map((button) => button.textContent!.trim()).join(',');
        const visible = alert?.textContent?.includes('No sabemos si llegó') &&
          alert.textContent.includes('podría duplicarse') &&
          labels === 'Enviar de nuevo,Editar,Descartar' &&
          target.querySelector('.pending')?.textContent?.includes(message) &&
          target.querySelector<HTMLTextAreaElement>('#msg')?.value === '';
        const didNotRepeat = ids.length === 1;
        const historyWasVisible = !received ||
          [...target.querySelectorAll('[data-msg]')].some((row) => row.textContent?.includes(message));
        if (received === 'evicted') {
          // Un texto idéntico en el historial no prueba nada. La persona puede salir sin duplicarlo.
          buttons[2]!.click();
        } else {
          buttons[0]!.click();
        }
        await tick();
        result[`reopenedFirstSend_${received}`] = !!visible && wasSending && didNotRepeat && historyWasVisible &&
          inFlight[0]?.client_id === ids[0] && history.length === 1 &&
          (received === 'evicted' ? ids.length === 1 : ids.length === 2 && ids[0] === ids[1]) &&
          !target.querySelector('.pending') && loadOutbox(localStorage).length === 0;
      } finally {
        await unmount(view);
      }
    }
    return { ...result, ...await checkComposerTransfer(target, channel.id) };
  } finally {
    api.sendMessage = originalSend;
    api.channelHistory = originalHistory;
    api.listReactions = originalReactions;
    localStorage.removeItem(COMPOSER_KEY);
  }
}

async function checkComposerTransfer(target: HTMLElement, channelId: string) {
  const text = 'Borrador ficticio';
  const legacy = { [channelId]: { text, updated_at_ms: Date.now() } };
  localStorage.removeItem(COMPOSER_KEY);
  localStorage.setItem(DRAFTS_KEY, JSON.stringify(legacy));
  store.composerDrafts = loadDrafts(localStorage, Date.now());
  store.outbox = [];
  store.messages = {};
  const view = mount(Chat, { target });
  const setItem = Storage.prototype.setItem;
  const removeItem = Storage.prototype.removeItem;
  let blockedWrites = 0;
  let interruptedCleanup = false;
  let atCut: { draft: boolean; outbox: number; oldDraft: boolean } | undefined;
  let requests = 0;
  api.sendMessage = () => {
    requests++;
    return new Promise(() => {});
  };
  try {
    await tick();
    const input = target.querySelector<HTMLTextAreaElement>('#msg')!;
    Storage.prototype.setItem = function (key, value) {
      if (key === COMPOSER_KEY) {
        blockedWrites++;
        throw new DOMException('Almacenamiento de prueba lleno', 'QuotaExceededError');
      }
      setItem.call(this, key, value);
    };
    input.form!.requestSubmit();
    await tick();
    const failedWriteKeptDraft = blockedWrites === 1 && requests === 0 && input.value === text &&
      loadDrafts(localStorage, Date.now())[channelId]?.text === text && loadOutbox(localStorage).length === 0;

    Storage.prototype.setItem = function (key, value) {
      setItem.call(this, key, value);
      if (key === COMPOSER_KEY) {
        // Lee exactamente lo que vería una reapertura antes de la limpieza de la clave antigua.
        atCut = {
          draft: !!loadDrafts(localStorage, Date.now())[channelId],
          outbox: loadOutbox(localStorage).length,
          oldDraft: !!localStorage.getItem(DRAFTS_KEY),
        };
      }
    };
    Storage.prototype.removeItem = function (key) {
      if (key === DRAFTS_KEY) {
        interruptedCleanup = true;
        throw new DOMException('No se pudo limpiar el borrador antiguo', 'SecurityError');
      }
      removeItem.call(this, key);
    };
    input.form!.requestSubmit();
    await tick();
    const cutAndCleanupKeptOnlyOutbox = !!atCut?.oldDraft && !atCut.draft && atCut.outbox === 1 &&
      interruptedCleanup && Number(requests) === 1 && String(input.value) === '' &&
      !loadDrafts(localStorage, Date.now())[channelId] && loadOutbox(localStorage).length === 1;
    const clip: PendingSend = {
      client_id: 'adjunto-pendiente', channel_id: channelId, text: '', mode: 'queue',
      attachments: ['captura-pegada'], created_at_ms: Date.now(), status: 'uncertain',
    };
    store.outbox = [clip];
    saveComposer(localStorage, {}, [clip]);
    await tick();
    const edit = [...target.querySelectorAll<HTMLButtonElement>('.pending button')]
      .find((button) => button.textContent?.trim() === 'Editar');
    edit!.click();
    await tick();
    const editKeptAttachment = loadOutbox(localStorage)[0]?.attachments[0] === 'captura-pegada' &&
      !!target.querySelector('.pending') && target.textContent!.includes('Se conservan en la bandeja');
    return { failedWriteKeptDraft, cutAndCleanupKeptOnlyOutbox, editKeptAttachment };
  } finally {
    Storage.prototype.setItem = setItem;
    Storage.prototype.removeItem = removeItem;
    localStorage.removeItem(DRAFTS_KEY);
    await unmount(view);
  }
}
