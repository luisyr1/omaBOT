<script lang="ts">
  // «Tomar el control» con el chat, «Te necesita» y la tienda reales y datos ficticios. `?view=`:
  // chat o inbox. `window.__handoff` manda los mismos eventos que omabotd en cada fase.
  import Chat from '../../src/lib/Chat.svelte';
  import InboxView from '../../src/lib/InboxView.svelte';
  import { api } from '../../src/lib/api';
  import { AGAIN, LATER, MORE, RETURN, TAKE, UNABLE } from '../../src/lib/browser-handoff';
  import { store } from '../../src/lib/store.svelte';
  import type { AttentionItem, Bot, BotState, Question } from '../../src/lib/types';

  const view = new URLSearchParams(location.search).get('view') ?? 'chat';
  const bot = { id: 'atlas', name: 'Atlas', engine: 'fake', mascot_seed: 4, created_at_ms: 0, channel_id: 'dm', capabilities: ['browser'],
    mascot: { kind: 'nube', material: 'solido', eyes: 'pastillas', gaze: 'frente', color: '#e0af68' } } as unknown as Bot;
  store.bots = [bot];
  store.channels = [{ id: 'dm', name: 'dm', bot_id: 'atlas', created_at_ms: 0 }];
  store.current = 'dm';
  store.view = { kind: 'chat' };
  store.connection = { state: 'connected', socket: 'prueba', capabilities: [] };
  store.status = { bots: 1 } as typeof store.status;
  store.teamLoad = 'ready';
  store.engines = { engines: [], default_engine: 'fake', checked_at_ms: 0 };
  store.loadLastUsage = async () => {};
  store.messages.dm = [
    { id: 'm1', channel_id: 'dm', bot_id: null, text: 'Descarga la factura de diciembre de la luz, por favor.', created_at_ms: Date.now() - 90_000, streaming: false, attachments: [] },
    { id: 'm2', channel_id: 'dm', bot_id: 'atlas', text: 'Voy a ello.', created_at_ms: Date.now() - 80_000, streaming: false, attachments: [], completedReply: true },
  ];

  const calls: string[] = [];
  const notices: string[] = [];
  let items: AttentionItem[] = [];
  let current: Question | undefined;
  let seq = 0;
  const fake = api as unknown as Record<string, (...args: any[]) => Promise<unknown>>;
  fake.attention = async () => ({ count: items.length, items, unread: [] });
  fake.listQuestions = async () => (current ? [current] : []);
  fake.notify = async (title: string, body: string) => { notices.push(`${title} | ${body}`); };
  fake.sendMessage = async (channel: string, text: string) => { calls.push(`mensaje:${channel}:${text}`); return { delivery: 'started', reply_id: 'r', bot_id: 'atlas' }; };
  fake.answerQuestion = async (id: string, answer: string) => {
    calls.push(answer);
    const question = { ...current!, state: 'answered', answer } as Question;
    current = undefined;
    items = [];
    store.apply({ type: 'question_answered', question });
    return { question };
  };

  const site = 'luzclara.example';
  const TEXT = {
    asking: `Atlas necesita entrar en ${site} (dice que para «descargar la factura de diciembre»): abre su navegador, escribe tu usuario y tu contraseña y pulsa «${RETURN}».`,
    control: `Tienes el control del navegador de Atlas en ${site}: escribe tu usuario y tu contraseña en su ventana y, al acabar, pulsa «${RETURN}» sin cerrarla. Mientras, Atlas no ve ni toca nada.`,
    closed: `Se ha cerrado la ventana de ${site}. Si ya habías terminado, pulsa «${RETURN}» (si la web no te recuerda, Atlas te lo volverá a pedir); si no, ábrela otra vez: Atlas sigue esperando donde estaba.`,
    failed: `No he podido abrir la ventana de ${site}: no encuentro una sesión de escritorio abierta en este equipo. Prueba a abrirla otra vez: Atlas sigue esperando donde estaba.`,
  };
  const OPTIONS = { asking: [TAKE, LATER], control: [RETURN, MORE, UNABLE], closed: [AGAIN, RETURN, UNABLE], failed: [AGAIN, UNABLE] };

  const state = (value: BotState) => store.apply({ type: 'bot_state_changed', bot_id: 'atlas', state: value });
  Object.assign(window, { __handoff: {
    calls, notices, state,
    async card(kind: keyof typeof TEXT, minutes = 10) {
      const id = `q${++seq}`;
      current = { id, bot_id: 'atlas', channel_id: 'dm', question: TEXT[kind], options: OPTIONS[kind], on_expiry: OPTIONS[kind].at(-1), urgency: 'high',
        state: 'pending', created_at_ms: Date.now(), expires_at_ms: Date.now() + minutes * 60_000 + 500, origin: 'chat',
        approval: { action: 'browser_handoff_control', scope: `https://${site}` } } as Question;
      items = [{ key: `question:${id}`, kind: 'approval', source: 'browser_handoff', title: TEXT[kind], detail: TEXT[kind], bot_id: 'atlas', channel_id: 'dm',
        ref_id: id, urgency: 'high', options: OPTIONS[kind], created_at_ms: Date.now(), expires_at_ms: current.expires_at_ms }];
      store.apply({ type: 'question_asked', question: current });
      state('waiting_approval');
      await store.loadAttention();
    },
    async expire() {
      const question = { ...current!, state: 'expired', answer: current!.on_expiry } as Question;
      current = undefined;
      items = [];
      store.apply({ type: 'question_expired', question });
      await store.loadAttention();
    },
  } });
</script>

<div style="height: 100vh; display: grid; overflow: auto">
  {#if view === 'chat'}<Chat />{:else}<InboxView />{/if}
</div>
