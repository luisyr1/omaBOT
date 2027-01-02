// Cómo está el modo Autónomo de cada bot (#1765), compartido por la ficha y el chat: lo que cambia una
// vista lo ve la otra al momento. Se guarda lo último que se supo y aparte si sigue siendo seguro: sin
// conexión, o si una consulta falla, no se da por apagado.
import { autonomy } from './autonomy';
import { reconcileLatePasses } from './autonomy-passes';
import { store } from './store.svelte';

export interface Known {
  /** Lo último que dijo el daemon; `null` si no ha dicho nada o puede haberse encendido sin saberlo. */
  seen: { state: 'off'; pass?: string } | { state: 'on'; until_ms: number } | { state: 'missing' } | null;
  sure: boolean;
  /** Ya ha terminado alguna consulta, bien o mal: antes no se pinta nada. */
  asked: boolean;
  doing: 'on' | 'off' | null;
  problem: string;
}

const known: Record<string, Known> = $state({});
/** Sube con cada cambio o desconexión: una respuesta de antes ya no cuenta. */
const generation: Record<string, number> = {};
const newer = (botId: string) => (generation[botId] = (generation[botId] ?? 0) + 1);

/** El pase del último «encender» de cada bot, y los de aquellos que no se sabe cómo acabaron: pueden
    llegar o confirmarse más tarde. El daemon cambia de pase al encender y al apagar, así que un
    «apagado» con otro pase ya es definitivo. */
const asking: Record<string, string | undefined> = {};
const late: Record<string, Set<string | undefined>> = {};
const lateOf = (botId: string) => (late[botId] ??= new Set());

const NOTHING: Known = { seen: null, sure: false, asked: false, doing: null, problem: '' };
export const knownOf = (botId: string): Known => known[botId] ?? NOTHING;

function entry(botId: string): Known {
  return (known[botId] ??= { ...NOTHING });
}

export async function look(botId: string): Promise<void> {
  if (!store.connected || entry(botId).doing) return;
  const mine = newer(botId);
  const reply = await autonomy.get(botId);
  if (generation[botId] !== mine) return;
  const now = entry(botId);
  now.asked = true;
  reconcileLatePasses(lateOf(botId), reply);
  if (reply.state === 'off' && lateOf(botId).has(reply.pass)) {
    // Está apagado, pero la ventana de la contraseña puede seguir abierta.
    now.seen = null;
    now.sure = false;
  } else if (reply.state === 'missing' && lateOf(botId).size) {
    // Que el daemon no ofrezca el modo ahora no resuelve una petición anterior.
    now.seen = null;
    now.sure = false;
  } else if (reply.state === 'on' || reply.state === 'off' || reply.state === 'missing') {
    now.seen = reply;
    now.sure = true;
  } else now.sure = false;
}

export async function change(botId: string, on: boolean): Promise<void> {
  const now = entry(botId);
  if (now.doing) return;
  const mine = newer(botId);
  // El de lo que se estaba viendo al pulsar: si alguien lo apaga después, el daemon no lo atiende.
  const pass = now.seen?.state === 'off' ? now.seen.pass : undefined;
  now.doing = on ? 'on' : 'off';
  now.problem = '';
  if (on) asking[botId] = pass;
  const reply = on ? await autonomy.on(botId, pass) : await autonomy.off(botId);
  // Sin una respuesta clara, no se sabe si sigue de camino o esperando la contraseña.
  if (on && reply.state === 'unknown') lateOf(botId).add(pass);
  else if (on) lateOf(botId).delete(pass);
  // Si se cortó la conexión mientras tanto, lo que diga ya puede no ser verdad.
  if (generation[botId] !== mine) {
    await look(botId);
    return;
  }
  now.doing = null;
  now.asked = true;
  if (reply.state === 'on' || reply.state === 'off') {
    newer(botId);
    now.seen = reply;
    now.sure = true;
    return;
  }
  if (reply.state === 'refused') now.problem = reply.message;
  else {
    now.sure = false;
    // Puede haberse encendido: el «apagado» de antes ya no sirve.
    if (on) now.seen = null;
    now.problem = on ? 'No se sabe si ha llegado a encenderse.'
      : 'No se ha podido confirmar que esté apagado. Inténtalo otra vez o para al bot.';
  }
  await look(botId);
}

/** Sin conexión no se sabe nada nuevo de nadie. Lo que estuviera pedido ya no se espera: se puede apagar. */
export function disconnected(): void {
  for (const botId of Object.keys(known)) {
    const now = known[botId];
    if (now.doing === 'on') {
      lateOf(botId).add(asking[botId]);
      now.seen = null;
    }
    now.doing = null;
    now.sure = false;
    newer(botId);
  }
}
