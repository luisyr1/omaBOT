// Vincular entradas de 1Password (#1619): lo que no es pantalla. El puente (`manager.rs`) solo acepta
// cinco operaciones y devuelve estados cerrados. Títulos, cuentas y sitios son texto ajeno: viven en
// memoria mientras se ve la pantalla y no pasan por registros, almacenamiento, URL ni historial.
import { hasHidden } from './hidden-text.ts';
import { invoke, isWeb } from './transport.ts';

export const MANAGER_CAPABILITY = 'password_manager_links_v1';
/** El daemon da 120 s para confirmar. Se avisa antes de que rechace. */
export const CHOICE_MS = 110_000;
const ALIAS_BYTES = 160;

export interface ManagerChoice {
  choice: string;
  account_id: string;
  account_name?: string | null;
  user_id: string | null;
  vault_id: string;
  item_id: string;
  title: string;
}
export interface ManagerLink { id: string; site: string; alias: string; created_at_ms: number }
export type ManagerReply =
  | { state: 'choices'; items: ManagerChoice[]; skipped: number }
  | { state: 'linked'; created?: boolean; link: ManagerLink }
  | { state: 'links'; links: ManagerLink[] }
  | { state: 'unlinked' | 'cancelled' | 'locked' | 'ambiguous' | 'unavailable' | 'invalid_selection' | 'not_found' | 'revalidation_failed' | 'timeout' | 'save_failed' | 'write_unknown' };
type Failure = 'offline' | 'unsupported' | 'busy' | 'not_installed' | 'unknown';
export type Outcome = ManagerReply | { state: Failure };

const FAILURES: readonly unknown[] = ['offline', 'unsupported', 'busy', 'not_installed', 'unknown'];

/** Nunca lanza: un error desconocido se queda en «no se sabe», sin arrastrar su texto. */
async function send(req: Record<string, unknown>): Promise<Outcome> {
  try {
    return await invoke<ManagerReply>('password_manager', { req });
  } catch (error) {
    if (error === 'timeout') return { state: req.type === 'manager_select' ? 'offline' : 'unknown' };
    const state = FAILURES.includes(error) ? (error as Failure) : 'unknown';
    // Buscar nunca escribe, aunque se pierda la respuesta.
    return { state: req.type === 'manager_select' && state === 'unknown' ? 'unavailable' : state };
  }
}

/** Separable para probar la pantalla sin Tauri ni gestor. */
export const passwordManager = {
  host: (): 'linux' | 'mac' | 'web' => (isWeb() ? 'web' : /Mac/.test(globalThis.navigator?.userAgent ?? '') ? 'mac' : 'linux'),
  list: () => send({ type: 'manager_list' }),
  select: (site: string) => send({ type: 'manager_select', site }),
  link: (choice: string, alias: string) => send({ type: 'manager_link', choice, alias }),
  unlink: (id: string) => send({ type: 'manager_unlink', id }),
  cancel: () => send({ type: 'manager_cancel' }),
};

// ── La web ──

export interface Site {
  /** Como viaja y como la guarda omaBOT. */
  ascii: string;
  /** Como se lee, si es distinta. */
  unicode?: string;
}
export type SiteError = 'empty' | 'mail' | 'scheme' | 'port' | 'address' | 'hidden' | 'invalid';

export const SITE_ERRORS: Record<SiteError, string> = {
  empty: 'Escribe la web, por ejemplo ejemplo.com.',
  mail: 'Eso parece un correo o lleva un usuario delante. Escribe solo la web, por ejemplo ejemplo.com.',
  scheme: 'Solo valen direcciones de páginas web, de las que empiezan por https://.',
  port: 'Esa dirección lleva un puerto (los dos puntos y un número). Solo valen webs normales, sin él.',
  address: 'Eso es la dirección de un equipo, no una web con nombre. Escribe algo como ejemplo.com.',
  hidden: 'Esa dirección lleva caracteres que no se ven. Escríbela a mano.',
  invalid: 'Eso no parece una web. Escribe algo como ejemplo.com o pega su dirección.',
};

