// Tarjeta «PR listo» de la bandeja (#537): casillas de estado, resumen plegable y chapas de la
// fila compacta. Sin Svelte, para probarla con node. Lo que no se sabe dice «sin datos»: nunca
// se inventa (ni trabajos de CI, ni quién revisó, ni si va por detrás de la base).

import type { DiffFile, MergeJobs, MergeReadiness, MergeReview, TaskDiff } from './types';

/** Verde = bien, ámbar = atención, rojo = bloquea, gris = sin datos. */
export type BoxTone = 'ok' | 'warn' | 'bad' | 'none';

/** Cada tono lleva un icono de forma distinta (no solo color) y un texto para lector. */
export const TONE_ICON: Record<BoxTone, 'check' | 'clock' | 'cross' | 'dash'> = {
  ok: 'check',
  warn: 'clock',
  bad: 'cross',
  none: 'dash',
};
export const TONE_LABEL: Record<BoxTone, string> = {
  ok: 'Bien',
  warn: 'Atención',
  bad: 'Bloquea',
  none: 'Sin datos',
};

export interface StatusBox {
  id: 'ci' | 'review' | 'conflicts' | 'limits';
  tone: BoxTone;
  title: string;
  sub: string;
  more?: string[];
  moreLabel?: string;
}

const NO_DATA = 'sin datos';

/** Los nombres vienen de la forja: texto plano y corto. */
const clip = (text: string, max = 40): string => {
  const chars = [...text];
  return chars.length > max ? `${chars.slice(0, max).join('')}…` : text;
};

/** «2 de 3 en verde, 1 en curso»; `fallback` si la forja no detalla los trabajos. */
function jobsText(jobs: MergeJobs | undefined, fallback: string): string {
  if (!jobs) return fallback;
  if (!jobs.total) return 'ningún trabajo ha corrido';
  const unknown = jobs.total - jobs.success - jobs.pending - jobs.failure;
  const parts = [`${jobs.success} de ${jobs.total} en verde`];
  if (jobs.failure) parts.push(`${jobs.failure} en rojo`);
  if (jobs.pending) parts.push(`${jobs.pending} en curso`);
  if (unknown > 0) parts.push(`${unknown} ${NO_DATA}`);
  return parts.join(', ');
}

/** Los nombres de CI vienen de la forja: elimina controles y limita cada nombre. */
function safeCheckName(name: string): string {
  const clean = [...name]
    .filter((c) => !/[\u0000-\u001f\u007f-\u009f\u061c\u200b-\u200f\u202a-\u202e\u2060\u2066-\u2069\ufeff]/u.test(c))
    .join('')
    .trim();
  const chars = [...clean];
  return chars.length > 80 ? `${chars.slice(0, 80).join('')}…` : clean || 'sin nombre';
}

