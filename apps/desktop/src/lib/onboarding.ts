import type { Bot, BotSpec, EngineEntry, MascotLook, Status } from './types';

export function keyringSaveError(status: string | undefined) {
  switch (status) {
    case 'write_uncertain':
      return 'No se pudo confirmar el guardado. La clave sigue en el campo. Comprueba y desbloquea la colección de omaBOT en el gestor del llavero antes de reintentar.';
    case 'no_provider':
      return [
        'No hay un proveedor de Secret Service disponible.',
        'Si ya tienes un proveedor de Secret Service, actívalo en tu sesión gráfica. Si no tienes ninguno, usa solo la orden de tu distribución para instalar GNOME Keyring y Seahorse.',
        'Omarchy (Arch) → sudo pacman -S gnome-keyring seahorse',
        'Fedora con DNF → sudo dnf install gnome-keyring seahorse',
        'En otras ediciones de Fedora, como Silverblue, consulta la guía de tu edición.',
        'Ubuntu → sudo apt install gnome-keyring seahorse',
        'Si no sabes qué distribución usas, consulta la guía de tu sistema antes de ejecutar órdenes.',
        'Tras la instalación, cierra la sesión gráfica, vuelve a entrar e inténtalo de nuevo.',
      ].join('\n');
    case 'no_dbus':
      return 'El servicio de omaBOT no puede conectar con D-Bus de usuario. Cierra la sesión gráfica y vuelve a entrar con el mismo usuario. Comprueba el bus con busctl --user list.';
    case 'locked':
      return 'El llavero está bloqueado. Abre el gestor del llavero (Seahorse si usas GNOME Keyring). Desbloquea la colección de omaBOT o, para una clave nueva, la predeterminada. Vuelve a intentarlo.';
    case 'no_collection':
      return 'Abre el gestor del llavero y elige una colección protegida como predeterminada. Si no hay ninguna adecuada, crea una.';
    case 'cancelled':
      return 'Se canceló el diálogo del llavero. Vuelve a guardar la clave y acepta el diálogo de desbloqueo.';
    case 'timeout':
      return 'El llavero no respondió a tiempo. Cierra cualquier diálogo pendiente del llavero. Comprueba en el gestor del llavero si está bloqueado y desbloquéalo si hace falta. Vuelve a intentarlo.';
    case 'temporary_backend':
      return 'El servicio de omaBOT usa el almacén temporal en memoria. Usa el llavero del sistema fuera del modo de pruebas.';
    case 'other':
      return 'No se pudo acceder al llavero. Comprueba el proveedor desde la sesión gráfica con busctl --user status org.freedesktop.secrets.';
    default:
      return 'No se pudo guardar la clave. Comprueba la configuración del motor y vuelve a intentarlo.';
  }
}

export function onboardingBot(status: Status | null | undefined, bots: readonly Bot[]) {
  const bot = bots.length === 1 ? bots[0] : undefined;
  return bot?.id === status?.onboarding_bot_id && bot?.is_front &&
    bot.engine === 'default' ? bot : undefined;
}

export function resumeOnboardingBot(connected: boolean, bots: readonly Bot[]) {
  if (!connected) return undefined;
  const front = bots.filter((bot) => bot.is_front);
  return front.length === 1 ? front[0] : undefined;
}

export function onboardingEngines(entries: readonly EngineEntry[], defaultEngine?: string) {
  const priority = (entry: EngineEntry) => {
    if (entry.id === 'fake') return 3;
    if (entry.status.state === 'ready') return 0;
    if (entry.status.state === 'needs_login' || entry.status.state === 'needs_api_key' || entry.install?.action === 'install') return 1;
    return 2;
  };
  const hasCodex = entries.some((entry) => entry.id === 'codex');
  return entries.filter((entry) =>
    (entry.id !== 'fake' || defaultEngine === 'fake') &&
    (entry.id !== 'codex-app' || defaultEngine === 'codex-app' || !hasCodex),
  ).sort((a, b) => priority(a) - priority(b));
}

