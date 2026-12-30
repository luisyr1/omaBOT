<!--
  Panel «Nuevo agente» / «Editar agente». Al crear, primero se cuenta en una frase qué se quiere y la
  IA auxiliar lo propone (BotFromPhrase.svelte, #1605), o se elige una plantilla (o «En blanco»), que
  solo rellena el formulario; después todo es editable. La mascota grande de la
  izquierda se actualiza en directo con cada elección.

  El alma y las instrucciones son ficheros del workspace del bot (SOUL.md y AGENTS.md, ver
  docs/nucleo.md), con su pestaña cada uno. Al editar se leen de disco y solo se escriben los
  que cambian; al crear, viajan en create_bot. Al editar hay además la pestaña «Memoria»
  (MemoryTab.svelte), cuyos cambios van al momento, y la pestaña «Historial» (BotHistory.svelte,
  #201): los cambios que otros agentes proponen para este y las versiones de su configuración,
  y la pestaña «Permisos» (PermissionsTab.svelte, #69): sus reglas de permisos, que se guardan
  con su propio botón, y la pestaña «Skills» (SkillsTab.svelte, #190): qué skills de la
  biblioteca tiene activas, cuyos cambios van al momento.

  En «General», con las rondas, RONDA.md (#412): qué vigilar además de las señales, con su
  propio botón y la comprobación de versión del daemon (si cambió fuera, no se pisa). En
  «AGENTS.md», si el agente revisa PR (`review`), los conjuntos de reglas de revisión listos
  (reviewrules.ts), que se meten o se quitan del texto y se guardan con el resto.
-->
<script lang="ts">
  import { AGENT_IMPORT_CAPABILITY } from './agent-import';
  import { onDestroy, tick, untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import MascotEditor from './MascotEditor.svelte';
  import MemoryTab from './MemoryTab.svelte';
  import BotFromPhrase from './BotFromPhrase.svelte';
  import BotHistory from './BotHistory.svelte';
  import BotEditPhrase from './BotEditPhrase.svelte';
  import { botDraft, designDraft } from './bot-draft-session.svelte';
  import { asAsked, BOT_DESIGNS, designNote } from './bot-design';
  import DesignerInvite from './DesignerInvite.svelte';
  import PermissionsTab from './PermissionsTab.svelte';
  import ApprovalStats from './ApprovalStats.svelte';
  import { isDeveloper } from './permissionrules';
  import SecretsTab from './SecretsTab.svelte';
  import SkillsTab from './SkillsTab.svelte';
  import { missingSuccessor, removeAgent, reportRemovalFailure, reportSaveFailure, teamWithout } from './agentSave';
  import { mergeCreatedBot, retryCreation, withSelectedEngine, type UnconfirmedCreation } from './team-guide';
  import { api } from './api';
  import { addRuleSet, removeRuleSet, ruleSetVersion } from './reviewrules';
  import { MAX_ROUND_FILE_BYTES, isWatchConflict, watchStatus, type WatchFile } from './roundwatch';
  import { lookFor, nameOf } from './look';
  import { normalizeShape } from './mascot';
  import { editable, mascotToSave, sameLook, type EditedLook } from './mascotEdit';
  import { quotaMode, quotaCandidates, fallbackSettings, moveFallback } from './quotaFallback';
  import { engineOption, engineStatus } from './status';
  import { store, type View } from './store.svelte';
  import { templateById, templates } from './templates.svelte';
  import {
    BOT_FILE_AGENTS,
    BOT_FILE_SOUL,
    CAP_ATTACH_FILE,
    CAP_PAGE_PUBLISH,
    CAP_WORK_INBOX,
    CAP_BOT_DESIGN,
    CAP_BACKGROUND,
    CAP_CHANNEL_POST,
    CAP_WEB,
    CAP_BROWSER,
    CAP_COORDINATION,
    CAP_DEV,
    CAP_MEMORY,
    CAP_REVIEW,
    CAP_SECRETS,
    CAP_VAULT,
    CAP_LOCAL_NOTES,
    CAP_SKILLS,
    CAP_WORKER,
    EFFORT_LABELS,
    EFFORT_LEVELS,
    byteLength,
    pluginCap,
    type Bot,
    type BotSpec,
    type BotState,
    type BotTemplate,
    type IdentityFile,
    type RoundInfo,
    type FallbackConfig,
    type InjectionMode,
    MAX_ROUND_INTERVAL_MIN,
    MIN_ROUND_INTERVAL_MIN,
    ROUND_OUTCOME_LABELS,
  } from './types';

  interface Props {
    botId: string | null;
    /** Agente nuevo desde una propuesta del chat (#1771), ya abierta en `designDraft`. */
    designId?: string;
    initialTemplate?: BotTemplate;
    initialEngine?: string;
    onReturn?: () => void;
  }
  let { botId, designId, initialTemplate, initialEngine, onReturn }: Props = $props();

  const PREVIEW_STATES: [BotState, string][] = [
    ['idle', 'Reposo'],
    ['thinking', 'Pensando'],
    ['working', 'Trabajando'],
    ['waiting_approval', 'Espera tu ok'],
    ['error', 'Error'],
    ['celebrating', '¡Bien!'],
    ['sleeping', 'Durmiendo'],
  ];
  /** De dónde sale la propuesta: de una frase o del chat con otro agente. */
  const session = untrack(() => (designId && designDraft.design?.id === designId ? designDraft : botDraft));
  const designer = $derived(store.botById(session.design?.bot_id));
  /** Aspecto de «En blanco». */
  const BLANK: EditedLook = { kind: 'gota', material: 'mixto', eyes: 'pastillas', gaze: 'frente', color: '#f5a9c8' };

  // Valores iniciales: los del bot (al editar) o los de «En blanco». El panel se recrea al
  // cambiar de bot ({#key} en App.svelte), así que basta con leerlos una vez.
  const original = untrack(() => (botId ? store.botById(botId) : undefined));
  let baseBot = $state.raw<Bot | undefined>(original ? structuredClone($state.snapshot(original)) : undefined);
  const initialFront = !!original?.is_front;
  let wasFront = $state(initialFront);
  /** Su aspecto al abrir el editor, para no tocar la mascota guardada si no se cambia. */
  const initialLook = original ? editable(lookFor(original)) : undefined;
  let opened = $state.raw(initialLook);

  /** Al crear: primero la plantilla, luego el formulario. */
  let step = $state<'pick' | 'form'>(original ? 'form' : 'pick');
  let template = $state<string | undefined>(original?.template);
  /** El formulario se ha rellenado con la propuesta de una frase; sus skills se activan al crear. */
  let drafted = $state<{ skills: string[] }>();
  /** Un omabotd anterior no sabe proponer: solo se ofrecen las plantillas. */
  let canDraft = $state(untrack(() => !!session.design));
  /** Un omabotd anterior no guarda propuestas de otros agentes. */
  const canDesignBots = $derived(store.connection.capabilities?.includes(BOT_DESIGNS) ?? false);
  $effect.pre(() => {
    // Un corte vacía las capacidades: lo que se está escribiendo no desaparece por eso.
    if (store.connected) canDraft = !!session.design || (store.connection.capabilities?.includes('bot_draft') ?? false);
  });
  let name = $state(original ? nameOf(original) : '');
  let isFront = $state(initialFront);
  let mascot = $state<EditedLook>({ ...(initialLook ?? BLANK) });
  let engine = $state(untrack(() => original?.engine ?? initialEngine ?? 'default'));
  let model = $state(original?.model ?? '');
  let effort = $state(original?.effort ?? '');
  // Los bots nuevos aíslan su CLI de la configuración personal (#372).
  let personalConfig = $state(original?.personal_config ?? false);
  let skipWelcome = $state(false);
  let soul = $state(original?.soul ?? '');
  let instructions = $state(original?.instructions ?? '');
  let workdir = $state(original?.workdir ?? '');
  let capabilities = $state<string[]>([...(original?.capabilities ?? [])]);
  let previewState = $state<BotState>('idle');
  /** Pestaña del formulario: lo general o uno de los ficheros de identidad. */
  let tab = $state<'general' | 'soul' | 'agents' | 'memory' | 'skills' | 'permissions' | 'secrets' | 'history' | 'files'>(
    untrack(() => (original && store.view.kind === 'agent' && store.view.tab ? store.view.tab : 'general')),
  );
  /** Ficheros tal como están en disco (al editar), para saber cuáles cambian y dónde están. */
  let files = $state<Record<string, IdentityFile>>({});
  let fileState = $state<'loading' | 'ready' | 'error'>(original ? 'loading' : 'ready');
  let fileError = $state('');
  /** Al retirar al principal: quién pasa a serlo. */
  let successor = $state(untrack(() => store.bots.find((b) => b.id !== botId)?.id ?? ''));

  let saving = $state(false);
  let created = $state<Bot | null>(null);
  let error = $state<string | null>(null);
  let savedDraftNotice = $state('');
  /** Se intentó guardar sin nombre: el aviso va junto al campo, que recibe el foco. */
  let nameMissing = $state(false);
  let armedDelete = $state(false);
  let disarmTimer: ReturnType<typeof setTimeout> | undefined;
  let deleting = $state(false);
  /** Ni guardar ni retirar pueden enviarse. Va con `aria-disabled`: `disabled` soltaría el foco a la página. */
  let applyingHistory = $state(false);
  let phraseDraft = $state(false);
  function updatePhraseDraft(value: boolean) {
    phraseDraft = value;
    if (!value) savedDraftNotice = '';
  }
  const blocked = $derived(saving || deleting || applyingHistory || !store.connected || fileState !== 'ready');
  let picker = $state<HTMLElement>();
  let nameInput = $state<HTMLInputElement>();
  let nameNotice = $state<HTMLElement>();
  let errorNotice = $state<HTMLElement>();
  let submitButton = $state<HTMLButtonElement>();
  /** Alto de la barra de guardar: lo que se enfoca se deja a la vista por encima de ella. */
  let barHeight = $state(0);

  const catalog = $derived(store.engines);
  const engineEntry = $derived(
    catalog?.engines.find((e) => e.id === (engine === 'default' ? catalog.default_engine : engine)),
  );
  const models = $derived(engineEntry?.models ?? []);
  /** ¿Sabe omaBOT aislar la configuración de la CLI de este motor? (#372) */
  const isolable = $derived(['claude', 'codex', 'codex-app'].includes(engineEntry?.id ?? engine));
  const usablePlugins = $derived(store.plugins);
  const templateLabel = $derived(templateById(template)?.name);
  const currentFront = $derived(store.front);

  $effect(() => {
    if (!store.engines) void store.loadEngines(false);
  });

  // Al editar, el alma y las instrucciones se leen de sus ficheros (pueden haber cambiado a
  // mano desde la última copia que tiene la app).
  $effect(() => {
    if (original) void loadFiles(original.id);
  });

  // Rondas (#219): solo al editar. Lo editable se lee una vez; cómo fue la última llega en vivo.
  let round = $state<RoundInfo | null>(null);
  let roundOn = $state(false);
  let roundEvery = $state(60);
  let roundFrom = $state('09:00');
  let roundTo = $state('21:00');
  let roundBusy = $state(false);
  // RONDA.md (#412): lo que se edita, lo que se leyó (con su versión) y si hubo conflicto.
  let watchText = $state('');
  let watchLoaded = $state<WatchFile | null>(null);
  let watchBusy = $state(false);
  let watchConflict = $state(false);
  let watchSaved = $state(false);
  $effect(() => {
    if (!original) return;
    void api
      .getRound(original.id)
      .then((r) => {
        round = r;
        roundOn = r.config.enabled;
        roundEvery = r.config.interval_min;
        roundFrom = r.config.active_from;
        roundTo = r.config.active_to;
        adoptWatch(r);
      })
      // Un omabotd anterior no tiene rondas: la sección no se muestra.
      .catch(() => (round = null));
  });
  const liveRound = $derived(original ? (store.rounds[original.id] ?? round) : null);
  const roundDirty = $derived(
    !!round &&
      (roundOn !== round.config.enabled ||
        roundEvery !== round.config.interval_min ||
        roundFrom !== round.config.active_from ||
        roundTo !== round.config.active_to),
  );

  // Motores de respaldo (#40): solo al editar. Se guardan aparte, como las rondas.
  let fallback = $state<FallbackConfig | null>(null);
  let fallbackText = $state('');
  let fallbackWait = $state(false);
  let quotaOnly = $state(false);
  let auxiliary = $state('');
  const candidates = $derived(quotaCandidates(catalog?.engines ?? [], engineEntry?.id ?? engine));
  $effect(() => {
    if (!original) return;
    void api
      .getFallback(original.id)
      .then((f) => {
        fallback = f;
        fallbackText = f.engines.join(', ');
        fallbackWait = f.wait_for_reset;
        quotaOnly = quotaMode(f);
        auxiliary = f.quota_only ? f.engines[0] ?? '' : '';
      })
      // Un omabotd anterior no tiene respaldo: la sección no se muestra.
      .catch(() => (fallback = null));
  });
  const desired = $derived(fallbackSettings(quotaOnly, auxiliary, fallbackText, fallbackWait));
  function moveFallbackAt(index: number, direction: -1 | 1) {
    fallbackText = moveFallback(desired.engines, index, direction).join(', ');
  }
  const fallbackDirty = $derived(
    !!fallback &&
      (quotaOnly !== quotaMode(fallback) ||
        desired.wait_for_reset !== fallback.wait_for_reset ||
        desired.engines.join() !== fallback.engines.join()),
  );

  async function saveFallback(id: string) {
    if (!fallback || !fallbackDirty) return;
    fallback = await api.setFallback(id, desired);
    fallbackText = fallback.engines.join(', ');
  }

  // Escáner de inyección (#71): solo al editar; se guarda aparte.
  let injection = $state<InjectionMode | null>(null);
  let injectionBlock = $state(false);
  $effect(() => {
    if (!original) return;
    void api
      .getInjectionMode(original.id)
      .then((m) => {
        injection = m;
        injectionBlock = m === 'block';
      })
      // Un omabotd anterior no lo tiene: la opción no se muestra.
      .catch(() => (injection = null));
  });

  async function saveInjection(id: string) {
    if (!injection || injectionBlock === (injection === 'block')) return;
    injection = await api.setInjectionMode(id, injectionBlock ? 'block' : 'warn');
  }

  async function saveRound(id: string) {
    if (!round || !roundDirty) return;
    round = await api.setRound(id, {
      ...round.config,
      enabled: roundOn,
      interval_min: Math.round(roundEvery),
      active_from: roundFrom,
      active_to: roundTo,
    });
  }

  const watchBytes = $derived(byteLength(watchText));
  const watchSt = $derived(
    watchLoaded && original
      ? watchStatus(watchText, watchLoaded, store.rounds[original.id])
      : { dirty: false, outdated: false },
  );
  // Si cambia fuera y aquí no hay nada sin guardar, se muestra lo nuevo sin más.
  $effect(() => {
    const live = original ? store.rounds[original.id] : undefined;
    if (live && watchSt.outdated && !watchSt.dirty) untrack(() => adoptWatch(live));
  });

  function adoptWatch(r: RoundInfo) {
    watchText = r.watch;
    watchLoaded = { watch: r.watch, watch_version: r.watch_version };
    watchConflict = false;
  }

  /** Guarda RONDA.md. Sin `force`, con la versión leída: si cambió fuera, conflicto. */
  async function saveWatch(force = false) {
    if (!original || !round || !watchLoaded || watchBusy) return;
    watchBusy = true;
    watchSaved = false;
    try {
      const r = await api.setRound(original.id, round.config, watchText, force ? undefined : watchLoaded.watch_version);
      round = { ...round, ...r, config: round.config };
      adoptWatch(r);
      watchSaved = true;
    } catch (err) {
      if (isWatchConflict(err)) watchConflict = true;
      throw err;
    } finally {
      watchBusy = false;
    }
  }

  async function saveWatchNow(force = false) {
    error = null;
    try {
      await saveWatch(force);
    } catch (err) {
      if (!isWatchConflict(err)) error = `No se pudo guardar RONDA.md: ${err}`;
    }
  }

  async function reloadWatch() {
    if (!original) return;
    try {
      adoptWatch(await api.getRound(original.id));
    } catch (err) {
      error = `No se pudo leer RONDA.md: ${err}`;
    }
  }

  async function roundNow() {
    if (!original || roundBusy) return;
    roundBusy = true;
    error = null;
    try {
      await api.runRound(original.id);
    } catch (err) {
      error = `No pudo salir de ronda: ${err}`;
    } finally {
      roundBusy = false;
    }
  }

  async function loadFiles(id: string) {
    fileState = 'loading';
    fileError = '';
    try {
      const result = await api.getBotEditSnapshot(id);
      if (!result.bot) throw new Error('Actualiza el daemon para cargar la ficha de forma segura.');
      const comparable = (bot: Bot) => {
        const { soul: _soul, instructions: _instructions, ...rest } = bot;
        return JSON.stringify(Object.entries(rest).sort(([a], [b]) => a.localeCompare(b)));
      };
      if (!baseBot || comparable(result.bot) !== comparable(baseBot)) {
        throw new Error('La ficha cambió mientras se abría. Ciérrala y vuelve a abrirla.');
      }
      const next = Object.fromEntries(result.files.map((f) => [f.name, f]));
      if (!next[BOT_FILE_SOUL] || !next[BOT_FILE_AGENTS]) throw new Error('Faltan archivos de identidad en la respuesta.');
      files = next;
      soul = next[BOT_FILE_SOUL].content;
      instructions = next[BOT_FILE_AGENTS].content;
      baseBot = structuredClone($state.snapshot(result.bot));
      fileState = 'ready';
      await tick();
      if (document.activeElement === document.body && tab === 'general') nameInput?.focus();
    } catch (err) {
      fileError = `No se pudo cargar la ficha: ${err}`;
      fileState = 'error';
    }
  }

  /** El bot tal como está ahora en el daemon (cambia con `bot_updated`). */
  const live = $derived(original ? store.botById(original.id) : undefined);
  /** ¿Hay cambios de configuración sin guardar? Aplicar una propuesta o una versión los pisaría. */
  const configDirty = $derived(
    !!live &&
      (soul !== (files[BOT_FILE_SOUL]?.content ?? soul) ||
        instructions !== (files[BOT_FILE_AGENTS]?.content ?? instructions) ||
        engine !== live.engine ||
        model !== (live.model ?? '') ||
        effort !== (live.effort ?? '') ||
        personalConfig !== (live.personal_config ?? false) ||
        [...capabilities].sort().join() !== [...(live.capabilities ?? [])].sort().join()),
  );
  /** Cualquier cambio del formulario sin guardar, para decirlo junto al botón. */
  const unsaved = $derived(
    !!live &&
      (configDirty ||
        roundDirty ||
        fallbackDirty ||
        watchSt.dirty ||
        (injection !== null && injectionBlock !== (injection === 'block')) ||
        name.trim() !== nameOf(live) ||
        isFront !== !!live.is_front ||
        workdir.trim() !== (live.workdir ?? '') ||
        (!!opened && !sameLook(opened, mascot))),
  );
  /** Lo escrito para un agente nuevo, y cómo estaba al abrir el formulario. */
  const written = $derived(JSON.stringify([name, isFront, mascot, engine, model, effort, personalConfig, skipWelcome, soul, instructions, workdir, capabilities]));
  let untouched = $state('');
  $effect(() => {
    if (!original && step === 'form') untouched = untrack(() => written);
  });
  // Crearlo es otra cosa que guardar: aquí solo se avisa de que se pierde (#1668).
  $effect(() => {
    if (original || step !== 'form' || (!saving && (created || !untouched || written === untouched))) return;
    store.hold = {
      name: '',
      canSave: false,
      inFlight: saving,
      blocks: (next) => !(store.view.kind === 'agent' && next.kind === 'agent' && next.botId === null),
      save: () => {},
    };
    return () => (store.hold = null);
  });
  /** A dónde se iba al elegir «Guardar y salir». */
  let leavingTo: View | undefined;
  // Mientras quede algo sin guardar, salir de la ficha se pregunta (#1668).
  $effect(() => {
    if (!original || !live || (!unsaved && !phraseDraft && !saving) || deleting) return;
    const { id } = original;
    store.hold = {
      name: nameOf(live),
      canSave: !blocked && !phraseDraft,
      inFlight: saving,
      // Volver a pedir la misma pestaña de la misma ficha no la cierra.
      blocks: (next) => {
        const now = store.view;
        return !(now.kind === 'agent' && next.kind === 'agent' && next.botId === id && (next.tab ?? '') === (now.tab ?? ''));
      },
      save: (next) => {
        leavingTo = next;
        if (tab === 'files') tab = 'general';
        void save(new Event('submit')).finally(() => (leavingTo = undefined));
      },
    };
    return () => (store.hold = null);
  });
  /** «Cancelar» ya dice que los cambios se descartan. */
  function cancel(bot: Bot) {
    void store.openBot(bot);
  }
  const pendingProposals = $derived(original ? store.botProposals.filter((p) => p.bot_id === original.id).length : 0);

  /** Tras aceptar una propuesta o volver a una versión: el formulario pasa a mostrar lo aplicado. */
  async function applied(bot: Bot) {
    name = nameOf(bot);
    workdir = bot.workdir ?? '';
    template = bot.template;
    isFront = wasFront = !!bot.is_front;
    opened = editable(lookFor(bot));
    mascot = { ...opened };
    engine = bot.engine;
    model = bot.model ?? '';
    effort = bot.effort ?? '';
    personalConfig = bot.personal_config ?? false;
    capabilities = [...(bot.capabilities ?? [])];
    const i = store.bots.findIndex((b) => b.id === bot.id);
    if (i >= 0) store.bots[i] = bot;
    baseBot = structuredClone($state.snapshot(bot));
    await loadFiles(bot.id);
  }

  const soulLimit = $derived(files[BOT_FILE_SOUL]?.max_bytes ?? 16 * 1024);
  const agentsLimit = $derived(files[BOT_FILE_AGENTS]?.max_bytes ?? 32 * 1024);
  const soulBytes = $derived(byteLength(soul));
  const agentsBytes = $derived(byteLength(instructions));
  const others = $derived(store.bots.filter((b) => b.id !== original?.id));
  /** Al promoverlo, se sugiere (no se impone) la capacidad de coordinar. */
  const suggestCoordination = $derived(isFront && !wasFront && !capabilities.includes(CAP_COORDINATION));

  /** Rellena el formulario con una plantilla (`null`: en blanco). Conserva nombre y complementos. */
  function applyTemplate(t: BotTemplate | null) {
    if (drafted) {
      // Venía de una propuesta que ya no está: no hereda nada de ella.
      drafted = undefined;
      name = model = effort = workdir = '';
      engine = initialEngine ?? 'default';
      isFront = skipWelcome = personalConfig = false;
      capabilities = [];
    }
    template = t?.id;
    soul = t?.soul ?? '';
    instructions = t?.instructions ?? '';
    const plugins = capabilities.filter((c) => c.startsWith('plugin:'));
    capabilities = [...(t?.capabilities ?? []), ...plugins];
    mascot = t ? { ...normalizeShape(t.mascot), color: t.mascot.color } : { ...BLANK };
    error = null;
    nameMissing = false;
    step = 'form';
  }

  /** Rellena el formulario con la propuesta. Solo lleva los permisos que ha marcado la persona. */
  function applyDraft() {
    const draft = session.current();
    if (!draft || !session.proposal) return false;
    template = undefined;
    drafted = { skills: draft.skills };
    ({ name, soul, instructions, engine } = draft);
    mascot = { ...session.proposal.look };
    capabilities = session.allowed(store.plugins);
    leaving = '';
    model = effort = workdir = '';
    isFront = skipWelcome = personalConfig = false;
    error = null;
    nameMissing = false;
    tab = 'general';
    return true;
  }

  /** Lo que se avisó de que se pierde al volver a la propuesta; insistir es aceptarlo. */
  let leaving = '';

  /** Lo puesto en el formulario que no cabe en la propuesta. */
  function beyondDraft(): string[] {
    const asked = session.proposal?.draft.permissions.map((p) => p.capability) ?? [];
    return [
      model.trim() && 'el modelo', effort && 'el esfuerzo', workdir.trim() && 'la carpeta', isFront && 'que sea el principal',
      personalConfig && 'tu configuración personal', skipWelcome && 'que no se presente',
      capabilities.some((cap) => !asked.includes(cap)) && 'los permisos que has añadido',
    ].filter((item) => typeof item === 'string' && item !== '') as string[];
  }

  /** Vuelve a las plantillas, con el foco en la que estaba elegida: su botón ya no existe. */
  async function backToPick() {
    error = null;
    if (drafted && session.proposal) {
      const lost = beyondDraft().join(', ');
      if (lost && lost !== leaving) {
        leaving = lost;
        return showSaveError(`La propuesta no guarda ${lost}. Si vuelves, se pierde: pulsa otra vez para volver, o crea el agente desde aquí.`);
      }
      // Lo retocado en el formulario vuelve a la propuesta.
      Object.assign(session.proposal.draft, { name, soul, instructions, engine });
      session.proposal.look = { ...mascot };
      const asked = session.proposal.draft.permissions.map((p) => p.capability);
      session.granted = capabilities.filter((cap) => asked.includes(cap));
      step = 'pick';
      await tick();
      picker?.querySelector<HTMLElement>('#bot-draft-name')?.focus();
      return;
    }
    step = 'pick';
    await tick();
    const cards = [...(picker?.querySelectorAll<HTMLElement>('.tcard') ?? [])];
    (cards.find((card) => card.dataset.template === template) ?? cards[0])?.focus();
  }

  /** Un fallo al guardar se ve aunque se envíe con Intro desde arriba del formulario. */
  function showSaveError(text: string) {
    error = text;
    void tick().then(() => {
      submitButton?.scrollIntoView({ block: 'nearest' });
      errorNotice?.scrollIntoView({ block: 'nearest' });
    });
  }

  // La barra crece con el aviso y podría tapar el botón que lo provocó: con su alto ya medido, se aparta.
  $effect(() => {
    if (!barHeight || !untrack(() => error)) return;
    const focused = document.activeElement;
    if (focused && focused !== submitButton && focused.closest('.form')) focused.scrollIntoView({ block: 'nearest' });
  });

  /** El formulario desaparece con el botón que tenía el foco: lo recoge el que lo sustituye. */
  function keepFocus(button: HTMLElement) {
    void tick().then(() => {
      if (document.activeElement === document.body) button.focus();
    });
  }

  // Llegar desde la guía solo prepara el mismo formulario de alta.
  untrack(() => {
    if (botId === null && initialTemplate) {
      name = initialTemplate.name;
      applyTemplate(initialTemplate);
    }
  });

  function toggleCap(cap: string) {
    capabilities = capabilities.includes(cap) ? capabilities.filter((c) => c !== cap) : [...capabilities, cap];
  }

  /** Las capacidades con casilla en «Qué puede hacer». */
  const LISTED = [
    CAP_COORDINATION, CAP_DEV, CAP_WORKER, CAP_REVIEW, CAP_CHANNEL_POST, CAP_ATTACH_FILE, CAP_PAGE_PUBLISH, CAP_MEMORY, CAP_SKILLS,
    CAP_SECRETS, CAP_VAULT, CAP_LOCAL_NOTES, CAP_BACKGROUND, CAP_WEB, CAP_BROWSER, CAP_WORK_INBOX, CAP_BOT_DESIGN,
  ];

  function spec(): BotSpec {
    // Al crear no se concede nada que no se vea, como un complemento retirado mientras se rellenaba. Al editar, lo
    // que ya tenía y no sale aquí se queda como estaba.
    const shown = (cap: string) => LISTED.includes(cap) || usablePlugins.some((p) => pluginCap(p.id) === cap);
    return withSelectedEngine({
      name: name.trim(),
      template,
      is_front: isFront,
      model: model.trim() || undefined,
      // `''` vuelve al del motor.
      effort,
      personal_config: personalConfig,
      skip_welcome: !original && skipWelcome ? true : undefined,
      // Al editar, los ficheros se guardan aparte (put_bot_file) y solo si cambian.
      soul: original ? undefined : soul.trim() || undefined,
      instructions: original ? undefined : instructions.trim() || undefined,
      workdir: workdir.trim() || undefined,
      ...mascotToSave(baseBot?.mascot, opened, mascot),
      capabilities: original ? capabilities : capabilities.filter(shown),
    }, engine);
  }

  /** El editor ya no está: un guardado que acabe tarde no cambia lo que se está viendo. */
  let gone = false;
  onDestroy(() => (gone = true));
  onDestroy(() => clearTimeout(disarmTimer));

  async function openWelcome(bot: Bot) {
    saving = true;
    error = null;
    try {
      const opened = await store.openBot(bot, { welcome: true, cancelled: () => gone, beforeNavigate: () => (store.hold = null) });
      if (!opened) error = 'Agente creado. No se pudo abrir su chat.';
    } finally {
      saving = false;
    }
  }

  /** Alta enviada sin acuse: puede estar guardada aunque aquí se viera un error. */
  const own: { unconfirmed?: UnconfirmedCreation } = {};

  /** Da de alta el agente una sola vez. Sin valor: ya existía con otros datos y se ha avisado. */
  async function create(): Promise<Bot | undefined> {
    const wanted = spec();
    const { design } = session;
    if (drafted && design) {
      // omabotd apunta qué agente salió de cada propuesta: repetirlo tras un corte devuelve ese mismo.
      const bot = await store.saveAgent(null, wanted, undefined, undefined, (spec) => api.createDesignedBot(design.id, spec));
      if (!asAsked(bot, wanted)) store.saveNotice = `«${nameOf(bot)}» ya se había creado con esta propuesta, sin tus últimos cambios. Puedes hacerlos en su ficha.`;
      return bot;
    }
    // La de una propuesta sobrevive a salir y volver, como ella.
    const sent = drafted ? session : own;
    if (sent.unconfirmed) {
      // La lista compartida puede ser anterior al corte: decide una lectura nueva. Si falla, no se crea.
      const retry = retryCreation(sent.unconfirmed, await api.listBots(), wanted);
      if (retry.kind !== 'create') {
        sent.unconfirmed = undefined;
        if (!store.botById(retry.bot.id)) store.bots = mergeCreatedBot(store.bots, retry.bot, 'event');
        if (retry.kind === 'recovered') return retry.bot;
        const text = `«${nameOf(retry.bot)}» ya se creó antes del corte, sin tus últimos cambios. Puedes editarlo desde el equipo. Si quieres otro agente más con estos datos, vuelve a pulsar «Crear agente».`;
        if (gone) store.saveNotice = text;
        else showSaveError(text);
        return undefined;
      }
    }
    sent.unconfirmed = { beforeIds: new Set(store.bots.map((b) => b.id)), spec: wanted };
    // Al volver a la guía, sus eventos y la lectura estable mandan sobre un acuse tardío.
    const bot = onReturn ? await api.createBot(wanted) : await store.saveAgent(null, wanted);
    sent.unconfirmed = undefined;
    return bot;
  }

  /** Ya creado: activa las skills que se veían al pulsar, si la persona le dejó usarlas. */
  async function finishDraft(bot: Bot, skills: string[]) {
    drafted = undefined;
    if (gone) store.saveNotice = `${nameOf(bot)} ya está creado.`;
    try {
      if (skills.length) await api.setBotSkills(bot.id, skills);
    } catch (err) {
      store.saveNotice = `${nameOf(bot)} ya está creado, pero no se pudieron activar sus habilidades: ${err}. Actívalas en «Skills», al editarlo.`;
    } finally {
      session.reset();
    }
  }

  async function save(e: Event) {
    e.preventDefault();
    if (blocked || tab === 'files') return;
    if (created) return openWelcome(created);
    if (!name.trim()) {
      error = null;
      nameMissing = true;
      tab = 'general';
      await tick();
      nameInput?.focus();
      nameNotice?.scrollIntoView({ block: 'nearest' });
      return;
    }
    if (soulBytes > soulLimit || agentsBytes > agentsLimit) {
      showSaveError('El alma o las instrucciones pasan del tamaño máximo.');
      return;
    }
    saving = true;
    error = null;
    savedDraftNotice = '';
    const saved = name.trim();
    let fromDraft = false;
    try {
      if (original) {
        const soulFile = files[BOT_FILE_SOUL];
        const agentsFile = files[BOT_FILE_AGENTS];
        if (!store.connection.capabilities?.includes('bot_update_composite') || !baseBot || !soulFile || !agentsFile) {
          throw new Error('Actualiza el daemon antes de guardar. Tu borrador permanece abierto.');
        }
        const sentSoul = soul;
        const sentInstructions = instructions;
        const bot = await store.saveAgent(original.id, spec(), baseBot, {
          expected_soul: { exists: soulFile.exists, content: soulFile.content },
          expected_agents: { exists: agentsFile.exists, content: agentsFile.content },
          new_soul: sentSoul,
          new_agents: sentInstructions,
        });
        baseBot = structuredClone($state.snapshot(bot));
        wasFront = !!bot.is_front;
        opened = editable(lookFor(bot));
        mascot = { ...opened };
        if (sentSoul !== soulFile.content) files[BOT_FILE_SOUL] = { ...soulFile, exists: true, content: sentSoul };
        if (sentInstructions !== agentsFile.content) files[BOT_FILE_AGENTS] = { ...agentsFile, exists: true, content: sentInstructions };
        if (watchSt.dirty) await saveWatch();
        await saveRound(bot.id);
        await saveFallback(bot.id);
        await saveInjection(bot.id);
        if (!gone && phraseDraft) {
          savedDraftNotice = 'Cambios guardados. El borrador por frase sigue abierto en Historial.';
        } else if (!gone && leavingTo) { store.hold = null; store.view = leavingTo; }
        else if (!gone) { store.hold = null; await store.openBot(bot, { cancelled: () => gone }); }
      } else {
        const skills = drafted && capabilities.includes(CAP_SKILLS) ? [...drafted.skills] : [];
        if (drafted) {
          if (session.creating) return;
          fromDraft = session.creating = true;
        }
        const bot = await create();
        if (!bot) return;
        if (fromDraft) await finishDraft(bot, skills);
        if (onReturn) {
          store.hold = null;
          if (!gone) onReturn();
          return;
        }
        // El alta ya está confirmada aunque aún falte el directo de bienvenida.
        created = bot;
        if (!gone) await openWelcome(bot);
      }
    } catch (err) {
      reportSaveFailure(
        { gone, creating: !original, name: saved, err },
        { editor: showSaveError, anywhere: (text) => (store.saveNotice = text) },
      );
    } finally {
      saving = false;
      if (fromDraft) session.creating = false;
    }
  }

  function armDelete(on: boolean) {
    clearTimeout(disarmTimer);
    armedDelete = on;
    if (on) disarmTimer = setTimeout(() => (armedDelete = false), 4000);
  }

  // Retirado durante un corte, su `bot_deleted` no llega: la lista releída al reconectar lo dice, y
  // la ficha se cierra como la cierra ese evento.
  $effect(() => {
    if (original && store.connected && store.teamLoad === 'ready' && !live) {
      store.hold = null;
      store.view = { kind: 'chat' };
    }
  });

  async function remove() {
    if (!original || blocked) return;
    if (!armedDelete) return armDelete(true);
    armDelete(false);
    if (missingSuccessor(wasFront, successor, others)) {
      showSaveError('Elige antes quién pasa a ser el principal.');
      return;
    }
    const { id } = original;
    const newFront = wasFront ? successor : undefined;
    deleting = true;
    error = null;
    try {
      const result = await removeAgent(id, {
        remove: () => api.deleteBot(id, newFront),
        connected: () => store.connected,
        listBots: api.listBots,
      });
      if (result.kind === 'removed') {
        if (result.bots && store.botById(id)) store.bots = teamWithout(id, store.bots, result.bots);
        if (!gone) store.view = { kind: 'chat' };
      } else if (store.botById(id)) {
        // Si ya no está en la lista, se retiró aunque la respuesta se perdiera: no hay error que contar.
        reportRemovalFailure(
          { gone, connected: store.connected, name: nameOf(original), err: result.err },
          { editor: showSaveError, anywhere: (text) => (store.saveNotice = text) },
        );
      }
    } finally {
      deleting = false;
    }
  }

  /** Mantener pulsado Intro repite el clic: armaría y confirmaría con una sola pulsación. */
  function ignoreRepeat(e: KeyboardEvent) {
    if (e.repeat && e.key === 'Enter') e.preventDefault();
  }

  function blockWhileSaving(event: Event) {
    if (!saving || (event instanceof KeyboardEvent && event.key === 'Tab')) return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

{#snippet shield()}
  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3l8 3v5c0 5-4 8-8 10-4-2-8-5-8-10V6z" /></svg>
{/snippet}

{#snippet sectionHead(title: string, hint = '')}
  <div class="section-head">
    <h2>{title}</h2>
    {#if hint}<p>{hint}</p>{/if}
  </div>
{/snippet}

{#snippet toggle(checked: boolean, onchange: () => void, label: string, hint: string, disabled = false)}
  <label class="toggle" class:disabled>
    <input type="checkbox" {checked} {onchange} disabled={disabled || saving} />
    <span class="switch" aria-hidden="true"></span>
    <span class="tl">
      <span class="pname">{label}</span>
      <small class="hint">{hint}</small>
    </span>
  </label>
{/snippet}

{#snippet fileTab(file: string, what: string, placeholder: string, bytes: number, limit: number, rows: number)}
  <section class="card">
    <label class="field">
      <span>{file}</span>
      {#if file === BOT_FILE_SOUL}
        <textarea class="textarea mono-ish" {rows} bind:value={soul} {placeholder} readonly={saving}></textarea>
      {:else}
        <textarea class="textarea mono-ish" {rows} bind:value={instructions} {placeholder} readonly={saving}></textarea>
      {/if}
      <small class:over={bytes > limit}>
        {what} Markdown libre · {(bytes / 1024).toFixed(1)} de {limit / 1024} KiB
      </small>
    </label>
    {#if files[file]}
      <p class="hint path">
        En disco: <code>{files[file].path}</code>. Si lo cambias a mano, vale desde su siguiente mensaje.
      </p>
    {:else if !original}
      <p class="hint path">Se guardará como <code>{file}</code> en el workspace del agente.</p>
    {/if}
  </section>
{/snippet}

{#if created}
  <form class="page" onsubmit={save}>
    <div class="page-inner">
      <h1>{nameOf(created)}</h1>
      {#if error}
        <p class="result bad" role="alert">{error}</p>
      {/if}
      <button type="submit" class="btn primary" aria-disabled={blocked} use:keepFocus>
        {saving ? 'Abriendo chat…' : 'Reintentar abrir el chat'}
      </button>
    </div>
  </form>
{:else if step === 'pick'}
  <div class="page" bind:this={picker}>
    <div class="page-inner">
      <header>
        <div>
          <h1>{canDraft ? 'Nuevo agente' : 'Nuevo agente desde plantilla'}</h1>
          {#if !canDraft}
            <p class="lede">Elige una plantilla o empieza en blanco. La plantilla solo rellena el formulario: después podrás cambiarlo todo (nombre, mascota, motor, alma, instrucciones y capacidades).</p>
          {/if}
        </div>
      </header>

      {#if canDraft}
        <BotFromPhrase {session} blank={BLANK} {error} saving={saving || session.creating}
          onCreate={() => { if (applyDraft()) void save(new Event('submit')); }}
          onDetails={() => { if (applyDraft()) step = 'form'; }}
          onTemplate={applyTemplate} />
      {/if}

      {#if !canDraft || !session.proposal}
      {#if canDesignBots && !onReturn}<DesignerInvite phrase={session.phrase} />{/if}
      {#if canDraft || canDesignBots}<h2 class="or">O parte de una plantilla</h2>{/if}
      <div class="tgroup">
        <div class="tgrid">
          <button type="button" class="tcard blank" onclick={() => applyTemplate(null)}>
            <Mascot {...BLANK} state="idle" size={76} pad={4} />
            <span class="tname">En blanco</span>
            <span class="tblurb">Sin alma ni instrucciones: lo escribes tú</span>
          </button>
          {#if !onReturn && store.connection.capabilities?.includes(AGENT_IMPORT_CAPABILITY)}
            <button type="button" class="tcard blank" data-import onclick={() => (store.view = { kind: 'import' })}>
              <svg class="bring" viewBox="0 0 24 24" aria-hidden="true"><path d="M10 4H5v16h5M20 12H10m4-4-4 4 4 4" /></svg>
              <span class="tname">Traer un agente</span>
              <span class="tblurb">Ya lo tienes en OpenClaw o en Hermes</span>
            </button>
          {/if}
        </div>
      </div>
      {#each templates.groups as g (g.id)}
        {@const list = templates.list.filter((t) => t.group === g.id)}
        {#if list.length}
          <div class="tgroup">
            <h2>{g.name}</h2>
            <div class="tgrid">
              {#each list as t (t.id)}
                <button type="button" class="tcard" data-template={t.id} style:--c={t.mascot.color} onclick={() => applyTemplate(t)}>
                  <Mascot {...normalizeShape(t.mascot)} color={t.mascot.color} state="idle" size={76} pad={4} />
                  <span class="tname">{t.name}</span>
                  <span class="tblurb">{t.blurb}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}
      {:else}
        <p class="hint">Este omabotd no tiene catálogo de plantillas: empieza en blanco.</p>
      {/each}

      <div class="actions">
        <span class="spacer"></span>
        <button type="button" class="btn" onclick={() => onReturn ? onReturn() : (store.view = { kind: 'chat' })}>{onReturn ? 'Volver al equipo' : 'Cancelar'}</button>
      </div>
      {/if}
    </div>
  </div>
{:else}
<form class="page" onsubmit={save} aria-busy={saving} onkeydowncapture={blockWhileSaving} onpointerdowncapture={blockWhileSaving} onclickcapture={blockWhileSaving} onbeforeinputcapture={blockWhileSaving}>
  {#if fileState === 'loading'}<p role="status">Cargando la ficha y sus archivos…</p>{/if}
  {#if fileState === 'error'}
    <p role="alert">{fileError}</p>
    {#if original}<button type="button" onclick={() => loadFiles(original.id)}>Reintentar</button><button type="button" onclick={() => cancel(original)}>Cerrar ficha</button>{/if}
  {/if}
  <fieldset class="history-lock" disabled={applyingHistory || fileState !== 'ready'}>
  <div class="page-inner">
    <header>
      <div>
        <h1>{original ? (tab === 'files' ? `Ficheros de ${nameOf(original)}` : `Editar a ${nameOf(original)}`) : 'Nuevo agente'}</h1>
        <p class="lede">
          {#if tab === 'files'}
            Ficheros, adjuntos y enlaces de este agente.
          {:else if original}
            Cambia su aspecto, su motor, su forma de ser o lo que puede hacer. Su historial se conserva.
          {:else}
            {drafted ? (session.design ? `Propuesta de ${designer ? nameOf(designer) : 'otro agente'}` : 'De tu frase') : templateLabel ? `Plantilla «${templateLabel}»` : 'En blanco'}: todo lo de abajo es editable.
            <button type="button" class="link" onclick={backToPick}>{drafted ? 'Volver a la propuesta' : 'Elegir otra plantilla'}</button>
          {/if}
        </p>
      </div>
      {#if tab === 'files' && original}
        <button type="button" class="btn" onclick={() => store.openBot(original)}>Volver al chat</button>
      {/if}
    </header>
    {#if savedDraftNotice}<p role="status">{savedDraftNotice}</p>{/if}

    <div class="layout" class:library-layout={tab === 'files'}>
      {#if tab !== 'files'}
        <!-- Vista previa en directo -->
        <div class="preview card">
          <div class="stage" style:--c={mascot.color}>
            <Mascot {...mascot} state={previewState} size={200} pad={14} />
          </div>
          <div class="pv-id">
            <span class="pv-name">{name.trim() || 'Sin nombre'}</span>
            <span class="pv-role">{isFront ? 'Principal' : (templateLabel ?? 'Agente')}</span>
            {#if templateById(template)?.blurb}<span class="pv-blurb">{templateById(template)?.blurb}</span>{/if}
          </div>
          <div class="chipset states" role="group" aria-label="Probar estados">
            {#each PREVIEW_STATES as [st, label] (st)}
              <button type="button" aria-pressed={previewState === st} onclick={() => (previewState = st)}>{label}</button>
            {/each}
          </div>
        </div>
      {/if}

      <div class="form" style:--bar="{barHeight}px">
        <div class="tabs" role="tablist" aria-label="Secciones">
          <button type="button" role="tab" aria-selected={tab === 'general'} onclick={() => (tab = 'general')}>General</button>
          <button type="button" role="tab" aria-selected={tab === 'soul'} onclick={() => (tab = 'soul')}>
            Alma <span class="file">SOUL.md</span>
          </button>
          <button type="button" role="tab" aria-selected={tab === 'agents'} onclick={() => (tab = 'agents')}>
            Instrucciones <span class="file">AGENTS.md</span>
          </button>
          {#if original}
            <button type="button" role="tab" aria-selected={tab === 'memory'} onclick={() => (tab = 'memory')}>
              Memoria <span class="file">MEMORY.md</span>
            </button>
            <button type="button" role="tab" aria-selected={tab === 'skills'} onclick={() => (tab = 'skills')}>
              Skills
            </button>
            <button type="button" role="tab" aria-selected={tab === 'files'} onclick={() => (tab = 'files')}>
              Ficheros
            </button>
            <button type="button" role="tab" aria-selected={tab === 'permissions'} onclick={() => (tab = 'permissions')}>
              Permisos
            </button>
            <button type="button" role="tab" aria-selected={tab === 'secrets'} onclick={() => (tab = 'secrets')}>
              Secretos
            </button>
            <button type="button" role="tab" aria-selected={tab === 'history'} onclick={() => (tab = 'history')}>
              Historial
              {#if pendingProposals}<span class="pending" title="Cambios propuestos pendientes">{pendingProposals}</span>{/if}
            </button>
          {/if}
        </div>

        {#if original}
          {#key original.id}
            <div hidden={tab !== 'history'}>
              <BotEditPhrase botId={original.id} disabled={unsaved || blocked} readonly={saving} onDraftChange={updatePhraseDraft} />
            </div>
          {/key}
        {/if}
        {#if tab === 'history' && original}
          {#key original.id}
            <BotHistory botId={original.id} dirty={unsaved || blocked} onApplied={applied} onApplying={(value) => applyingHistory = value} />
          {/key}
        {:else if tab === 'permissions' && original}
          <PermissionsTab botId={original.id} botName={name.trim() || nameOf(original)} developer={isDeveloper(original)} engine={engineEntry?.id ?? engine} />
          <ApprovalStats front={store.front?.name} />
        {:else if tab === 'secrets' && original}
          <SecretsTab
            botId={original.id}
            botName={name.trim() || nameOf(original)}
            canAsk={capabilities.includes(CAP_SECRETS)}
            onEnable={() => {
              if (!capabilities.includes(CAP_SECRETS)) toggleCap(CAP_SECRETS);
            }}
          />
        {:else if tab === 'files' && original}
          {#await import('./BotLibraryTab.svelte') then { default: BotLibraryTab }}
            <BotLibraryTab botId={original.id} />
          {:catch}
            <p role="alert">No se pudo cargar la biblioteca.</p>
          {/await}
        {:else if tab === 'skills' && original}
          <SkillsTab
            botId={original.id}
            botName={name.trim() || nameOf(original)}
            canRead={capabilities.includes(CAP_SKILLS)}
            onEnable={() => {
              if (!capabilities.includes(CAP_SKILLS)) toggleCap(CAP_SKILLS);
            }}
          />
        {:else if tab === 'memory' && original}
          <MemoryTab
            botId={original.id}
            botName={name.trim() || nameOf(original)}
            canRemember={capabilities.includes(CAP_MEMORY)}
            onEnable={() => {
              if (!capabilities.includes(CAP_MEMORY)) toggleCap(CAP_MEMORY);
            }}
          />
        {:else if tab === 'soul'}
          {@render fileTab(
            BOT_FILE_SOUL,
            'Cómo es: voz, tono y forma de ser.',
            'Hablas claro y con calma…',
            soulBytes,
            soulLimit,
            14,
          )}
        {:else if tab === 'agents'}
          {@render fileTab(
            BOT_FILE_AGENTS,
            'Qué hace y con qué reglas trabaja.',
            '- Resume al final qué has hecho.\n- Pregunta antes de borrar nada.',
            agentsBytes,
            agentsLimit,
            18,
          )}
          {#if capabilities.includes(CAP_REVIEW) && templates.reviewRules.length}
            <!-- Reglas de revisión listas (#412): se meten en AGENTS.md entre marcas. -->
            <section class="card review-rules">
              <span class="label">Reglas de revisión listas</span>
              <p class="hint">
                Marca las que quieras que siga al revisar PR: se añaden al final de AGENTS.md, entre marcas, para poder
                quitarlas o actualizarlas después. Puedes retocarlas como el resto del texto; se guardan con «Guardar
                cambios».
              </p>
              <ul class="rules">
                {#each templates.reviewRules as r (r.id)}
                  {@const v = ruleSetVersion(instructions, r.id)}
                  <li>
                    <label class="check">
                      <input
                        type="checkbox"
                        disabled={saving}
                        checked={v !== null}
                        onchange={() =>
                          (instructions = v === null ? addRuleSet(instructions, r) : removeRuleSet(instructions, r.id))}
                      />
                      <strong>{r.name}</strong>
                    </label>
                    <small class="hint">{r.blurb}</small>
                    {#if v !== null && v < r.version}
                      <button type="button" class="link" onclick={() => (instructions = addRuleSet(instructions, r))}
                        >Actualizar a la v{r.version}</button
                      >
                    {/if}
                  </li>
                {/each}
              </ul>
            </section>
          {/if}
        {:else}
        <section class="card">
          {@render sectionHead('Identidad', 'Cómo se llama y qué sitio ocupa en el equipo.')}
          <div class="grid2">
          <div class="field">
            <label class="field">
              <span>Nombre</span>
              <!-- svelte-ignore a11y_autofocus -->
              <input class="input" bind:this={nameInput} bind:value={name} oninput={() => (nameMissing = false)} maxlength="40" readonly={saving}
                placeholder="Pixel, Agenda, Brújula…" autofocus={!original}
                aria-invalid={nameMissing ? 'true' : undefined} aria-describedby={nameMissing ? 'agent-name-error' : undefined} />
            </label>
            {#if nameMissing}<p id="agent-name-error" class="result bad name-error" role="alert" bind:this={nameNotice}>Ponle un nombre.</p>{/if}
          </div>
          <div class="field">
            <span class="label">Posición</span>
            {@render toggle(
              isFront,
              () => (isFront = !isFront),
              'Interlocutor principal',
              wasFront
                ? 'Atiende #general. Para cambiarlo, marca otro agente como principal.'
                : `Atiende #general en lugar de ${currentFront ? nameOf(currentFront) : 'el actual'}. Solo hay uno.`,
              wasFront,
            )}
            {#if !original}
              {@render toggle(
                skipWelcome,
                () => (skipWelcome = !skipWelcome),
                'Omitir la presentación',
                'Crea el agente sin saludo ni formulario y sin llamar al motor.',
              )}
            {/if}
            {#if suggestCoordination}
              <p class="hint suggest">
                No puede coordinar al equipo.
                <button type="button" class="link" onclick={() => toggleCap(CAP_COORDINATION)}>Darle también «Coordinar al equipo»</button>
              </p>
            {/if}
          </div>
          </div>
        </section>

        <MascotEditor bind:look={mascot} disabled={saving} />

        <section class="card">
          {@render sectionHead('IA', 'Con qué motor piensa y cuánto se lo piensa.')}
          <div class="grid2">
          <label class="field">
            <span>Motor</span>
            <select class="select" bind:value={engine} disabled={saving}>
              <option value="default">Predeterminado{catalog ? ` (${catalog.default_engine})` : ''}</option>
              {#each catalog?.engines ?? [] as e (e.id)}
                <option value={e.id}>{engineOption(e)}</option>
              {/each}
              {#if catalog && engine !== 'default' && !catalog.engines.some((e) => e.id === engine)}
                <option value={engine}>{engine}</option>
              {/if}
            </select>
            {#if !catalog}
              <small>{store.enginesLoading ? 'Buscando motores…' : 'Catálogo no disponible.'}</small>
            {:else if engineEntry}
              {@const st = engineStatus(engineEntry.status, engineEntry.personal_session_only)}
              <small>
                <span class="pill {st.cls}">{st.text}</span>
                {#if st.cls !== 'ok'}
                  · <button type="button" class="link" onclick={() => (store.view = { kind: 'models' })}>configúralo en Modelos</button>
                {/if}
              </small>
              {#if engineEntry.id === 'hermes'}
                <small>Tiene memoria externa: la propia de Hermes, que omaBOT no copia ni muestra.</small>
              {/if}
            {/if}
          </label>
          <label class="field">
            <span>Modelo</span>
            <input class="input mono" bind:value={model} list="agent-models" placeholder="El del motor" readonly={saving} />
            <datalist id="agent-models">
              {#each models as m (m.id)}
                <option value={m.id}>{m.display_name}</option>
              {/each}
            </datalist>
            <small>{models.length ? `${models.length} modelos conocidos; también puedes escribir uno.` : 'Escribe el identificador del modelo o déjalo vacío.'}</small>
          </label>
          <label class="field">
            <span>Esfuerzo de razonamiento</span>
            <select class="select" bind:value={effort} disabled={saving}>
              <option value="">El del motor</option>
              {#each EFFORT_LEVELS as level (level)}
                <option value={level}>{EFFORT_LABELS[level]}</option>
              {/each}
            </select>
            <small>
              Cuánto piensa antes de responder. Más esfuerzo, más lento y caro. Puedes cambiarlo para un solo mensaje
              desde el chat. Los motores que no lo admiten lo ignoran y lo avisan en el turno.
            </small>
          </label>
          {#if isolable}
            <div class="field">
              {@render toggle(
                personalConfig,
                () => (personalConfig = !personalConfig),
                'Usar mi configuración personal de la CLI',
                personalConfig
                  ? 'Su CLI carga tus ajustes, hooks, servidores MCP, skills y CLAUDE.md/AGENTS.md globales. Útil si lo has preparado para él; si no, mejor apagado.'
                  : 'Aislado: su CLI usa una carpeta propia con solo tu inicio de sesión, sin tus ajustes, hooks, MCP, skills ni instrucciones globales. Al cambiarlo empieza conversaciones nuevas.',
              )}
            </div>
          {/if}
          </div>
        </section>

        {#if fallback}
          <section class="card">
            {@render sectionHead('Si se agota la cuota', 'Qué hace cuando su IA no puede seguir.')}
            <p>Primero se intenta {engineEntry?.display_name ?? engine}{model ? ` (${model})` : ''}. Los respaldos se prueban en el orden indicado.</p>
            {#if fallback.quota_only !== undefined}
              <div class="caps">
                {@render toggle(
                  quotaOnly,
                  () => (quotaOnly = !quotaOnly),
                  'Relevo solo por cuota',
                  'Un único intento en otra sesión con el contexto reciente. Si ya pudo haber acciones, se detiene. Al cambiar de modo se sustituye la configuración de respaldo.',
                )}
              </div>
            {/if}
            {#if quotaOnly}
              <label class="field">
                <span>Motor auxiliar si se agota la cuota</span>
                <select class="select" bind:value={auxiliary} disabled={saving}>
                  <option value="">Ninguno</option>
                  {#each candidates as candidate (candidate.id)}
                    <option value={candidate.id} disabled={!candidate.available && candidate.status.state !== 'unchecked'}>{engineOption(candidate)}</option>
                  {/each}
                  {#if auxiliary && !candidates.some((e) => e.id === auxiliary)}
                    <option value={auxiliary}>{auxiliary} (revisar)</option>
                  {/if}
                </select>
                <small>
                  El proveedor elegido recibe el encargo y su contexto. El motor principal se conserva.
                  Los errores de acceso, permisos o facturación no activan el relevo. Si el auxiliar
                  no puede aplicar las reglas del agente, el turno se detiene.
                  Para usar Codex elige Codex (app-server), que pide permisos a omaBOT.
                  Los motores sin instalar, sin acceso o con errores se preparan en Modelos.
                </small>
              </label>
            {:else}
              <label class="field">
                <span>Motores de respaldo</span>
                <input
                  class="input mono"
                  bind:value={fallbackText}
                  readonly={saving}
                  placeholder="codex, ollama:qwen3 (opcional)"
                />
                <small>
                  En orden, separados por comas (<code>motor</code> o <code>motor:modelo</code>). Si su motor llega al
                  límite de uso o falla la cuenta, el turno sigue una vez en el siguiente que sirva, en sesión nueva, y lo
                  avisa en el canal. Nunca después de usar herramientas.
                </small>
              </label>
              {#if desired.engines.length}
                <ol aria-label="Orden de los motores de respaldo">
                  {#each desired.engines as entry, index (index)}
                    <li>
                      <span>{entry}</span>
                      <button type="button" disabled={index === 0} aria-label={`Subir ${entry}`} onclick={() => moveFallbackAt(index, -1)}>Subir</button>
                      <button type="button" disabled={index === desired.engines.length - 1} aria-label={`Bajar ${entry}`} onclick={() => moveFallbackAt(index, 1)}>Bajar</button>
                    </li>
                  {/each}
                </ol>
              {/if}
              <div class="caps">
                {@render toggle(
                  fallbackWait,
                  () => (fallbackWait = !fallbackWait),
                  'Esperar al reinicio en vez de cambiar',
                  'Ante un límite de uso espera a que se reinicie, como sin respaldo. Si falla la cuenta (credenciales, facturación, cuota), cambia igual.',
                  desired.engines.length === 0,
                )}
              </div>
            {/if}
          </section>
        {/if}

        {#if injection}
          <section class="card">
            {@render sectionHead('Contenido externo', 'Cómo trata lo que llega de fuera del equipo.')}
            <div class="caps">
              {@render toggle(
                injectionBlock,
                () => (injectionBlock = !injectionBlock),
                'Bloquear inyecciones claras',
                'Lo que entra de fuera (issues, comentarios, otros bots) pasa por un escáner. Por defecto, lo sospechoso le llega cercado como dato con un aviso; así, lo que tiene confianza alta no le llega y queda en la línea de tiempo.',
                false,
              )}
            </div>
          </section>
        {/if}

        <section class="card">
          {@render sectionHead('Dónde trabaja')}
          <label class="field">
            <span>Directorio de trabajo</span>
            <input class="input mono" bind:value={workdir} placeholder="~/Documentos/proyecto (opcional)" readonly={saving} />
            <small>Carpeta local donde trabaja con ficheros. Es opcional si solo usarás el chat; si la indicas, tiene que existir.</small>
          </label>
        </section>

        <section class="card">
          {@render sectionHead('Qué puede hacer', 'Elige qué herramientas tiene. Puedes cambiarlas cuando quieras.')}
          <div class="caps grid">
            <span class="cap-group">En el equipo</span>
            {@render toggle(
              capabilities.includes(CAP_COORDINATION),
              () => toggleCap(CAP_COORDINATION),
              'Coordinar al equipo',
              'Puede repartir trabajo y preguntar a otros agentes.',
            )}
            {@render toggle(
              capabilities.includes(CAP_DEV),
              () => toggleCap(CAP_DEV),
              'Programar tareas',
              'Confirma, empuja y abre el PR de la tarea que le asignen, siempre en su carpeta de trabajo. Nunca fusiona.',
            )}
            {@render toggle(
              capabilities.includes(CAP_WORKER) || capabilities.includes(CAP_DEV),
              () => toggleCap(CAP_WORKER),
              'Informar de sus encargos',
              capabilities.includes(CAP_DEV)
                ? 'Incluido al programar: cierra cada encargo con un informe y puede preguntar al Coordinador.'
                : 'Cierra cada tarea que le encargue el Coordinador con un informe y puede preguntarle cuando le falte algo.',
              capabilities.includes(CAP_DEV),
            )}
            {@render toggle(
              capabilities.includes(CAP_REVIEW),
              () => toggleCap(CAP_REVIEW),
              'Revisar PR',
              'Lee los cambios y las comprobaciones del PR de otro agente y publica su revisión con su complemento: comenta o pide cambios. Nunca aprueba ni fusiona.',
            )}
            {@render toggle(
              capabilities.includes(CAP_CHANNEL_POST),
              () => toggleCap(CAP_CHANNEL_POST),
              'Escribir en canales',
              'Publica mensajes por su cuenta en los canales de omaBOT, sin que se lo pidas cada vez.',
            )}
            <span class="cap-group">Ficheros y memoria</span>
            {@render toggle(
              capabilities.includes(CAP_ATTACH_FILE) || capabilities.includes(CAP_COORDINATION),
              () => toggleCap(CAP_ATTACH_FILE),
              'Adjuntar ficheros',
              capabilities.includes(CAP_COORDINATION)
                ? 'Incluido al coordinar: adjunta a sus respuestas ficheros de su directorio.'
                : 'Puede adjuntar a sus respuestas ficheros de su directorio de trabajo.',
              capabilities.includes(CAP_COORDINATION),
            )}
            {@render toggle(
              capabilities.includes(CAP_PAGE_PUBLISH),
              () => toggleCap(CAP_PAGE_PUBLISH),
              'Publicar páginas',
              'Publica páginas Markdown en sus canales y actualiza las que ha creado. Se conservan las versiones anteriores.',
            )}
            {@render toggle(
              capabilities.includes(CAP_WORK_INBOX),
              () => toggleCap(CAP_WORK_INBOX),
              'Rellenar tu bandeja de trabajo',
              'Sustituye la lista completa de tareas de su bandeja por la que obtiene de su origen.',
            )}
            {#if canDesignBots || original?.capabilities?.includes(CAP_BOT_DESIGN)}
              {@render toggle(
                capabilities.includes(CAP_BOT_DESIGN),
                () => toggleCap(CAP_BOT_DESIGN),
                'Proponerte agentes nuevos',
                designNote({ capabilities }),
              )}
            {/if}
            {@render toggle(
              capabilities.includes(CAP_MEMORY),
              () => toggleCap(CAP_MEMORY),
              'Recordar cosas',
              'Apunta, consulta y olvida entradas de su propia memoria, y te propone qué añadir a «Sobre ti». Tú las ves y decides.',
            )}
            {@render toggle(
              capabilities.includes(CAP_SKILLS),
              () => toggleCap(CAP_SKILLS),
              'Usar skills',
              'Carga las skills que le actives cuando las necesita y te propone guardar como skill lo que le ha funcionado. Nada se guarda sin que lo aceptes.',
            )}
            <span class="cap-group sensitive">{@render shield()}Acceso delicado: claves y datos tuyos</span>
            {@render toggle(
              capabilities.includes(CAP_SECRETS),
              () => toggleCap(CAP_SECRETS),
              'Pedir secretos',
              'Te pide claves con una tarjeta privada: lo que escribes va directo al llavero y él solo ve el nombre de la variable. Las revocas en «Secretos».',
            )}
            {@render toggle(
              capabilities.includes(CAP_VAULT),
              () => toggleCap(CAP_VAULT),
              'Usar la bóveda de logins',
              'Puede pedir el uso de un login por sitio sin ver su valor. Tú apruebas cada uso salvo concesión explícita en Bóveda.',
            )}
            {@render toggle(
              capabilities.includes(CAP_LOCAL_NOTES),
              () => toggleCap(CAP_LOCAL_NOTES),
              'Consultar notas locales',
              'Lee bloques Markdown de la bóveda configurada en el daemon. Las rutas quedan bajo esa raíz, no se siguen enlaces simbólicos y el contenido se marca como no fiable.',
            )}
            <span class="cap-group">Herramientas</span>
            {@render toggle(
              capabilities.includes(CAP_BACKGROUND),
              () => toggleCap(CAP_BACKGROUND),
              'Órdenes largas en segundo plano',
              'Lanza un build o unos tests largos y sigue con lo suyo: cuando terminan, le despierta el resultado. Pasan por el suelo de seguridad y por sus reglas, con plazo.',
            )}
            {@render toggle(
              capabilities.includes(CAP_WEB),
              () => toggleCap(CAP_WEB),
              'Investigar en la web',
              'Busca y lee páginas públicas con citas. Los textos externos se tratan como no fiables.',
            )}
            {@render toggle(
              capabilities.includes(CAP_BROWSER),
              () => toggleCap(CAP_BROWSER),
              'Navegador aislado',
              'Usa un perfil propio en Chromium, limitado a los dominios que permita el servicio de omaBOT. Los formularios se aprueban uno a uno.',
            )}
            {#if usablePlugins.length}<span class="cap-group">Complementos</span>{/if}
            {#each usablePlugins as p (p.id)}
              {@render toggle(
                capabilities.includes(pluginCap(p.id)),
                () => toggleCap(pluginCap(p.id)),
                p.display_name,
                [p.identity ? `@${p.identity}` : '', p.enabled ? '' : 'desactivado'].filter(Boolean).join(' · ') || 'Complemento',
              )}
            {/each}
          </div>
          {#if drafted?.skills.length}
            <p class="hint">Habilidades de tu propuesta: {drafted.skills.join(', ')}. {capabilities.includes(CAP_SKILLS) ? 'Se activarán al crearlo.' : 'Se activarán si marcas «Usar skills».'}</p>
          {/if}
          {#if usablePlugins.length}
            <small class="hint">Con el complemento, el agente abre issues y PR, etiqueta y asigna con su identidad. Fusionar PR siempre es cosa tuya.</small>
          {:else}
            <p class="hint">
              Sin complementos todavía.
              <button type="button" class="link" onclick={() => (store.view = { kind: 'plugins' })}>Conecta GitHub o Gitea</button>
            </p>
          {/if}
        </section>
        {/if}

        {#if round && tab === 'general'}
          <!-- Rondas (#219): el daemon mira el equipo sin gastar turnos y solo despierta al
               agente, en solo lectura, si hay algo nuevo. -->
          <section class="card">
            {@render sectionHead('Rondas')}
            <div class="caps">
              {@render toggle(
                roundOn,
                () => (roundOn = !roundOn),
                'Salir de ronda',
                'Cada cierto tiempo mira tareas, PR y preguntas. Si hay algo nuevo, lo revisa sin poder cambiar nada y te avisa o te propone algo; si no, calla.',
              )}
            </div>
            <div class="grid2 rounds">
              <label class="field">
                <span>Cada (minutos)</span>
                <input class="input" type="number" min={MIN_ROUND_INTERVAL_MIN} max={MAX_ROUND_INTERVAL_MIN} step="5" bind:value={roundEvery} disabled={!roundOn} readonly={saving} />
              </label>
              <div class="field">
                <span>Entre</span>
                <span class="hours">
                  <input class="input" type="time" bind:value={roundFrom} disabled={!roundOn} readonly={saving} />
                  <span>y</span>
                  <input class="input" type="time" bind:value={roundTo} disabled={!roundOn} readonly={saving} />
                </span>
              </div>
            </div>
            <small class="hint">
              {#if liveRound?.last_outcome && liveRound.last_check_ms}
                Última: {new Date(liveRound.last_check_ms).toLocaleString('es-ES', { weekday: 'short', hour: '2-digit', minute: '2-digit' })}
                · {ROUND_OUTCOME_LABELS[liveRound.last_outcome]}.
              {:else}
                Todavía no ha salido de ronda.
              {/if}
            </small>
            <label class="field watch">
              <span>Qué vigilar además (RONDA.md)</span>
              <textarea
                class="textarea mono-ish"
                rows="5"
                bind:value={watchText}
                readonly={saving}
                oninput={() => (watchSaved = false)}
                placeholder={'- Que la CI de main siga en verde.\n- PR de más de dos días sin revisar.'}
              ></textarea>
              <small class:over={watchBytes > MAX_ROUND_FILE_BYTES}>
                Lo lee en cada ronda, aunque no haya señales nuevas. Vacío: solo las señales de omaBOT ·
                {(watchBytes / 1024).toFixed(1)} de {MAX_ROUND_FILE_BYTES / 1024} KiB
              </small>
            </label>
            {#if watchConflict || (watchSt.outdated && watchSt.dirty)}
              <p class="result warn" role="alert">
                RONDA.md ha cambiado fuera desde que lo abriste.
                <button type="button" class="link" onclick={reloadWatch}>Cargar el de ahora</button>
                ·
                <button type="button" class="link" disabled={watchBusy || !store.connected} onclick={() => saveWatchNow(true)}
                  >Guardar el mío igualmente</button
                >
              </p>
            {/if}
            <p class="hint path">
              En disco: <code>{round.watch_path}</code>. Tus agentes no pueden escribirlo desde un turno: es una ruta
              protegida.
            </p>
            <div class="round-actions">
              <button
                type="button"
                class="btn"
                disabled={!watchSt.dirty || watchBusy || watchBytes > MAX_ROUND_FILE_BYTES || !store.connected}
                onclick={() => saveWatchNow(false)}
              >
                {watchBusy ? 'Guardando…' : 'Guardar RONDA.md'}
              </button>
              {#if watchSaved && !watchSt.dirty}<span class="result ok" role="status">Guardado.</span>{/if}
              <span class="spacer"></span>
              <button type="button" class="btn round-now" disabled={roundBusy || !store.connected || roundDirty} onclick={roundNow}>
                {roundBusy ? 'Saliendo…' : 'Ronda ahora'}
              </button>
            </div>
          </section>
        {/if}

        {#if tab === 'general' && original && (!wasFront || others.length)}
          <section class="card danger-zone" aria-labelledby="danger-title">
            <div class="section-head">
              <h2 id="danger-title">Retirar a {nameOf(original)}</h2>
              <p>{wasFront ? 'Antes, elige quién atiende #general en su lugar.' : 'Deja de estar en el equipo. Se confirma con una segunda pulsación.'}</p>
            </div>
            <div class="actions">
            {#if original && !wasFront}
              <button type="button" class="btn danger" class:armed={armedDelete} aria-disabled={blocked} onkeydown={ignoreRepeat} onclick={remove}>
                {deleting ? 'Retirando…' : armedDelete ? `¿Seguro? Pulsa otra vez` : 'Retirar del equipo'}
              </button>
            {:else if original && others.length}
              <!-- El principal solo se retira si otro ocupa su puesto. -->
              <label class="successor">
                <span>Nuevo principal</span>
                <select class="select" bind:value={successor} disabled={saving}>
                  {#each others as b (b.id)}
                    <option value={b.id}>{nameOf(b)}</option>
                  {/each}
                </select>
              </label>
              <button type="button" class="btn danger" class:armed={armedDelete} aria-disabled={blocked} onkeydown={ignoreRepeat} onclick={remove}>
                {deleting ? 'Retirando…' : armedDelete ? `¿Seguro? Pulsa otra vez` : 'Retirar y pasarle el puesto'}
              </button>
            {/if}
            </div>
          </section>
        {/if}

        <!-- Memoria, permisos y demás pestañas guardan por su cuenta: ahí la barra solo sale si falta algo del formulario. -->
        {#if tab !== 'files' && (!original || unsaved || saving || error || ['general', 'soul', 'agents'].includes(tab))}
          <div class="save-bar" bind:offsetHeight={barHeight}>
            {#if error}
              <p class="result bad" role="alert" bind:this={errorNotice}>{error}</p>
            {/if}
          <div class="actions">
            {#if original && fileState === 'ready'}
              <span class="saved" class:dirty={unsaved} role="status">
                {unsaved ? 'Tienes cambios sin guardar' : 'Todo guardado'}
              </span>
            {/if}
            <span class="spacer"></span>
            <button type="button" class="btn" onclick={() => onReturn ? onReturn() : original ? cancel(original) : backToPick()}>{onReturn ? 'Volver al equipo' : original ? 'Cancelar' : 'Atrás'}</button>
            <button type="submit" class="btn primary" aria-disabled={blocked} bind:this={submitButton}>
              {saving ? 'Guardando…' : original ? 'Guardar cambios' : 'Crear agente'}
            </button>
          </div>
          </div>
        {:else if error}
          <p class="result bad" role="alert" bind:this={errorNotice}>{error}</p>
        {/if}
      </div>
    </div>
  </div>
  </fieldset>
</form>
{/if}

<style>
  .history-lock { display: contents; }
  /* El reparto depende del hueco que dejan las barras, no de la ventana. Y contiene los controles
     ocultos de los interruptores: si no, al enfocarlos se desplaza la aplicación entera. */
  .page {
    container: agent-editor / inline-size;
    position: relative;
  }
  .btn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  .name-error {
    margin: 0;
  }
  header {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 12px;
  }
  .form > .card {
    border-color: transparent;
    box-shadow: var(--lift-1), var(--edge);
    animation: card-in var(--t-3) var(--ease-out) backwards;
  }
  @keyframes card-in {
    from {
      transform: translateY(8px);
    }
  }
  .section-head {
    margin-bottom: 14px;
  }
  .section-head h2 {
    margin: 0;
    font-size: 17px;
    color: var(--text-strong);
  }
  .section-head p {
    margin: 3px 0 0;
    font-size: 13.5px;
    line-height: 1.45;
    color: var(--muted);
  }
  /* Guardar siempre a la vista, con lo que falta por guardar y los errores al lado. */
  .save-bar {
    position: sticky;
    bottom: 0;
    z-index: 2;
    display: grid;
    gap: 8px;
    padding: 12px 0 14px;
    background: linear-gradient(transparent, var(--bg) 14px);
  }
  .save-bar .result {
    margin: 0;
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--error-bg);
    color: var(--error-text);
  }
  .save-bar .actions {
    padding: 10px 10px 10px 16px;
    border: 1px solid var(--line);
    border-radius: var(--r-3);
    background: var(--surface);
    box-shadow: var(--lift-2), var(--edge);
  }
  /* Al llegar con el teclado a un control, la barra no lo tapa. */
  .form > :not(.save-bar) :global(:is(input, select, textarea, button)) {
    scroll-margin-block: 24px calc(var(--bar, 90px) + 12px);
  }
  .saved {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
    font-size: 13.5px;
  }
  .saved::before {
    content: '';
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
    transition: background-color var(--t-2);
  }
  .saved.dirty {
    color: var(--text-strong);
  }
  .saved.dirty::before {
    background: var(--yellow);
  }
  .form > .danger-zone {
    border-color: var(--error-line);
    background: var(--error-wash);
    box-shadow: none;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(260px, 330px) minmax(0, 1fr);
    gap: 22px;
    align-items: start;
  }
  .library-layout {
    grid-template-columns: minmax(0, 1fr);
  }
  .library-layout .tabs {
    flex-wrap: wrap;
  }
  .preview {
    position: sticky;
    top: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    padding: 18px 16px 20px;
  }
  .stage {
    border-radius: 50%;
    background: radial-gradient(closest-side, color-mix(in srgb, var(--c) 20%, transparent), transparent);
    transition: background var(--t-3);
  }
  .pv-id {
    display: grid;
    min-width: 0;
    max-width: 100%;
  }
  .pv-blurb {
    margin-top: 8px;
    color: var(--soft);
    font-size: 14px;
    line-height: 1.45;
  }
  .pv-name {
    font-size: 24px;
    font-weight: 900;
    color: var(--text-strong);
    margin-top: -4px;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pv-role {
    color: var(--muted);
    font-weight: 800;
  }
  .states {
    justify-content: center;
    margin-top: 16px;
  }
  .states button {
    padding: 5px 10px;
    font-size: 12.5px;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
  }
  .rounds {
    margin-top: 10px;
  }
  .hours {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .watch {
    margin-top: 12px;
  }
  .watch textarea {
    width: 100%;
  }
  .round-actions {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 10px;
  }
  .round-actions .spacer {
    flex: 1;
  }
  .result.warn {
    color: var(--yellow);
    margin: 8px 0 0;
  }
  .review-rules {
    margin-top: 16px;
  }
  .rules {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .rules li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 10px;
  }
  .rules .check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .round-now {
    align-self: flex-start;
    margin-top: 8px;
  }
  .grid2 {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 16px 18px;
  }
  .or {
    margin: 14px 0 -8px;
    color: var(--muted);
    font-size: 14px;
  }
  .tgroup {
    margin-bottom: 18px;
  }
  .tgroup h2 {
    font-size: 17px;
    color: var(--text-strong);
    margin: 0 0 10px;
  }
  .tgrid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
    gap: 12px;
  }
  .tcard {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    padding: 10px 12px 14px;
    border-radius: 16px;
    border: 2px solid transparent;
    background: var(--surface);
    box-shadow: var(--lift-1), var(--edge);
    color: var(--soft);
    cursor: pointer;
    text-align: center;
    transition: border-color var(--t-1), transform var(--t-2) var(--ease-out);
  }
  .tcard:hover,
  .tcard:focus-visible {
    border-color: var(--c, var(--blue));
  }
  .tcard:hover {
    transform: translateY(-3px);
  }
  .tcard:active {
    transform: scale(0.98);
  }
  .tcard.blank {
    border: 2px dashed var(--line);
    background: transparent;
    box-shadow: none;
  }
  .bring {
    width: 44px;
    margin: 20px;
    fill: none;
    stroke: var(--soft);
    stroke-width: 1.6;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .tname {
    font-weight: 900;
    color: var(--text-strong);
  }
  .tblurb {
    font-size: 12.5px;
    color: var(--muted);
  }
  .gap {
    margin-top: 14px;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .tabs button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 6px 14px;
    border: 0;
    border-radius: 999px;
    background: transparent;
    color: var(--muted);
    font-weight: 800;
    cursor: pointer;
    transition: background-color var(--t-1), color var(--t-1);
  }
  .tabs button:hover {
    background: var(--neutral-wash);
    color: var(--text);
  }
  .tabs button[aria-selected='true'] {
    background: var(--surface);
    box-shadow: var(--edge), inset 0 0 0 1.5px var(--blue);
    color: var(--text-strong);
  }
  .tabs .pending {
    margin-left: 4px;
    font-size: 11px;
    font-weight: 800;
    color: var(--bg-dark);
    background: var(--yellow);
    border-radius: 999px;
    padding: 1px 7px;
  }
  .tabs .file {
    font-family: var(--mono, monospace);
    font-size: 11.5px;
    font-weight: 600;
    opacity: 0.8;
  }
  .mono-ish {
    font-family: var(--mono, monospace);
    font-size: 13px;
    line-height: 1.5;
  }
  .over {
    color: var(--red);
  }
  .path code {
    word-break: break-all;
  }
  .suggest {
    margin: 8px 0 0;
  }
  .successor {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 800;
  }
  .caps {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin: 10px 0;
  }
  .caps.grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 270px), 1fr));
    gap: 14px 24px;
    margin-top: 0;
  }
  .caps.grid .toggle {
    align-items: flex-start;
  }
  .cap-group {
    display: flex;
    align-items: center;
    gap: 7px;
    grid-column: 1 / -1;
    padding-top: 14px;
    border-top: 1px solid var(--line);
    color: var(--soft);
    font-size: 13px;
    font-weight: 800;
  }
  .cap-group:first-child {
    padding-top: 0;
    border-top: 0;
  }
  .cap-group.sensitive {
    color: var(--yellow);
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 12px;
    cursor: pointer;
  }
  .toggle.disabled {
    cursor: default;
    opacity: 0.85;
  }
  .tl {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .field .toggle {
    margin-top: 8px;
  }
  .toggle input {
    position: absolute;
    opacity: 0;
    width: 0;
    height: 0;
  }
  .switch {
    width: 40px;
    height: 24px;
    border-radius: 999px;
    background: var(--line);
    position: relative;
    transition: background var(--t-1);
    flex: none;
  }
  .switch::after {
    content: '';
    position: absolute;
    left: 3px;
    top: 3px;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--text);
    transition: transform var(--t-2) var(--ease-spring);
  }
  .toggle input:checked + .switch {
    background: var(--blue);
  }
  .toggle input:checked + .switch::after {
    transform: translateX(16px);
    background: var(--bg-dark);
  }
  .toggle input:focus-visible + .switch {
    outline: 2px solid var(--cyan);
    outline-offset: 2px;
  }
  .pname {
    font-weight: 800;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--blue);
    font-weight: 800;
    cursor: pointer;
    font-size: inherit;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }
  .spacer {
    flex: 1;
  }
  @container agent-editor (max-width: 960px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    /* Sin sitio para la columna, su ficha es una cabecera: quién es a la vista y el formulario debajo. */
    .preview {
      position: static;
      display: grid;
      grid-template-columns: auto minmax(0, 1fr);
      gap: 4px 18px;
      padding: 14px 20px 18px;
      text-align: start;
    }
    .stage :global(.mascot) {
      width: 148px !important;
      height: 148px !important;
    }
    .stage :global(svg) {
      width: 124px;
      height: 124px;
    }
    .pv-id {
      align-self: center;
    }
    .pv-blurb {
      margin-top: 4px;
    }
    /* Los estados se prueban abajo, junto a lo que cambia la mascota (MascotEditor.svelte). */
    .states {
      display: none;
    }
  }
  @container agent-editor (max-width: 560px) {
    .grid2 {
      grid-template-columns: minmax(0, 1fr);
    }
    .preview {
      gap: 4px 10px;
      padding: 12px;
    }
    .stage :global(.mascot) {
      width: 104px !important;
      height: 104px !important;
    }
    .stage :global(svg) {
      width: 88px;
      height: 88px;
    }
    .pv-id {
      align-self: center;
    }
    .save-bar .actions {
      gap: 8px;
      padding: 10px;
    }
    .saved {
      flex: 1 1 100%;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .form > .card {
      animation: none;
    }
    .tcard:hover,
    .tcard:active {
      transform: none;
    }
  }
</style>
