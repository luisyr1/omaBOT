// Editor de textos en la versión web (#1248) con un puente falso. Se compila en modo `web`, como
// `npm run build:web`, y monta la lista de páginas real del canal (ChannelPages → DocumentDraft).
// Las llamadas pasan por el transporte WebSocket real de la web; el WebSocket es de mentira y
// responde dentro de la página como `omabot web` con el motor `fake`: lista una página, la
// devuelve, acepta el envío y deja en el chat una propuesta con dos cambios. La prueba
// tests/document-editor-web.browser.ts lo recorre solo con teclado; `window.__documentEditorWeb`
// expone lo que ha recibido el puente.
import { mount } from 'svelte';
import '../src/app.css';
import ChannelPages from '../src/lib/ChannelPages.svelte';
import { store } from '../src/lib/store.svelte';
import { createWebTransport, isWeb, setTransport, type SocketLike } from '../src/lib/transport';
import type { Accepted, Channel, ChannelPage, Message } from '../src/lib/types';

const CHANNEL = 'canal-web';
const BOT = 'bot-fake';
const PAGE: ChannelPage = {
  id: 'informe-trimestral',
  title: 'Informe trimestral',
  version: 3,
  markdown: '# Informe trimestral\n\nLas ventas subieron en marzo.\n\nEl equipo cerró tres proyectos.\n\nQueda pendiente la auditoría.\n',
};

/** La respuesta del motor fake: dos cambios en párrafos separados sobre el texto enviado. */
function fakeProposal(text: string): string {
  const payload = JSON.parse(text) as { edited_text?: string };
  if (typeof payload.edited_text !== 'string') return text;
  return JSON.stringify({
    ...payload,
    edited_text: payload.edited_text
      .replace('Las ventas subieron en marzo.', 'Las ventas subieron un 12 % en marzo.')
      .replace('Queda pendiente la auditoría.', 'La auditoría queda fijada para abril.'),
  });
}

const commands: string[] = [];
const sends: { channel: string; text: string }[] = [];
const replies: Message[] = [];

type Call = { cmd: string; args?: Record<string, unknown> };

function answer(call: Call): unknown {
  if (call.cmd === 'send_message') {
    const channel = String(call.args?.channel ?? '');
    const text = String(call.args?.text ?? '');
    sends.push({ channel, text });
    const replyId = `respuesta-fake-${sends.length}`;
    replies.push({
      id: replyId, channel_id: channel, author: { kind: 'bot', bot_id: BOT },
      text: fakeProposal(text), in_reply_to: `mensaje-${sends.length}`, created_at_ms: Date.now(),
    } as Message);
    const accepted: Accepted = {
      message_id: `mensaje-${sends.length}`, channel_id: channel, bot_id: BOT, reply_id: replyId, delivery: 'started',
    };
    return accepted;
  }
  if (call.cmd === 'request') {
    const req = (call.args?.req ?? {}) as { type?: string; channel?: string; page_id?: string };
    if (req.channel !== CHANNEL) throw 'canal desconocido';
    if (req.type === 'list_channel_pages') {
      return { pages: [{ id: PAGE.id, title: PAGE.title, version: PAGE.version }] };
    }
    if (req.type === 'get_channel_page' && req.page_id === PAGE.id) return { page: PAGE };
    if (req.type === 'list_messages') return { messages: replies.filter((reply) => reply.channel_id === req.channel) };
    throw `unknown request \`${req.type}\``;
  }
  throw `unknown command \`${call.cmd}\``;
}

/** WebSocket de mentira: habla el protocolo de `/ws` (ver transport.ts) sin salir de la página. */
function fakeSocket(): SocketLike {
  const socket: SocketLike & { readyState: number } = {
    readyState: 0,
    onopen: null,
    onmessage: null,
    onclose: null,
    onerror: null,
    send(data: string) {
      const msg = JSON.parse(data) as { id?: number; auth?: string } & Call;
      if (typeof msg.id !== 'number') return;
      commands.push(msg.cmd === 'request' ? `request:${(msg.args?.req as { type?: string })?.type}` : msg.cmd);
      let reply: string;
      try {
        reply = JSON.stringify({ id: msg.id, ok: answer(msg) });
      } catch (error) {
        reply = JSON.stringify({ id: msg.id, err: String(error) });
      }
      setTimeout(() => socket.onmessage?.({ data: reply }), 0);
    },
    close() {
      socket.readyState = 3;
    },
  };
  setTimeout(() => {
    socket.readyState = 1;
    socket.onopen?.({});
  }, 0);
  return socket;
}

if (!isWeb()) throw new Error('Este arnés se compila con `--mode web`, como `npm run build:web`.');
document.documentElement.classList.add('web');
setTransport(createWebTransport({ url: 'ws://puente-falso/ws', auth: 'token-de-prueba', socket: fakeSocket }));

const channel: Channel = { id: CHANNEL, name: 'Informe', created_at_ms: 1, bot_id: BOT };
store.channels = [channel];

Object.assign(window, { __documentEditorWeb: { commands, sends, replies, original: PAGE.markdown } });
mount(ChannelPages, { target: document.getElementById('app')!, props: { channelId: CHANNEL } });