function ciBox(r: MergeReadiness | null): StatusBox {
  const box = (tone: BoxTone, title: string, sub: string, more?: string[], moreLabel?: string): StatusBox => ({ id: 'ci', tone, title, sub, more, moreLabel });
  const ciDetail = (jobs: MergeJobs | undefined, fallback: string): Pick<StatusBox, 'sub' | 'more' | 'moreLabel'> => {
    const sub = jobsText(jobs, fallback);
    if (!jobs) return { sub };
    if (jobs.skipped_names == null) return { sub: `${sub} · omitidos: sin datos` };
    if (!jobs.skipped_names.length) {
      return jobs.skipped_names_truncated === false
        ? { sub: `${sub} · ninguno omitido` }
        : { sub: `${sub} · omitidos: sin datos` };
    }
    const names = [...new Set(jobs.skipped_names.map(safeCheckName))];
    const visible = names.slice(0, 3);
    const rest = names.slice(3);
    const listNote = jobs.skipped_names_truncated === true
      ? ' · lista parcial'
      : jobs.skipped_names_truncated == null
        ? ' · completitud sin datos'
        : '';
    return {
      sub: `${sub} · omitidos: ${visible.join(', ')}${rest.length ? ` y ${rest.length} más` : ''}${listNote}`,
      more: rest.length ? rest : undefined,
      moreLabel: rest.length
        ? rest.length === 1
          ? jobs.skipped_names_truncated === false ? 'Ver 1 nombre restante' : 'Ver 1 nombre disponible'
          : jobs.skipped_names_truncated === false ? `Ver los ${rest.length} nombres restantes` : `Ver los ${rest.length} nombres disponibles`
        : undefined,
    };
  };
  switch (r?.ci) {
    case 'success': {
      const detail = ciDetail(r.jobs, 'trabajos: sin datos');
      return box('ok', 'Comprobaciones en verde', detail.sub, detail.more, detail.moreLabel);
    }
    case 'pending': {
      const detail = ciDetail(r.jobs, 'aún no ha terminado');
      return box('warn', 'Comprobaciones en curso', detail.sub, detail.more, detail.moreLabel);
    }
    case 'failure': {
      const detail = ciDetail(r.jobs, 'alguna comprobación ha fallado');
      return box('bad', 'Comprobaciones en rojo', detail.sub, detail.more, detail.moreLabel);
    }
    case 'no_checks':
      {
        const detail = r ? ciDetail(r.jobs, 'el servidor no tiene comprobaciones para esta versión') : undefined;
        return box('warn', 'Sin comprobaciones', detail?.sub ?? 'el servidor no tiene comprobaciones para esta versión', detail?.more, detail?.moreLabel);
      }
    default: {
      const detail = r ? ciDetail(r.jobs, 'sin datos') : undefined;
      return box('none', 'Comprobaciones', detail?.sub ?? NO_DATA, detail?.more, detail?.moreLabel);
    }
  }
}

const VERDICT: Record<MergeReview['action'], string> = {
  approve: 'aprueba',
  request_changes: 'pide cambios',
  comment: 'comenta',
};

/** «ana: aprueba · abc1234, esta versión». */
function reviewText(v: MergeReview): string {
  const who = v.author ? clip(v.author) : 'revisor sin datos';
  const what = `${who}: ${VERDICT[v.action] ?? NO_DATA}`;
  if (v.current === undefined) return `${what} · versión: ${NO_DATA}`;
  const sha = v.head_sha ? `${v.head_sha.slice(0, 7)}, ` : '';
  return `${what} · ${sha}${v.current ? 'esta versión' : 'una versión anterior'}`;
}

function reviewBox(r: MergeReadiness | null): StatusBox {
  const box = (tone: BoxTone, title: string, sub: string): StatusBox => ({ id: 'review', tone, title, sub });
  if (!r) return box('none', 'Revisión', NO_DATA);
  const v = r.review;
  if (r.changes_requested || (v?.action === 'request_changes' && v.current !== false)) {
    return box('bad', 'Cambios pedidos', v ? reviewText(v) : 'hay una revisión que pide cambios');
  }
  if (!v) {
    return r.review_count === 0
      ? box('warn', 'Sin revisión', 'nadie lo ha revisado')
      : // Solo se sabe que no hay cambios pedidos: ni quién revisó ni qué versión.
        box('none', 'Revisión', 'sin cambios pedidos; revisor y versión: sin datos');
  }
  if (v.current === undefined) return box('none', 'Revisión', reviewText(v));
  // Una revisión antigua no cuenta como de esta versión.
  if (!v.current) return box('warn', 'Versión sin revisar', reviewText(v));
  // El verde («Revisión ✓») es solo para una aprobación de esta cabecera: un comentario no lo es.
  return v.action === 'approve' ? box('ok', 'Revisión aprobada', reviewText(v)) : box('warn', 'Solo comentarios', reviewText(v));
}

/** Si la rama va al día con su base. Solo informa: ir por detrás no bloquea. */
function behindText(r: MergeReadiness): string {
  const base = clip(r.base);
  if (r.behind === undefined) return `al día con ${base}: ${NO_DATA}`;
  if (!r.behind) return `al día con ${base}`;
  if (!r.behind_by) return `por detrás de ${base}`;
  return `${r.behind_by} ${r.behind_by === 1 ? 'commit' : 'commits'} por detrás de ${base}`;
}

