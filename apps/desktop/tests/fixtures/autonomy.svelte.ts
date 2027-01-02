// La ficha y la franja del chat de verdad, con un puente falso. No hay daemon, sistema ni contraseña.
import { mount } from 'svelte';
import './skin-param';
import '../../src/lib/settings.css';
import Autonomy from '../../src/lib/Autonomy.svelte';
import { store } from '../../src/lib/store.svelte';
import { setTransport } from '../../src/lib/transport';

const params = new URLSearchParams(location.search);
const calls: any[] = [];
let state: any = params.has('on') ? { state: 'on', until_ms: Date.now() + 3 * 3_600_000 } : { state: 'off' };
let queryFailure: unknown;
let unavailable = params.has('old');
let readPriorGrantAsOff = false;
/** Lo que contesta el siguiente cambio: un estado, un fallo, `lost` (se hace y se pierde la respuesta), `hold` (se hace y tarda la respuesta) `later` (tarda en llegar) o
    `adrift` (tras el primer aviso se pierde la respuesta y llega con el segundo). */
let next: any;
let release: (() => void) | undefined;
/** Como el daemon: cada «encender» o «apagar» invalida lo que se pidió antes. */
let ends = params.has('on') ? 1 : 0;
/** Con `slow`, las consultas miran ya pero contestan cuando se diga. */
let slow = false;
const late: (() => void)[] = [];

setTransport({
  listen: async () => () => {},
  invoke: async (cmd, args) => {
    if (cmd !== 'bot_autonomy') throw 'sin daemon';
    const req = (args as any).req;
    calls.push(req);
    if (unavailable) throw 'unsupported';
    if (req.type === 'get_autonomy') {
      if (queryFailure) throw queryFailure;
      if (readPriorGrantAsOff) return { state: 'off', pass: String(ends) } as never;
      const seen = { ...state, ...(state.state === 'off' ? { pass: String(ends) } : {}) };
      if (slow) await new Promise<void>((resolve) => { late.push(resolve); });
      return seen as never;
    }
    readPriorGrantAsOff = false;
    const script = next;
    next = undefined;
    if (script?.fail) throw script.fail;
    if (script?.state) return script as never;
    const held = () => new Promise<void>((resolve) => { release = resolve; });
    if (script === 'adrift') {
      await held();
      void held().then(() => { if (req.pass === String(ends)) { ends += 1; state = { state: 'on', until_ms: Date.now() + 8 * 3_600_000 }; } });
      throw 'unknown';
    }
    if (script === 'later') await held();
    if (!req.on) ends += 1;
    else if (req.pass !== String(ends)) return { state: 'refused', message: 'Algo ha cambiado.' } as never;
    else ends += 1;
    const reply = req.on ? { state: 'on', until_ms: Date.now() + 8 * 3_600_000 } : { state: 'off', pass: String(ends) };
    state = reply;
    // Hecho, pero la respuesta se pierde o tarda.
    if (script === 'lost') { queryFailure = 'unknown'; throw 'unknown'; }
    if (script === 'hold') await held();
    return structuredClone(reply) as never;
  },
});
const connection = (value: 'connected' | 'disconnected') => { store.connection = { state: value, socket: 'prueba', capabilities: [] }; };
connection('connected');
let painted = false;
new MutationObserver(() => { painted ||= !!document.querySelector('[data-autonomy]'); }).observe(document.body, { childList: true, subtree: true });
const props = $state({ botId: 'b1', botName: 'Pixel' });
mount(Autonomy, { target: document.getElementById('strip')!, props: { get botId() { return props.botId; }, get botName() { return props.botName; }, strip: true } });
mount(Autonomy, { target: document.getElementById('card')!, props: { get botId() { return props.botId; }, get botName() { return props.botName; }, able: !params.has('other'), asks: params.has('asks') } });
(window as any).__autonomy = {
  calls,
  painted: () => painted,
  next: (script: unknown) => { next = script; },
  release: () => release?.(),
  /** Para soltar más tarde la que espera ahora, aunque luego espere otra. */
  waiting: () => release,
  slow: (value: boolean) => { slow = value; },
  answer: () => { for (const one of late.splice(0)) one(); },
  connection,
  bot: (botId: string, botName: string) => { props.botId = botId; props.botName = botName; },
  set: (value: unknown) => { state = value; window.dispatchEvent(new Event('focus')); },
  onElsewhere: () => { ends += 1; state = { state: 'on', until_ms: Date.now() + 3_600_000 }; },
  offElsewhere: () => { ends += 1; state = { state: 'off' }; },
  failQuery: (reason?: unknown) => { queryFailure = reason; window.dispatchEvent(new Event('focus')); },
  unavailable: (value: boolean) => { unavailable = value; },
  readOffOnce: () => { readPriorGrantAsOff = true; window.dispatchEvent(new Event('focus')); },
  expire: () => { state = { state: 'off' }; window.dispatchEvent(new Event('focus')); },
};