function installedWithoutSessionCheck(engine: EngineEntry): boolean {
  return engine.kind === 'cli' && engine.status.state === 'unchecked' && engine.available &&
    (engine.id === 'grok' || engine.id === 'hermes');
}

export function engineLoginCommand(engine: EngineEntry): string | undefined {
  if (engine.kind !== 'cli' ||
    (!['needs_login', 'ready'].includes(engine.status.state) && !installedWithoutSessionCheck(engine))) return;
  switch (engine.id) {
    case 'claude': return 'claude auth login';
    case 'codex':
    case 'codex-app': return 'codex login';
    case 'grok': return 'grok login';
    case 'hermes': return 'hermes setup';
  }
}

export function engineRecheckSummary(before: readonly EngineEntry[], after: readonly EngineEntry[], background = false) {
  if (!after.length) return 'La comprobación terminó, pero no hay motores en el catálogo.';
  const previous = new Map(before.map((engine) => [engine.id, engine]));
  const changes = after.filter((engine) => {
    const old = previous.get(engine.id);
    return !old || old.status.state !== engine.status.state ||
      installedWithoutSessionCheck(old) !== installedWithoutSessionCheck(engine) ||
      !!old && canSelectEngine(old) !== canSelectEngine(engine);
  }).map((engine) => {
    const name = engine.display_name;
    if (installedWithoutSessionCheck(engine)) return `${name} está instalado y se puede elegir. La sesión no se ha comprobado.`;
    if (engine.id === 'ollama' && engine.status.state === 'ready' && engine.models.length === 0) {
      return `${name} está disponible, pero falta un modelo.`;
    }
    switch (engine.status.state) {
      case 'needs_login': return `${name} está instalado y falta iniciar sesión.`;
      case 'ready': return `${name} ya se puede elegir.`;
      case 'needs_api_key': return `${name} necesita una clave.`;
      case 'not_installed': return `${name} no está instalado.`;
      default: return `${name} no está listo. Revisa su ficha.`;
    }
  });
  changes.push(...before.filter((engine) => !after.some(({ id }) => id === engine.id))
    .map((engine) => `${engine.display_name} ya no aparece en el catálogo.`));
  if (changes.length || background) return changes.join(' ');
  // Sin cambios, el aviso dice qué sigue faltando para Ollama: la tarjeta no se anuncia al comprobar.
  const modelless = after.find((engine) => engine.id === 'ollama' && engine.status.state === 'ready' && engine.models.length === 0);
  return modelless
    ? `Comprobación terminada. ${modelless.display_name} sigue sin modelos: descarga uno con «ollama pull» y vuelve a comprobar.`
    : 'Comprobación terminada. No ha cambiado el estado de los motores.';
}

/** Vista que necesita `refreshKeepingFocus`; en la guía es el DOM real. */
export interface FocusView {
  /** Espera a que la interfaz refleje el catálogo nuevo. */
  settle: () => Promise<void>;
  /** Elemento con foco ahora, o `null` si el foco está en el cuerpo o en ningún sitio. */
  active: () => unknown;
  /** Último control de la guía que recibió el foco. */
  lastFocused: () => { isConnected: boolean } | undefined;
  /** Devuelve el foco a un punto estable de la guía sin desplazarla. */
  recover: () => void;
}

/** Recarga en segundo plano sin mover a la persona: no toca el desplazamiento ni el foco
 * que tenga al responder (pudo pulsar Tab o desplazarse durante la espera) y solo lo
 * recupera si la recarga retiró el control que lo tenía. */
export async function refreshKeepingFocus<T>(refresh: () => Promise<T>, view: FocusView): Promise<T> {
  const result = await refresh();
  await view.settle();
  const last = view.lastFocused();
  if (!view.active() && last && !last.isConnected) view.recover();
  return result;
}

/** Campo de la clave tal como lo ve `focusAfterKeySave`. */
export interface KeyFieldView {
  isConnected: boolean;
  disabled: boolean;
  focus: () => void;
}