function conflictsBox(r: MergeReadiness | null): StatusBox {
  if (!r) return { id: 'conflicts', tone: 'none', title: 'Conflictos', sub: NO_DATA };
  if (r.conflicts) return { id: 'conflicts', tone: 'bad', title: 'Con conflictos', sub: `con ${clip(r.base)}` };
  // Que no consten no es que no los haya: la forja aún no lo sabe, o el daemon es anterior.
  if (!r.conflicts_known) {
    return { id: 'conflicts', tone: 'none', title: 'Conflictos', sub: r.behind === undefined ? NO_DATA : `${NO_DATA}; ${behindText(r)}` };
  }
  return { id: 'conflicts', tone: 'ok', title: 'Sin conflictos', sub: behindText(r) };
}

function limitsBox(r: MergeReadiness | null): StatusBox {
  const n = r?.limitations;
  // Sin apartado en el PR, o vacío, no se sabe si las hay: no se dice que no tenga.
  if (n === undefined) return { id: 'limits', tone: 'none', title: 'Limitaciones', sub: NO_DATA };
  if (n === 0) return { id: 'limits', tone: 'ok', title: 'Sin limitaciones', sub: 'según el PR' };
  return {
    id: 'limits',
    tone: 'warn',
    title: n === 1 ? '1 limitación' : `${n} limitaciones`,
    sub: n === 1 ? 'declarada en el PR' : 'declaradas en el PR',
  };
}

/** `merge_readiness` solo si es de la cabecera que se ve (`head`, la del aviso). La caché va por
 * tarea y puede guardar la de antes, o la respuesta llegar ya con otra: entonces `null` («sin
 * datos»). `undefined`, aún cargando. Sin cabecera en el aviso (daemon anterior) se ve la de la
 * propia respuesta. */
export function forHead(r: MergeReadiness | null | undefined, head: string | null | undefined): MergeReadiness | null | undefined {
  return r && head && r.head_sha !== head ? null : r;
}

/** Informe de pruebas únicamente cuando el informe y la lectura corresponden a la cabecera vista. */
export function testReportForHead(r: MergeReadiness | null | undefined, head: string | null | undefined) {
  const report = r?.test_report;
  if (!r || !head || r.head_sha !== head || !report || report.head_sha !== head) return null;
  return report;
}

/** Las cuatro casillas de la tarjeta, siempre las cuatro. `r`, ya pasado por `forHead`. */
export function statusBoxes(r: MergeReadiness | null): StatusBox[] {
  return [ciBox(r), reviewBox(r), conflictsBox(r), limitsBox(r)];
}

/** Chapas de la fila compacta: las casillas en corto. Lo que está bien va con ✓; lo demás,
 * con su título. */
export function compactChips(r: MergeReadiness | null): { text: string; tone: BoxTone }[] {
  const OK_TEXT: Record<StatusBox['id'], string> = {
    ci: 'Comprobaciones ✓',
    review: 'Revisión ✓',
    conflicts: 'Sin conflictos ✓',
    limits: 'Sin limitaciones ✓',
  };
  return statusBoxes(r).map((b) => ({
    text: b.tone === 'ok' ? OK_TEXT[b.id] : b.tone === 'none' ? `${b.title}: ${NO_DATA}` : b.title,
    tone: b.tone,
  }));
}

