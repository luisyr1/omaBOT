import { translate, type Language } from './i18n-core.ts';
import type { AttentionItem, Bot, Channel, Dispatch, Suggestion, TimelineEntry, UsageRecord } from './types';

export type PanelTab = 'bot' | 'attention';

export function tabFromKey(tab: PanelTab, key: string): PanelTab | undefined {
  if (key === 'Home') return 'bot';
  if (key === 'End') return 'attention';
  if (key === 'ArrowLeft' || key === 'ArrowRight') return tab === 'bot' ? 'attention' : 'bot';
}
export function panelScope(open: boolean, channel: Channel | undefined, bot: Bot | undefined) {
  if (!open || !channel || !bot) return null;
  if (channel.bot_id ? channel.bot_id !== bot.id : channel.members?.length && !channel.members.includes(bot.id)) return null;
  return { bot, channel, key: `${channel.id}:${bot.id}` };
}

export function panelUsage(data: UsageRecord | null | undefined, bot: string, channel: string) {
  return data?.bot_id === bot && data.channel_id === channel ? data : null;
}

export function botSuggestions(items: Suggestion[], bot: string) {
  return items.filter((item) => item.state === 'pending' && (item.target_bot_id ?? item.bot_id) === bot);
}

/**
 * La petición por la que el encargo `taskId` de `botId` espera a la persona: su primera pregunta
 * o aprobación sin responder que el daemon ha vinculado a ese encargo (`task_id`, solo con un
 * vínculo comprobado con el intento de su turno). Sin vínculo no se atribuye por coincidir el
 * bot: puede ser de otro chat u otra tarea. Tampoco cuentan lo ya respondido desde aquí
 * (`answered`), lo vencido (`now`) ni lo anterior a ese intento (`started_at_ms`): al volver a
 * encargar la tarea, una bandeja aún sin poner al día puede traer el vínculo del intento anterior.
 */
export function askingKey(
  items: readonly AttentionItem[],
  work: Pick<Dispatch, 'bot_id' | 'task_id' | 'started_at_ms'>,
  answered: ReadonlySet<string> = new Set(),
  now = Date.now(),
): string | undefined {
  return items.find((item) => item.bot_id === work.bot_id && item.task_id === work.task_id && !answered.has(item.key)
    && (item.kind === 'question' || item.kind === 'approval')
    && item.created_at_ms >= work.started_at_ms
    && (item.expires_at_ms == null || item.expires_at_ms > now))?.key;
}

export type PanelMilestone = { id: number; ts_ms: number; turn: string; kind: 'start' | 'end' | 'error' | 'cancelled' };

/**
 * Una línea de «Ahora mismo» (#760): el turno en curso, los terminados juntos (cuántos y la hora
 * del último), y cada error o cancelación aparte. Así no se repiten «Empieza» y «Termina» por turno.
 */
export type PanelTurnLine = { id: number; ts_ms: number; kind: 'open' | 'done' | 'error' | 'cancelled'; count: number };

export function panelTurnLines(milestones: readonly PanelMilestone[]): PanelTurnLine[] {
  const lines: PanelTurnLine[] = [];
  const open = new Map<string, PanelTurnLine>();
  let done: PanelTurnLine | undefined;
  for (const m of milestones) {
    if (m.kind === 'start') {
      const line: PanelTurnLine = { id: m.id, ts_ms: m.ts_ms, kind: 'open', count: 1 };
      open.set(m.turn, line);
      lines.push(line);
    } else if (m.kind === 'end') {
      const started = open.get(m.turn);
      if (started) {
        open.delete(m.turn);
        lines.splice(lines.indexOf(started), 1);
      }
      if (done) {
        done.count += 1;
        done.ts_ms = m.ts_ms;
      } else {
        done = { id: m.id, ts_ms: m.ts_ms, kind: 'done', count: 1 };
        lines.push(done);
      }
    } else {
      lines.push({ id: m.id, ts_ms: m.ts_ms, kind: m.kind, count: 1 });
    }
  }
  return lines.sort((a, b) => a.ts_ms - b.ts_ms || a.id - b.id);
}

