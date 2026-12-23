// La Bóveda real con un puente falso y datos inventados. No hay gestor, daemon ni red.
import { flushSync, mount, unmount } from 'svelte';
import './skin-param';
import '../../src/lib/settings.css';
import VaultView from '../../src/lib/VaultView.svelte';
import { passwordManager, type ManagerChoice, type ManagerLink } from '../../src/lib/password-manager';
import { store } from '../../src/lib/store.svelte';
import { setTransport } from '../../src/lib/transport';

type Reply = Record<string, unknown> & { state: string };
type Script = Reply | 'hold' | { fail: string };

const params = new URLSearchParams(location.search);
const id = (seed: string) => seed.repeat(26).slice(0, 26);
let count = 0;
const item = (title: string, over: Partial<ManagerChoice> = {}): ManagerChoice => ({
  choice: `c${++count}`, account_id: id('a'), user_id: null, vault_id: id('b'), item_id: id(`i${count}`), title, ...over,
});
const portal = (): ManagerChoice => item('Portal de clientes', { item_id: id('portal') });

// Como el daemon: una entrada se vincula una sola vez por sitio, y repetirla devuelve la que había.
const keyOf = (entry: ManagerChoice, web: string) => [entry.account_id, entry.user_id, entry.vault_id, entry.item_id, web].join();
interface Row { key: string; link: ManagerLink }
let rows: Row[] = params.has('links') ? [
  { key: keyOf(portal(), 'tienda.example'), link: { id: 'L1', site: 'tienda.example', alias: 'Compras', created_at_ms: 1 } },
  { key: 'otra', link: { id: 'L2', site: 'xn--caera-pta.example', alias: 'Fontanería', created_at_ms: 2 } },
] : [];
let made = 0;
function insert(entry: ManagerChoice, web: string, alias: string, at = Date.now()): ManagerLink {
  const key = keyOf(entry, web);
  const old = rows.find((row) => row.key === key);
  if (old) return old.link;
  const link = { id: `N${++made}`, site: web, alias, created_at_ms: at };
  rows = [...rows, { key, link }];
  return link;
}

const calls: Record<string, unknown>[] = [];
const next: Record<string, Script[]> = {};
let site = '';
/** La selección vale para un solo intento, y se pierde al cancelar o al caducar. */
let selection: { site: string; items: ManagerChoice[]; expired?: boolean } | undefined;
let held: { finish: () => Reply; resolve: (reply: Reply) => void; reject: (reason: string) => void } | undefined;
const heldLists: (() => void)[] = [];
/** Qué pasó con un vínculo parado al cancelarlo: `written`, ya se escribió. `lost`, no llega respuesta. */
let late: { written?: boolean; lost?: boolean } = {};

const validAlias = (alias: string) => alias.trim() !== '' && new TextEncoder().encode(alias).length <= 160
  && !/[\p{Cc}\p{Cf}]/u.test(alias) && !alias.toLowerCase().includes('op://');

/** Consume la selección al empezar, como el daemon, y devuelve cómo acabaría. */
function linking(req: any): () => Reply {
  const prior = selection;
  selection = undefined;
  const entry = prior?.items.find((other) => other.choice === req.choice);
  if (!prior || prior.expired || !entry || !validAlias(req.alias)) return () => ({ state: 'invalid_selection' });
  return () => ({ state: 'linked', created: !rows.some((row) => row.key === keyOf(entry, prior.site)), link: insert(entry, prior.site, req.alias.trim()) });
}

function usual(req: any): Reply {
  if (req.type === 'manager_list') return { state: 'links', links: rows.map((row) => row.link) };
  if (req.type === 'manager_select') return { state: 'choices', items: [portal()], skipped: 0 };
  if (req.type === 'manager_unlink') {
    const had = rows.some((row) => row.link.id === req.id);
    rows = rows.filter((row) => row.link.id !== req.id);
    return { state: had ? 'unlinked' : 'not_found' };
  }
  return { state: 'cancelled' };
}

/** Un listado contestado deja sus entradas disponibles para vincular. */
function answered(reply: Reply): Reply {
  if (reply.state === 'choices') selection = { site, items: reply.items as ManagerChoice[] };
  return structuredClone(reply);
}

async function ask(req: any): Promise<Reply> {
  calls.push(req);
  if (req.type === 'manager_cancel') {
    selection = undefined;
    const waiting = held;
    held = undefined;
    const reply = late.written ? waiting?.finish() : undefined;
    if (late.lost) waiting?.reject('unknown'); else waiting?.resolve(reply ?? { state: 'cancelled' });
    return { state: 'cancelled' };
  }
  if (req.type === 'manager_select') { site = req.site; selection = undefined; }
  const script = next[req.type]?.shift();
  const finish = req.type === 'manager_link' ? linking(req) : () => usual(req);
  if (script === 'hold' && req.type === 'manager_list') {
    // Lo leído es de ahora aunque se entregue después.
    const old = structuredClone(usual(req));
    await new Promise<void>((resolve) => heldLists.push(resolve));
    return old;
  }
  if (script === 'hold') return answered(await new Promise<Reply>((resolve, reject) => { held = { finish, resolve, reject }; }));
  if (script && 'fail' in script) throw (script as { fail: string }).fail;
  // El de verdad repite el listado antes de escribir: nunca es en el mismo instante.
  if (req.type === 'manager_link') await new Promise((resolve) => setTimeout(resolve, 5));
  return answered(script ?? finish());
}

setTransport({
  listen: async () => () => {},
  invoke: async (cmd, args) => (cmd === 'password_manager' ? ask((args as any)?.req) : { type: 'vault', entries: [] }) as never,
});

const host = params.get('host');
if (host) passwordManager.host = () => host as 'mac' | 'web';
const connection = (state: 'connected' | 'disconnected', capable = true) => {
  store.connection = { state, socket: 'prueba', capabilities: capable ? ['password_manager_links_v1'] : [] };
};
connection('connected', !params.has('old'));

const target = document.getElementById('app')!;
target.className = 'pane';
target.style.cssText = 'height:100vh;display:grid;overflow:hidden';
let view = mount(VaultView, { target });

Object.assign(window, {
  __vault: {
    calls, item, id, connection, ask,
    script: (type: string, ...replies: Script[]) => { next[type] = replies; },
    release: (reply: Reply) => { held?.resolve(reply); held = undefined; },
    releaseLists: () => { for (const release of heldLists.splice(0)) release(); },
    late: (how: typeof late = {}) => { late = how; },
    expire: () => { if (selection) selection.expired = true; },
    /** La misma entrada, vinculada desde otra conexión. */
    elsewhere: (web: string, alias: string, at?: number) => insert(portal(), web, alias, at),
    links: () => rows.map((row) => row.link),
    leave: () => { void unmount(view); flushSync(); },
    enter: () => { view = mount(VaultView, { target }); flushSync(); },
  },
});