/**
 * Tras guardar (o comprobar) la clave en la guía. Mientras se guarda, el campo y sus botones se
 * desactivan y el navegador suelta el foco al cuerpo: con teclado, la persona se queda sin sitio.
 * Si al terminar el foco sigue perdido, vuelve al campo si se puede usar (reintentar es pulsar
 * Intro) y, si no, al título del paso. Si la persona ya movió el foco, no se toca.
 */
export async function focusAfterKeySave(view: {
  settle: () => Promise<void>;
  active: () => unknown;
  field: () => KeyFieldView | undefined;
  recover: () => void;
}): Promise<void> {
  await view.settle();
  if (view.active()) return;
  const field = view.field();
  if (field?.isConnected && !field.disabled) field.focus();
  else view.recover();
}

/** Pasos para preparar cada motor con los datos que ya trae el catálogo. */
export function engineSetupHint(engine: EngineEntry): string {
  switch (engine.status.state) {
    case 'ready': return engine.id === 'fake'
      ? 'Solo sirve para probar omaBOT. No es una IA real.'
      : engine.kind === 'cli'
      ? 'Instalado; el catálogo no puede confirmar si has iniciado sesión.'
      : 'Listo para usar.';
    case 'not_installed':
      return engine.install?.command
        ? `Para ${engine.install.action === 'install' ? 'instalar' : 'actualizar'} ${engine.display_name}, copia este comando y pégalo en una terminal. Después vuelve aquí y pulsa Volver a comprobar.`
        : engine.next_step || 'No está instalado. Consulta cómo instalarlo con su proveedor y vuelve a comprobar.';
    case 'needs_login':
      if (engine.id === 'hermes') return 'Configura tu proveedor en Hermes y vuelve a comprobar.';
      return `Inicia sesión en ${engine.display_name} y vuelve a comprobar.`;
    case 'needs_api_key': return 'Guarda el código privado que te da el proveedor para autorizar este motor.';
    case 'unchecked': return installedWithoutSessionCheck(engine)
      ? 'El motor se puede elegir, pero omaBOT no puede confirmar la sesión.'
      : 'Aún no se ha podido comprobar. Vuelve a comprobar después de configurarlo.';
    case 'broken': return engine.status.detail || engine.detail || 'No está disponible. Revisa su configuración y vuelve a comprobar.';
  }
}

export function canSelectEngine(engine: EngineEntry): boolean {
  if (engine.id === 'ollama' && engine.models.length === 0) return false;
  return engine.status.state === 'ready' || installedWithoutSessionCheck(engine) ||
    (engine.kind === 'api' && engine.needs_api_key &&
    !!(engine.base_url || engine.default_base_url) &&
    (engine.status.state === 'needs_api_key' || engine.status.state === 'unchecked'));
}

export function asksForKey(engine: EngineEntry) {
  return engine.needs_api_key && !engine.has_api_key;
}

export function coordinatorEngine(bot: Bot, engine: string, mascot?: MascotLook, model?: string | null, name = bot.name): BotSpec {
  return {
    name, template: bot.template, is_front: !!bot.is_front,
    engine, model: model === null ? undefined : model ?? bot.model, workdir: bot.workdir, capabilities: bot.capabilities ?? [],
    mascot, keep_mascot: !mascot,
  };
}

const key = (botId: string) => `omabot.onboarding.${botId}`;

export type GuideProgress = 'engine' | 'team' | 'forge' | 'complete';

export function resumeGuideAt(progress?: GuideProgress, startAtTeam = false): 'engine' | 'team' | 'forge' {
  if (progress === 'forge') return 'forge';
  if (progress === 'team' || startAtTeam) return 'team';
  return 'engine';
}

interface GuideContext {
  review?: boolean;
  forgeFromConfig?: boolean;
}

/** La IA y el modelo de un bot, para saber si han cambiado. */
export interface EngineSetup {
  engine: string;
  model: string;
}

export const engineSetup = (bot: Pick<Bot, 'engine' | 'model'>): EngineSetup => ({ engine: bot.engine, model: bot.model ?? '' });

export function sameSetup(a: EngineSetup, b: EngineSetup): boolean {
  return a.engine === b.engine && a.model === b.model;
}