/** El sitio de lo que se haya escrito o pegado. Lo demás de la dirección se descarta aquí. */
export function readSite(input: string): Site | { error: SiteError } {
  const text = input.trim();
  if (!text) return { error: 'empty' };
  // Las letras parecidas de otro alfabeto se enseñan marcadas; lo que no se ve no se admite.
  if (hasHidden(text.replace(/[\p{L}\p{M}]/gu, 'a'))) return { error: 'hidden' };
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(text)?.[1].toLowerCase();
  if (scheme ? scheme !== 'https' && scheme !== 'http' : /^(mailto|javascript|data|file|op|about):/i.test(text)) {
    return { error: /^mailto:/i.test(text) ? 'mail' : 'scheme' };
  }
  let url: URL;
  try { url = new URL(scheme ? text : `https://${text}`); } catch { return { error: 'invalid' }; }
  if (url.username || url.password || /^[^/?#\\]*@/.test(text.replace(/^[a-z]+:\/\//i, ''))) return { error: 'mail' };
  if (url.port) return { error: 'port' };
  const ascii = url.hostname.replace(/\.$/, '');
  if (ascii.startsWith('[') || /^[\d.]+$/.test(ascii) || ascii === 'localhost') return { error: 'address' };
  // Lo mismo que exige el daemon.
  if (ascii.length > 253 || !ascii.includes('.') || !ascii.split('.').every((label) => /^(?!-)[a-z0-9-]{1,63}$/.test(label) && !label.endsWith('-'))) {
    return { error: 'invalid' };
  }
  return siteForms(ascii);
}

/** Las dos formas de un dominio internacional. Si la legible no vuelve a dar la misma, solo la original. */
export function siteForms(ascii: string): Site {
  if (!/(^|\.)xn--/.test(ascii)) return { ascii };
  try {
    const unicode = ascii.split('.').map((label) => (label.startsWith('xn--') ? decodeLabel(label.slice(4)) : label)).join('.');
    return new URL(`https://${unicode}`).hostname === ascii && unicode !== ascii ? { ascii, unicode } : { ascii };
  } catch { return { ascii }; }
}

/** Punycode a texto (RFC 3492). El navegador solo da el camino contrario. */
function decodeLabel(label: string): string {
  const cut = label.lastIndexOf('-');
  const out = cut > 0 ? [...label.slice(0, cut)].map((char) => char.charCodeAt(0)) : [];
  let [n, i, bias, at] = [128, 0, 72, cut > 0 ? cut + 1 : 0];
  while (at < label.length) {
    const from = i;
    for (let weight = 1, k = 36; ; k += 36) {
      const char = label.charCodeAt(at++);
      const digit = char >= 97 && char <= 122 ? char - 97 : char >= 48 && char <= 57 ? char - 22 : NaN;
      if (Number.isNaN(digit)) throw new RangeError('punycode');
      i += digit * weight;
      const limit = k <= bias ? 1 : k >= bias + 26 ? 26 : k - bias;
      if (digit < limit) break;
      weight *= 36 - limit;
    }
    const size = out.length + 1;
    let delta = Math.floor((i - from) / (from === 0 ? 700 : 2));
    delta += Math.floor(delta / size);
    let k = 0;
    for (; delta > 455; k += 36) delta = Math.floor(delta / 35);
    bias = k + Math.floor((36 * delta) / (delta + 38));
    n += Math.floor(i / size);
    i %= size;
    out.splice(i++, 0, n);
  }
  return String.fromCodePoint(...out);
}

/** 1Password compara el sitio exacto: con «www.» y sin él son dos webs distintas. */
export function otherSite(ascii: string): string {
  return ascii.startsWith('www.') && ascii.slice(4).includes('.') ? ascii.slice(4) : `www.${ascii}`;
}

// ── La entrada ──

export interface Entry extends ManagerChoice {
  /** Solo si otra de la misma cuenta se llama igual: con qué distinguirlas. */
  detail?: string;
}
export interface Account { key: string; name: string; entries: Entry[] }

const tail = (id: string) => `…${id.slice(-4)}`;

/** Por ID y en el orden del gestor. El ordinal distingue incluso nombres como «Cuenta 2». */
export function groupAccounts(items: readonly ManagerChoice[]): Account[] {
  const groups = new Map<string, ManagerChoice[]>();
  for (const item of items) {
    const key = `${item.account_id}:${item.user_id ?? ''}`;
    groups.set(key, [...(groups.get(key) ?? []), item]);
  }
  const names = [...groups.values()].map(([first]) => {
    const name = first.account_name?.trim();
    return name && !aliasError(name) && !/[@.:/\\]/.test(name) ? name : '';
  });
  return [...groups].map(([key, own], index) => {
    const label = names[index];
    const unique = label && names.indexOf(label) === names.lastIndexOf(label);
    const name = unique && groups.size === 1 ? label : `Cuenta ${index + 1}${unique ? ` · ${label}` : ''}`;
    return {
      key,
      name: `${name} (${tail(own[0].user_id ?? own[0].account_id)})`,
      entries: own.map((item) => (own.some((other) => other !== item && other.title.trim() === item.title.trim())
        ? { ...item, detail: `Caja fuerte ${tail(item.vault_id)}, entrada ${tail(item.item_id)}` } : item)),
    };
  });
}

/** La misma entrada en otro listado, donde su `choice` ya es otro. */
export const sameEntry = (a: ManagerChoice, b: ManagerChoice) =>
  a.account_id === b.account_id && a.user_id === b.user_id && a.vault_id === b.vault_id && a.item_id === b.item_id;

/** Un nombre de partida que no repita los que ya hay. */
export function suggestAlias(site: Site, links: readonly ManagerLink[]): string {
  const base = (site.unicode && !hasHidden(site.unicode) ? site.unicode : site.ascii).replace(/^www\./, '').slice(0, 60);
  const taken = new Set(links.map((link) => link.alias));
  let name = base;
  for (let i = 2; taken.has(name); i++) name = `${base} ${i}`;
  return name;
}

/** Por qué no vale un nombre, con las mismas reglas que el daemon. */
export function aliasError(alias: string): string | null {
  if (!alias.trim()) return 'Ponle un nombre para reconocerla.';
  if (new TextEncoder().encode(alias).length > ALIAS_BYTES) return 'Ese nombre es demasiado largo.';
  if (hasHidden(alias) || /\p{Cc}/u.test(alias)) return 'Ese nombre lleva caracteres que no se ven o que imitan a otros. Escríbelo a mano.';
  if (/op:\/\//i.test(alias)) return 'Pon un nombre tuyo, no una dirección de 1Password.';
  return null;
}

/** Con un daemon antiguo no hay prueba de creación. Nunca deshacer por fecha. */
export function createdBy(reply: Outcome, known: readonly ManagerLink[]): boolean {
  return reply.state === 'linked' && reply.created === true && !known.some((item) => item.id === reply.link.id);
}

const NOT_SAVED: readonly Outcome['state'][] = ['cancelled', 'locked', 'ambiguous', 'invalid_selection', 'busy', 'not_installed', 'revalidation_failed', 'timeout', 'save_failed'];
/** Respuestas a un vínculo que aseguran que no se escribió. Las demás no lo aclaran. */
export const surelyNotSaved = (state: Outcome['state']) => NOT_SAVED.includes(state);

// ── Lo que ha ido mal ──

export type Problem =
  | 'missing' | 'timeout' | 'busy' | 'ambiguous' | 'changed' | 'none' | 'untitled' | 'offline' | 'unsupported' | 'unknown' | 'unavailable' | 'save_failed';

/** Un estado que no es el esperado, sin inferir su causa por el tiempo. */
export function problemOf(state: Outcome['state']): Problem {
  switch (state) {
    case 'ambiguous': case 'busy': case 'timeout': case 'offline': case 'unsupported': case 'unknown': return state;
    case 'not_installed': return 'missing';
    // Los daemons antiguos devolvían locked ante cualquier salida fallida.
    case 'locked': case 'revalidation_failed': return 'unavailable';
    case 'save_failed': return 'save_failed';
    case 'write_unknown': return 'unknown';
    case 'unavailable': return 'unavailable';
    case 'invalid_selection': case 'not_found': return 'changed';
    // Uno que esta versión no conoce: no disponible.
    default: return 'unavailable';
  }
}

export interface Explained { title: string; text: string; steps?: string[]; /** Enseñar además cómo se conecta. */ connect?: boolean }

export const CONNECT_STEPS = [
  'Abre la aplicación 1Password de este ordenador y desbloquéala.',
  'En sus ajustes, entra en «Seguridad» y activa el desbloqueo con la contraseña o la huella del ordenador.',
  'En «Desarrollador», activa la integración con «1Password CLI».',
  'Vuelve aquí y pulsa «Volver a intentarlo». Si 1Password pide permiso, acéptalo.',
];
export const CONNECT_NOTE = '«1Password CLI» es el complemento oficial con el que otras aplicaciones consultan 1Password. Se instala aparte.';

export const PROBLEMS: Record<Problem, Explained> = {
  missing: {
    title: 'Falta instalar «1Password CLI»',
    text: 'Es el complemento oficial con el que otras aplicaciones consultan 1Password. Se instala una vez y no hay que abrirlo.',
    steps: ['Busca «1Password CLI» en el instalador de programas de tu sistema e instálalo. El paquete suele llamarse 1password-cli.', 'Vuelve aquí y pulsa «Volver a intentarlo».'],
    connect: true,
  },
  unavailable: { title: '1Password no está disponible', text: 'Comprueba que 1Password esté abierto y desbloqueado y que la integración con «1Password CLI» esté activada.', connect: true },
  save_failed: { title: 'No se ha podido guardar el vínculo', text: 'No se ha guardado nada. Comprueba el almacenamiento del ordenador y vuelve a intentarlo.' },
  timeout: { title: '1Password no ha contestado a tiempo', text: 'Se ha esperado un minuto. Mira si 1Password tiene una ventana esperando tu permiso y vuelve a intentarlo.', connect: true },
  busy: { title: 'Ya hay otra búsqueda en marcha', text: 'Solo puede haber una a la vez. Espera a que termine y vuelve a intentarlo.' },
  ambiguous: { title: 'No se pueden distinguir algunas coincidencias', text: 'No se ha guardado nada. Revisa el listado en 1Password antes de volver a elegir.' },
  changed: { title: 'Hay que volver a elegir la entrada', text: 'Ha cambiado en 1Password o ha pasado demasiado tiempo. No se ha guardado nada.' },
  none: { title: 'No hay ninguna entrada para esta web', text: 'Tiene que coincidir con la web apuntada en 1Password, y empezar por https://.', connect: true },
  untitled: { title: 'Hay entradas, pero no se pueden enseñar', text: 'Su título es demasiado largo o lleva caracteres que no se ven. Cámbiaselo en 1Password y vuelve a buscar.' },
  offline: { title: 'Se ha perdido la conexión con omaBOT', text: 'Vuelve a intentarlo cuando se recupere.' },
  unsupported: { title: 'Este omaBOT todavía no puede conectar 1Password', text: 'La aplicación y el servicio de omaBOT no son de la misma versión, o la aplicación se ha abierto desde una carpeta distinta de la del servicio. Cierra omaBOT del todo y ábrelo desde el menú de aplicaciones. Si sigue igual, actualízalo.' },
  unknown: { title: 'No se sabe si ha llegado a guardarse', text: 'Mira la lista antes de volver a intentarlo. Si la entrada aparece, está vinculada.' },
};

export const skippedNote = (count: number) => (count === 1
  ? 'Hay 1 entrada más que no se enseña: su título es demasiado largo o lleva caracteres que no se ven. Puedes cambiárselo en 1Password.'
  : `Hay ${count} entradas más que no se enseñan: su título es demasiado largo o lleva caracteres que no se ven. Puedes cambiárselo en 1Password.`);
