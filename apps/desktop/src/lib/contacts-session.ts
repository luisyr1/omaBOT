// Revisiones de contactos a medias (#916). Son datos personales: solo viven en memoria, cada una con su
// canal, y se van al descartarla, al cerrarla o con la aplicación. Nunca al disco ni al almacenamiento local.
import { exportFileName, type ContactsCsvReview } from './contacts-review.ts';
import { evaluate, exportCsv, readTable, type Corrections } from './contacts-corrections.ts';

export interface ContactsSession {
  csv: string;
  source: string;
  review: ContactsCsvReview;
  corrections: Corrections;
  /** Lo que había corregido al exportar por última vez. */
  exported: Corrections;
}

const sessions = new Map<string, ContactsSession>();
const watchers = new Set<() => void>();

export const contactsSession = (channelId: string): ContactsSession | undefined => sessions.get(channelId);
/** ¿Hay correcciones que no están en ningún archivo exportado? */
export const unexported = ({ corrections, exported }: Pick<ContactsSession, 'corrections' | 'exported'>): boolean =>
  corrections !== exported && corrections.size > 0;
/** Canales con correcciones que se perderían al cerrar la aplicación. */
export const pendingContacts = (): string[] => [...sessions].filter(([, session]) => unexported(session)).map(([channel]) => channel);

/** Canales con una revisión en memoria. */
export const contactsLeft = (): string[] => [...sessions.keys()];

/** Prepara la descarga de un CSV. No se envía a ningún sitio. */
export function saveCsv(name: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/csv;charset=utf-8' }));
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = name;
  anchor.click();
  URL.revokeObjectURL(url);
}
/** Descarga la revisión completa de un canal que ya no se puede abrir. Devuelve el nombre del archivo. */
export function exportContacts(channelId: string): string | undefined {
  const session = sessions.get(channelId);
  const table = session && readTable(session.csv, session.review);
  if (!table) return undefined;
  const name = exportFileName(session.source, 'revision');
  saveCsv(name, exportCsv(table, evaluate(table, session.review, session.corrections), 'review'));
  keepContacts(channelId, { ...session, exported: session.corrections });
  return name;
}

const warn = (event: BeforeUnloadEvent) => event.preventDefault();

/** Conserva la revisión de un canal mientras se mira otra cosa; sin ella, la olvida. */
export function keepContacts(channelId: string, session?: ContactsSession): void {
  if (session?.corrections.size) sessions.set(channelId, session);
  else if (!sessions.delete(channelId)) return;
  if (typeof window !== 'undefined') {
    if (pendingContacts().length) window.addEventListener('beforeunload', warn);
    else window.removeEventListener('beforeunload', warn);
  }
  for (const watcher of watchers) watcher();
}
export function watchContacts(run: () => void): () => void {
  watchers.add(run);
  run();
  return () => { watchers.delete(run); };
}
