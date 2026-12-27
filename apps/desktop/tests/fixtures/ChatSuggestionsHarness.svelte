<script lang="ts">
  import { mount, unmount } from 'svelte';
  import Chat from '../../src/lib/Chat.svelte';
  import ExamplePacks from '../../src/lib/ExamplePacks.svelte';
  import { api } from '../../src/lib/api';
  import { store } from '../../src/lib/store.svelte';
  import type { Attachment, Bot, Dispatch } from '../../src/lib/types';

  const bot: Bot = {
    id: 'bot-prueba', name: 'Coordi de prueba', is_front: true, engine: 'fake',
    mascot_seed: 1, created_at_ms: 0,
  };
  const receiver: Bot = {
    id: 'bot-forja', name: 'Forja de prueba', is_front: false, engine: 'fake',
    mascot_seed: 2, created_at_ms: 0, channel_id: 'canal-otro',
  };
  store.bots = [bot, receiver];
  store.channels = [
    { id: 'canal-general', name: 'general', created_at_ms: 0 },
    { id: 'canal-otro', name: 'otro', bot_id: receiver.id, created_at_ms: 0 },
  ];
  store.current = 'general';
  store.view = { kind: 'chat' };
  store.connection = { state: 'connected', socket: 'prueba', capabilities: [] };
  store.loadLastUsage = async () => {};
  store.open = async (name) => { store.current = name; store.view = { kind: 'chat' }; };

  const sends: { channel: string | undefined; text: string }[] = [];
  store.send = async (text) => {
    sends.push({ channel: store.channel?.id, text });
    return true;
  };

  let releaseUpload: ((attachment: Attachment) => void) | undefined;
  let releasePaste: ((attachment: Attachment) => void) | undefined;
  let uploading = false;
  const attachment = (name: string): Attachment => ({
    id: `adj-${name}`, name, mime: 'text/plain', size: 12, kind: 'file',
  });
  api.uploadAttachment = async (_file, name) => {
    if (uploading) return new Promise((resolve) => (releaseUpload = resolve));
    return attachment(name);
  };
  api.pasteClipboardImage = async () => {
    Object.assign(window, { __pasteStarted: true });
    return new Promise((resolve) => (releasePaste = resolve));
  };

  let chat: ReturnType<typeof mount> | null = null;
  mount(ExamplePacks, { target: document.getElementById('packs')! });
  const mountChat = () => {
    if (!chat) chat = mount(Chat, { target: document.getElementById('app')! });
  };
  const unmountChat = async () => {
    if (!chat) return;
    await unmount(chat);
    chat = null;
  };

  Object.assign(window, {
    __test: {
      get sends() { return sends; },
      setChannel(name: string) { store.current = name; },
      setGeneralMessages() {
        store.current = 'general';
        store.messages['canal-general'] = [];
        const message = {
          channel_id: 'canal-general', author: { kind: 'bot' as const, bot_id: receiver.id },
          text: 'Consulta directa', created_at_ms: 10,
        };
        store.apply({ type: 'message_created', message: { ...message, id: 'directo-general', recipient_bot_id: bot.id, engine: 'fake', model: 'modelo-prueba' } });
        store.apply({ type: 'message_created', message: { ...message, id: 'grupo-general' } });
        store.apply({ type: 'message_created', message: { ...message, id: 'motor-sin-modelo', engine: 'fake' } });
      },
      setAnsweredNotices() {
        store.current = 'otro';
        const target = { ...receiver, id: crypto.randomUUID() };
        const senders = [bot, { ...bot, is_front: false, name: 'Lupa de prueba' }]
          .map(sender => ({ ...sender, id: crypto.randomUUID() }));
        store.bots = [...senders, target];
        store.questions = [];
        store.chatDispatches = [];
        store.channels = [{ id: 'canal-otro', name: 'otro', bot_id: target.id, created_at_ms: 0 }];
        const ids = senders.map(() => crypto.randomUUID());
        store.messages['canal-otro'] = senders.map((sender, i) => ({
          id: 'aviso-' + i, channel_id: 'canal-otro', bot_id: null, system: true,
          text: `[omabot:question ${ids[i]} ${sender.id} ${target.id}]\n¿Seguimos?`,
          created_at_ms: i, streaming: false, attachments: [],
        }));
        return ids;
      },
      setDirectDuringReview() {
        store.channels = store.channels.map(c => c.name === 'otro' ? { ...c, bot_id: receiver.id } : c);
        store.current = 'otro';
        store.messages['canal-otro'] = [{
          id: 'directo', channel_id: 'canal-otro', bot_id: bot.id,
          text: 'Consulta directa', created_at_ms: 10, streaming: false, attachments: [],
        }];
        store.chatDispatches = [{
          id: 'revision', task_id: 'tarea-prueba', dispatched_by: bot.id, bot_id: receiver.id,
          attempt: 1, state: 'running', kind: 'review', started_at_ms: 10,
        }];
      },
      setDispatches(dispatches: Dispatch[]) { store.chatDispatches = dispatches; },
      setBotState(id: string, state: 'idle' | 'working' | 'waiting_approval') { store.states[id] = state; },
      botState(id: string) { return store.stateOf(id); },
      setTask() {
        store.tasks = [{ id: 'tarea-prueba', title: 'Comprueba delegación', state: 'in_progress', created_at_ms: 0, updated_at_ms: 0 }];
      },
      setMentionMessage() {
        store.messages['canal-general'] = [
          { id: 'mencion-prueba', channel_id: 'canal-general', bot_id: null,
            text: 'Pregunta a @Forja de prueba.', created_at_ms: 1, streaming: false, attachments: [] },
          { id: 'encargo-prueba', channel_id: 'canal-general', bot_id: 'bot-prueba',
            text: 'Forja de prueba, revisa el cambio.', created_at_ms: 2, streaming: false, attachments: [] },
          { id: 'respuesta-prueba', channel_id: 'canal-general', bot_id: 'bot-forja', in_reply_to: 'encargo-prueba',
            text: '@Coordi de prueba, ya lo revisé.', created_at_ms: 3, streaming: false, attachments: [] },
        ];
      },
      setReviewNotice() {
        store.messages['canal-general'] = [{
          id: 'revision-prueba', channel_id: 'canal-general', bot_id: null, system: true,
          text: 'Hay revisiones nuevas en el PR #527 (https://forja.example/pulls/527)\n\n## Revisión de Forja de prueba (aprueba)\nRevisión lista.',
          created_at_ms: 4, streaming: false, attachments: [],
        }];
      },
      setChatView() { store.view = { kind: 'chat' }; },
      view() { return store.view; },
      current() { return store.current; },
      trialChannel() { return store.packTrial?.channel_id; },
      addReadyFile() {
        store.drafts = {
          ...store.drafts,
          'canal-general': [{ key: -1, ...attachment('listo.txt'), status: 'ready', attachment: attachment('listo.txt') }],
        };
      },
      addPendingFile() {
        uploading = true;
        const draft = { key: -2, name: 'subiendo.txt', size: 12, kind: 'file' as const, status: 'uploading' as const };
        store.drafts = {
          ...store.drafts,
          'canal-general': [...(store.drafts['canal-general'] ?? []), draft],
        };
        void api.uploadAttachment(new File(['contenido'], 'subiendo.txt', { type: 'text/plain' }), 'subiendo.txt').then((a) => {
          store.drafts = {
            ...store.drafts,
            'canal-general': (store.drafts['canal-general'] ?? []).map((item) => item.key === draft.key
              ? { ...item, status: 'ready', attachment: a }
              : item),
          };
        });
      },
      releaseFile() {
        uploading = false;
        releaseUpload?.(attachment('subiendo.txt'));
      },
      releasePaste() { releasePaste?.({
        id: 'captura-wayland', name: 'captura.png', mime: 'image/png', size: 12, kind: 'image',
      }); },
      unmountChat,
      mountChat,
      drafts() { return store.drafts; },
      clearDrafts() { store.drafts = {}; },
    },
  });

  mountChat();
</script>