/** Texto de una línea de turnos, antes de la hora, y lo que va delante de la hora. */
export function turnLineLabel(line: PanelTurnLine, language: Language = 'es'): { text: string; at: string } {
  if (line.kind === 'open') return { text: translate('activity.open', language), at: translate('activity.since', language) };
  if (line.kind === 'error') return { text: translate('activity.turnError', language), at: '' };
  if (line.kind === 'cancelled') return { text: translate('activity.cancelled', language), at: '' };
  return line.count === 1
    ? { text: translate('activity.done', language), at: '' }
    : { text: translate('activity.several', language, { count: line.count }), at: translate('activity.last', language) };
}

/**
 * Hitos del bot en este canal para «Ahora mismo»: inicio y fin de cada turno, errores y
 * cancelaciones. Los mensajes ya están en el chat y no se repiten; tampoco las herramientas. Solo
 * cuentan los turnos con un mensaje en este canal: lo de otros canales no sale.
 */
export function panelMilestones(entries: TimelineEntry[], channel: string, limit = 4): PanelMilestone[] {
  const turns = new Set(entries.flatMap((entry) =>
    entry.kind === 'message' && entry.channel_id === channel && entry.turn_id ? [entry.turn_id] : [],
  ));
  const out: PanelMilestone[] = [];
  const open = new Set<string>();
  for (const entry of entries) {
    if (!entry.turn_id || !turns.has(entry.turn_id)) continue;
    const at = { id: entry.id, ts_ms: entry.ts_ms, turn: entry.turn_id };
    if (entry.kind === 'state' && entry.state !== 'idle' && !open.has(entry.turn_id)) {
      open.add(entry.turn_id);
      out.push({ ...at, kind: 'start' });
    } else if (entry.kind === 'state' && entry.state === 'idle' && open.delete(entry.turn_id)) {
      out.push({ ...at, kind: 'end' });
    } else if (entry.kind === 'error' || entry.kind === 'cancelled') {
      out.push({ ...at, kind: entry.kind });
    }
  }
  return out.slice(-limit);
}

/** Lo que queda por hacer en un encargo visto desde el panel: quién lo tiene y qué falta. */
export interface PanelDelegation {
  taskId: string;
  botId: string;
  title: string;
  need: 'working' | 'answer' | 'decision' | 'result';
  /** Con `need: 'answer'`, la clave de la petición pendiente en «Te necesita». */
  attentionKey?: string;
  /** Con `need: 'answer'`, el intento presentado: el salto solo vale mientras siga siendo ese. */
  dispatchId?: string;
}

/**
 * Encargos de «Ahora mismo»: solo los que ya enseña la tarjeta de este chat (`shown`, filtrados
 * con la misma regla que el chat), con su último intento conocido (`workOf`, que junta lecturas
 * y eventos). Ese último intento también tiene que ser de este chat (`inChat`, la misma regla):
 * si la tarea se volvió a encargar a otro bot, su intento no sale en un directo ajeno y la tarea
 * se omite. Salen los que siguen en marcha, los que esperan una decisión y los terminados con
 * el informe sin ver; lo ya visto o cerrado no se repite. Los más recientes primero. Si hay una
 * pregunta pendiente vinculada a ese encargo (`asking`, con su clave), el encargo espera tu
 * respuesta.
 */
export function panelDelegations(
  shown: readonly Dispatch[],
  workOf: (taskId: string) => Dispatch | undefined,
  titleOf: (taskId: string) => string | undefined,
  seen: (dispatchId: string) => boolean,
  inChat: (dispatch: Dispatch) => boolean,
  limit = 3,
  asking: (work: Dispatch) => string | undefined = () => undefined,
): PanelDelegation[] {
  const tasks = [...new Set(shown.filter((d) => d.kind !== 'review').map((d) => d.task_id))];
  const items: { at: number; item: PanelDelegation }[] = [];
  for (const taskId of tasks) {
    const work = workOf(taskId);
    if (!work || !inChat(work)) continue;
    const attentionKey = work.state === 'running' ? asking(work) : undefined;
    const need = attentionKey ? 'answer'
      : work.state === 'running' ? 'working'
      : work.state === 'blocked' ? 'decision'
      : work.state === 'done' && !seen(work.id) ? 'result'
      : null;
    if (!need) continue;
    const item: PanelDelegation = { taskId, botId: work.bot_id, title: titleOf(taskId) ?? 'una tarea', need };
    if (attentionKey) {
      item.attentionKey = attentionKey;
      item.dispatchId = work.id;
    }
    items.push({ at: work.ended_at_ms ?? work.started_at_ms, item });
  }
  return items.sort((a, b) => b.at - a.at).slice(0, limit).map(({ item }) => item);
}