function readGuide(botId: string): GuideContext & { engine?: string; unsaved?: EngineSetup; access?: string; progress?: GuideProgress } {
  try {
    const data = JSON.parse(localStorage.getItem(key(botId)) ?? '{}');
    if (!data || typeof data !== 'object') return {};
    return {
      ...(typeof data.engine === 'string' ? { engine: data.engine } : {}),
      ...(typeof data.access === 'string' ? { access: data.access } : {}),
      ...(typeof data.unsaved?.engine === 'string' && typeof data.unsaved.model === 'string'
        ? { unsaved: { engine: data.unsaved.engine, model: data.unsaved.model } } : {}),
      ...(data.review === true ? { review: true } : {}),
      ...(data.progress === 'forge' && data.forgeFromConfig === true ? { forgeFromConfig: true } : {}),
      ...(['engine', 'team', 'forge', 'complete'].includes(data.progress) ? { progress: data.progress } : {}),
    };
  } catch {
    return {};
  }
}

export function guideEngine(botId: string): string | undefined {
  return readGuide(botId).engine;
}

/** Si se eligió una IA en la guía y aún no está en el bot, lo que el bot tenía al elegirla. */
export function guideEngineUnsaved(botId: string): EngineSetup | undefined {
  return readGuide(botId).unsaved;
}

/** `before`: lo que el bot tenía al elegir. Si luego cambia en sus ajustes, la elección ya no vale. */
export function saveGuideEngine(botId: string, engine: string, before?: EngineSetup) {
  try {
    localStorage.setItem(key(botId), JSON.stringify({ ...readGuide(botId), engine, unsaved: before, progress: 'engine' }));
  } catch {
    // El almacenamiento local puede estar desactivado; la app sigue funcionando.
  }
}

/** Motor cuyo acceso ya confirmó la persona en el paso 2 (IA sin clave pendiente). */
export function guideAccess(botId: string): string | undefined {
  return readGuide(botId).access;
}

export function saveGuideAccess(botId: string, engine: string) {
  try {
    localStorage.setItem(key(botId), JSON.stringify({ ...readGuide(botId), access: engine }));
  } catch {
    // Sin almacenamiento local, la guía vuelve a mostrar el paso 2 al reabrirse.
  }
}

/** Texto del paso 2 cuando la IA elegida no necesita clave. */
export function accessReadyText(engine: EngineEntry, who = 'tu asistente'): string {
  if (engine.personal_session_only && engine.status.state === 'ready') {
    return `Tu sesión personal de ${engine.display_name} está activa. El acceso de ${who} aún no se ha comprobado.`;
  }
  return installedWithoutSessionCheck(engine)
    ? `${engine.display_name} está instalado. omaBOT no puede confirmar la sesión; si falla, inicia sesión y vuelve a probar.`
    : `${engine.display_name} ya tiene acceso.`;
}

export function guideProgress(botId: string): GuideProgress | undefined {
  return readGuide(botId).progress;
}

export function guideForgeFromConfig(botId: string): boolean {
  return readGuide(botId).forgeFromConfig === true;
}

export function guideInSettings(botId: string): boolean {
  const { progress, review, forgeFromConfig } = readGuide(botId);
  // La entrada directa a la forja ya identificaba Ajustes antes de guardar review.
  return (progress === 'team' || progress === 'forge') && (review === true || forgeFromConfig === true);
}

export function saveGuideProgress(botId: string, progress: GuideProgress, { review, forgeFromConfig }: GuideContext = {}) {
  try {
    const { engine, access, unsaved } = readGuide(botId);
    localStorage.setItem(key(botId), JSON.stringify({
      engine, access, progress,
      // Al equipo o al final se llega con el bot ya guardado.
      ...(unsaved && (progress === 'engine' || progress === 'forge') ? { unsaved } : {}),
      ...((progress === 'team' || progress === 'forge') && review ? { review: true } : {}),
      ...(progress === 'forge' && forgeFromConfig ? { forgeFromConfig: true } : {}),
    }));
  } catch {
    // El almacenamiento local puede estar desactivado; el daemon conserva los cambios guardados.
  }
}
