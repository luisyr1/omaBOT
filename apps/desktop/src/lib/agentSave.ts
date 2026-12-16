// Dónde se cuenta que falló un guardado de AgentEditor.svelte.
//
// Guardar un agente son varios pasos (su configuración, sus ficheros, las rondas…), así que un
// fallo puede dejar una parte guardada. Con el editor abierto, el error sale en él; si ya se
// cerró, en un aviso que se ve en cualquier pantalla, sin volver a abrir nada. Ese aviso es
// texto fijo con el nombre del agente: el error puede llevar rutas o valores de su ficha.

import type { Bot } from './types';

export interface SaveFailure {
  /** ¿Se cerró el editor antes de terminar? */
  gone: boolean;
  /** ¿Se estaba creando el agente? */
  creating: boolean;
  name: string;
  err: unknown;
}

export function reportSaveFailure(f: SaveFailure, show: { editor(text: string): void; anywhere(text: string): void }) {
  if (!f.gone) {
    show.editor(String(f.err));
  } else if (f.creating) {
    show.anywhere(
      `No se terminó de crear a «${f.name}». Puede que ya esté en el equipo: compruébalo antes de repetirlo.`,
    );
  } else {
    show.anywhere(
      `No se terminó de guardar a «${f.name}». Puede que una parte sí se haya guardado: revisa su ficha.`,
    );
  }
}

// Retirar un agente. El daemon puede retirarlo y perderse la respuesta, así que un error no prueba
// que siga en el equipo: decide una lectura nueva de la lista.

/** Retirado (con `bots`, la lista leída si el acuse no llegó) o no se sabe que lo esté. */
export type Removal = { kind: 'removed'; bots?: Bot[] } | { kind: 'failed'; err: unknown };

export async function removeAgent(
  id: string,
  daemon: { remove(): Promise<unknown>; connected(): boolean; listBots(): Promise<Bot[]> },
): Promise<Removal> {
  try {
    await daemon.remove();
    return { kind: 'removed' };
  } catch (err) {
    const bots = daemon.connected() ? await daemon.listBots().catch(() => undefined) : undefined;
    return bots && !bots.some((b) => b.id === id) ? { kind: 'removed', bots } : { kind: 'failed', err };
  }
}

/** La lista de la app sin el agente retirado y con el principal que diga la lista leída. */
export function teamWithout(id: string, bots: readonly Bot[], fresh: readonly Bot[]): Bot[] {
  const front = new Map(fresh.map((b) => [b.id, !!b.is_front]));
  return bots
    .filter((b) => b.id !== id)
    .map((b) => ((front.get(b.id) ?? !!b.is_front) === !!b.is_front ? b : { ...b, is_front: !b.is_front }));
}

/** Retirar al principal exige que otro agente que siga en el equipo ocupe su puesto. */
export function missingSuccessor(wasFront: boolean, successor: string, others: readonly Bot[]) {
  return wasFront && !others.some((b) => b.id === successor);
}

export function reportRemovalFailure(
  f: { gone: boolean; connected: boolean; name: string; err: unknown },
  show: { editor(text: string): void; anywhere(text: string): void },
) {
  if (f.gone) {
    show.anywhere(
      `No se pudo confirmar la retirada de «${f.name}». Comprueba si sigue en el equipo antes de repetirla.`,
    );
  } else if (!f.connected) {
    show.editor(
      `Se cortó la conexión antes de confirmar la retirada de «${f.name}». Al reconectar, esta ficha se cerrará si ya se retiró; si sigue abierta, vuelve a intentarlo.`,
    );
  } else {
    show.editor(`No se pudo retirar a «${f.name}». Vuelve a intentarlo. Motivo: ${f.err}`);
  }
}