/** Un título: `## Algo` o una línea entera en negrita (`**Algo:**`). */
const HEADING = /^\s{0,3}(?:#{1,6}\s+(.+?)|\*\*(.+?)\*\*)\s*:?\s*$/;
const headingText = (line: string): string | null => {
  const m = HEADING.exec(line);
  return m ? (m[1] ?? m[2]).replace(/:$/, '').trim() : null;
};

function blocks(md: string): string[] {
  return md
    .replace(/\r\n/g, '\n')
    .trim()
    .split(/\n\s*\n/)
    .map((b) => b.trim())
    .filter(Boolean);
}

/** Resumen partido: el primer párrafo (sin el título que lo preceda) a la vista y el resto,
 * plegado. */
export function splitSummary(md: string | null | undefined): { lead: string; rest: string } {
  const all = blocks(md ?? '');
  const i = all.findIndex((b) => !(b.split('\n').length === 1 && headingText(b) !== null));
  if (i < 0) return { lead: '', rest: all.join('\n\n') };
  // Los títulos que preceden al primer párrafo («## Resumen») sobran una vez a la vista.
  return { lead: all[i], rest: all.slice(i + 1).join('\n\n') };
}

/** El bloque plegado («Qué cambia» y ficheros): si hay algo que plegar y el texto del botón. */
export function fold(rest: string, files: readonly unknown[] | null | undefined, open: boolean): { shown: boolean; label: string } | null {
  if (!rest.trim() && !files?.length) return null;
  return { shown: open, label: open ? 'Ver menos' : 'Ver qué cambia y ficheros' };
}

/** Los ficheros del diff del worktree, solo si son los del PR que se ve: misma cabecera, misma
 * rama base y nada sin confirmar. Si no, `null` («sin datos»); `undefined`, aún cargando. */
export function verifiedFiles(
  diff: TaskDiff | null | undefined,
  readiness: MergeReadiness | null | undefined,
  head: string | null | undefined,
): DiffFile[] | null | undefined {
  if (diff === null || readiness === null) return null;
  if (!diff || !readiness) return undefined;
  const sameBase = diff.base_ref.replace(/^origin\//, '') === readiness.base;
  return head && diff.head_sha === head && readiness.head_sha === head && sameBase && diff.uncommitted === 0 ? diff.files : null;
}

/** ¿Se puede «Hecho, quitar»? Solo si la clave lleva la cabecera: si no, un commit nuevo no lo
 * traería de vuelta y el daemon lo rechaza. */
export function canDismiss(item: { key: string; head_sha?: string | null }): boolean {
  return !!item.head_sha && item.key.startsWith('pr_ready:') && item.key.endsWith(`:${item.head_sha}`);
}

/** Lo que hace falta de la lista para recolocar el foco (el `<ul>`; en los tests, uno falso). */
export interface FocusList {
  contains(node: Node | null): boolean;
  querySelector(selector: string): { focus(): void } | null;
  focus(): void;
}

/** Tras repintar la lista, si el botón con el foco ya no está (la fila compacta pasa a ser
 * tarjeta, o el elemento se ha quitado), lo lleva a la tarjeta elegida o, si no la hay, a la
 * lista. Si el foco sigue dentro, no lo mueve. */
export function keepFocus(list: FocusList | null, index: number, active: Node | null): void {
  if (!list || (active && list.contains(active))) return;
  (list.querySelector(`[data-index="${index}"] [data-card]`) ?? list).focus();
}

/** «+A −B en N ficheros», o `null` sin diff. */
export function diffStat(files: readonly DiffFile[] | null | undefined): { additions: number; deletions: number; files: number } | null {
  if (!files) return null;
  return {
    additions: files.reduce((a, f) => a + f.additions, 0),
    deletions: files.reduce((a, f) => a + f.deletions, 0),
    files: files.length,
  };
}

/** «hace 5 min», «hace 2 h», «el 4 dic». */
export function ago(ms: number, now = Date.now()): string {
  const s = Math.max(0, (now - ms) / 1000);
  if (s < 60) return 'ahora';
  if (s < 3600) return `hace ${Math.round(s / 60)} min`;
  if (s < 86400) return `hace ${Math.round(s / 3600)} h`;
  return `el ${new Date(ms).toLocaleDateString('es-ES', { day: 'numeric', month: 'short' })}`;
}

/** «Posponer»: los pospuestos van al final de la bandeja, en su orden; nada desaparece. */
export function withPostponedLast<T extends { key: string }>(items: readonly T[], postponed: ReadonlySet<string>): T[] {
  return [...items.filter((i) => !postponed.has(i.key)), ...items.filter((i) => postponed.has(i.key))];
}
