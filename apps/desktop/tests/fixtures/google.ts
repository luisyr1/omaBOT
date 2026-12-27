// «Complementos» de verdad con un puente falso y datos inventados. No hay Google, daemon ni red.
import { flushSync, mount, unmount } from 'svelte';
import './skin-param';
import '../../src/lib/settings.css';
import PluginsView from '../../src/lib/PluginsView.svelte';
import { google, type AgendaEvent } from '../../src/lib/google';
import { store } from '../../src/lib/store.svelte';
import { setTransport } from '../../src/lib/transport';

type Reply = Record<string, unknown> & { state: string };
type Script = Reply | { fail: string } | 'hold';

const params = new URLSearchParams(location.search);
const day = params.get('day') ?? '2026-12-22';
/** La hora de la prueba es siempre la misma: las 10:05 de ese día. */
const NOW = Date.UTC(2026, 11, 22, 9, 5);
Date.now = () => NOW + performance.now();

const at = (from: string | null, to: string | null, over: Partial<AgendaEvent> & { title: string | null }): AgendaEvent => {
  const ms = (hour: string) => Date.UTC(2026, 11, 22, Number(hour.slice(0, 2)) - 1, Number(hour.slice(3)));
  return {
    place: null, calendar: 'Personal', all_day: false, from, to, guests: 0, declined: false,
    start_ms: from ? ms(from) : ms('00:00') - 3_600_000, end_ms: to ? ms(to) : ms('24:00') + 3_600_000, ...over,
  };
};
const usual: AgendaEvent[] = [
  at(null, null, { title: 'Festivo inventado', all_day: true, calendar: 'Fiestas' }),
  at('08:30', '09:00', { title: 'Llevar el paquete', place: 'Oficina de ejemplo' }),
  at('10:00', '10:45', { title: 'Repaso con Vega', guests: 2, calendar: 'Trabajo' }),
  at('13:00', '14:30', { title: 'Comida con el equipo ficticio', place: 'Café Imaginario, calle Mayor 7', guests: 5 }),
  at('17:00', '17:30', { title: 'Llamada que no era para mí', declined: true, guests: 1, calendar: 'Trabajo' }),
  at('23:30', null, { title: 'Tren nocturno', place: 'Estación del Ejemplo' }),
];
let events = usual;

const calls: Record<string, any>[] = [];
const opened: string[] = [];
const next: Record<string, Script[]> = {};
let account: Reply | undefined = params.has('on') ? {
  state: 'connected', account: params.get('account') ?? 'vega@ejemplo.test',
  needs_reconnect: params.has('reconnect'), needs_key: false, unconfirmed: params.has('ask'), project: '482100',
} : undefined;
let run = false;
let failed: Reply | undefined;
let openFails = false;
const held: ((reply: Reply) => void)[] = [];
const waiters: (() => void)[] = [];
const waiting = { state: 'waiting', auth_url: 'https://google.ejemplo.test/permiso?state=x', seconds_left: 290 };

const status = (): Reply => (run ? waiting : (failed ?? account ?? { state: 'disconnected' }));
const wake = () => { for (const one of waiters.splice(0)) one(); };

async function answer(req: any): Promise<Reply> {
  calls.push(req);
  const script = next[req.type]?.shift();
  if (script === 'hold') return new Promise((resolve) => held.push(resolve));
  if (script && 'fail' in script) throw script.fail;
  if (script) return structuredClone(script as Reply);
  switch (req.type) {
    case 'google_connect':
      // Como el daemon: sin llave usa la guardada, si la hay y Google aún la reconoce.
      if (!req.key && !account) return { state: 'failed', problem: 'not_connected' };
      if (!req.key && account?.needs_key) return { state: 'failed', problem: 'invalid_key' };
      run = true; failed = undefined; return status();
    case 'google_wait': if (run) await new Promise<void>((resolve) => waiters.push(resolve)); return status();
    case 'google_cancel': run = false; failed = undefined; wake(); return status();
    case 'google_confirm':
      if (account && req.account === account.account) account = { ...account, unconfirmed: false };
      return status();
    case 'google_agenda':
      if (account?.unconfirmed) return { state: 'failed', problem: 'unconfirmed' };
      return { state: 'agenda', agenda: { day, events, truncated: false, unread: 0 } };
    case 'google_disconnect': account = undefined; return { state: 'removed', revoked: true };
    default: return status();
  }
}

setTransport({
  listen: async () => () => {},
  invoke: async (cmd, args) => {
    if (cmd === 'google_account') return answer((args as any).req) as never;
    if (cmd === 'request' && (args as any).req?.type === 'preview_template') {
      const document = JSON.parse((args as any).req.document as string);
      return { document, preview_id: 'vista-previa-ficticia', warnings: [], blocked: false } as never;
    }
    if (cmd === 'open_url') {
      opened.push((args as any).url);
      if (openFails) throw `no se pudo abrir ${(args as any).url}`;
      return undefined as never;
    }
    if (cmd === 'list_plugins') return [] as never;
    throw 'sin daemon';
  },
});

const host = params.get('host');
if (host) google.host = () => host as 'mac' | 'web';
const connection = (state: 'connected' | 'disconnected') => {
  store.connection = { state, socket: 'prueba', capabilities: params.has('old') ? [] : ['google_calendar_connect_v1'] };
};
connection('connected');

const target = document.getElementById('app')!;
target.className = 'pane';
target.style.cssText = 'height:100vh;display:grid;overflow:hidden';
let view = mount(PluginsView, { target });

Object.assign(window, {
  __google: {
    calls, opened, connection, at,
    script: (type: string, ...replies: Script[]) => { next[type] = replies; },
    /** La persona termina en el navegador. */
    finish: (problem?: string, keyring?: string) => {
      run = false;
      if (problem) failed = { state: 'failed', problem, ...(keyring ? { keyring } : {}) };
      else account = { state: 'connected', account: 'vega@ejemplo.test', needs_reconnect: false, needs_key: false, unconfirmed: account?.unconfirmed ?? true, project: '482100' };
      wake();
    },
    account: (over: object) => {
      run = false;
      failed = undefined;
      account = {
        state: 'connected', account: 'vega@ejemplo.test', needs_reconnect: false,
        needs_key: false, unconfirmed: false, project: '482100', ...account, ...over,
      };
    },
    events: (list: AgendaEvent[]) => { events = list; },
    breakOpen: (broken: boolean) => { openFails = broken; },
    heldCount: () => held.length,
    release: (reply: Reply) => { held.shift()?.(reply); },
    leave: () => { void unmount(view); flushSync(); },
    enter: () => { view = mount(PluginsView, { target }); flushSync(); },
  },
});
