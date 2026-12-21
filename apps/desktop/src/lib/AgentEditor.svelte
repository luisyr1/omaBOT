<!--
  Panel «Nuevo agente» / «Editar agente». Al crear, primero se elige una plantilla (o «En
  blanco»), que solo rellena el formulario; después todo es editable. La mascota grande de la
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
  import { onDestroy, tick, untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import MascotEditor from './MascotEditor.svelte';
  import MemoryTab from './MemoryTab.svelte';
  import BotHistory from './BotHistory.svelte';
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
  import { lookFor, nameOf, type Look } from './look';
  import { normalizeShape } from './mascot';
  import { mascotToSave, type EditedLook } from './mascotEdit';
  import { quotaMode, quotaCandidates, fallbackSettings } from './quotaFallback';
  import { engineOption, engineStatus } from './status';
  import { store } from './store.svelte';
  import { templateById, templates } from './templates.svelte';
  import {
    BOT_FILE_AGENTS,
    BOT_FILE_SOUL,
    CAP_ATTACH_FILE,
    CAP_PAGE_PUBLISH,
    CAP_BACKGROUND,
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
    initialTemplate?: BotTemplate;
    initialEngine?: string;
    onReturn?: () => void;
  }
  let { botId, initialTemplate, initialEngine, onReturn }: Props = $props();

  const PREVIEW_STATES: [BotState, string][] = [
    ['idle', 'Reposo'],
    ['thinking', 'Pensando'],
    ['working', 'Trabajando'],
    ['waiting_approval', 'Espera tu ok'],
    ['error', 'Error'],
    ['celebrating', '¡Bien!'],
    ['sleeping', 'Durmiendo'],
  ];
  /** Aspecto de «En blanco». */
  const BLANK: EditedLook = { kind: 'gota', material: 'mixto', eyes: 'pastillas', gaze: 'frente', color: '#f5a9c8' };

  function editable({ kind, material, eyes, gaze, color }: Look): EditedLook {
    return { kind, material, eyes, gaze, color };
  }

  // Valores iniciales: los del bot (al editar) o los de «En blanco». El panel se recrea al
  // cambiar de bot ({#key} en App.svelte), así que basta con leerlos una vez.
  const original = untrack(() => (botId ? store.botById(botId) : undefined));
  const wasFront = !!original?.is_front;
  /** Su aspecto al abrir el editor, para no tocar la mascota guardada si no se cambia. */
  const opened = original ? editable(lookFor(original)) : undefined;

  /** Al crear: primero la plantilla, luego el formulario. */
  let step = $state<'pick' | 'form'>(original ? 'form' : 'pick');
  let template = $state<string | undefined>(original?.template);
  let name = $state(original ? nameOf(original) : '');
  let isFront = $state(wasFront);
  let mascot = $state<EditedLook>({ ...(opened ?? BLANK) });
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
  /** Al retirar al principal: quién pasa a serlo. */
  let successor = $state(untrack(() => store.bots.find((b) => b.id !== botId)?.id ?? ''));

  let saving = $state(false);
  let created = $state<Bot | null>(null);
  let error = $state<string | null>(null);
  /** Se intentó guardar sin nombre: el aviso va junto al campo, que recibe el foco. */
  let nameMissing = $state(false);
  let armedDelete = $state(false);
  let disarmTimer: ReturnType<typeof setTimeout> | undefined;
  let deleting = $state(false);
  /** Ni guardar ni retirar pueden enviarse. Va con `aria-disabled`: `disabled` soltaría el foco a la página. */
  const blocked = $derived(saving || deleting || !store.connected);
  let picker = $state<HTMLElement>();
  let nameInput = $state<HTMLInputElement>();
  let nameNotice = $state<HTMLElement>();
  let errorNotice = $state<HTMLElement>();
  let submitButton = $state<HTMLButtonElement>();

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
    if (original) loadFiles(original.id);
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

  function loadFiles(id: string) {
    void api
      .getBotFiles(id)
      .then((list) => {
        files = Object.fromEntries(list.map((f) => [f.name, f]));
        soul = files[BOT_FILE_SOUL]?.content ?? soul;
        instructions = files[BOT_FILE_AGENTS]?.content ?? instructions;
      })
      .catch((err) => (error = `No se pudieron leer sus ficheros: ${err}`));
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
  const pendingProposals = $derived(original ? store.botProposals.filter((p) => p.bot_id === original.id).length : 0);

  /** Tras aceptar una propuesta o volver a una versión: el formulario pasa a mostrar lo aplicado. */
  function applied(bot: Bot) {
    engine = bot.engine;
    model = bot.model ?? '';
    effort = bot.effort ?? '';
    personalConfig = bot.personal_config ?? false;
    capabilities = [...(bot.capabilities ?? [])];
    const i = store.bots.findIndex((b) => b.id === bot.id);
    if (i >= 0) store.bots[i] = bot;
    loadFiles(bot.id);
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

  /** Vuelve a las plantillas, con el foco en la que estaba elegida: su botón ya no existe. */
  async function backToPick() {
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

  function spec(): BotSpec {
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
      ...mascotToSave(original?.mascot, opened, mascot),
      capabilities,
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
      const opened = await store.openBot(bot, { welcome: true, cancelled: () => gone });
      if (!opened) error = 'Agente creado. No se pudo abrir su chat.';
    } finally {
      saving = false;
    }
  }

  /** Alta enviada sin acuse: puede estar guardada aunque aquí se viera un error. */
  let unconfirmed: UnconfirmedCreation | undefined;

  /** Da de alta el agente una sola vez. Sin valor: ya existía con otros datos y se ha avisado. */
  async function create(): Promise<Bot | undefined> {
    const wanted = spec();
    if (unconfirmed) {
      // La lista compartida puede ser anterior al corte: decide una lectura nueva. Si falla, no se crea.
      const retry = retryCreation(unconfirmed, await api.listBots(), wanted);
      if (retry.kind !== 'create') {
        unconfirmed = undefined;
        if (!store.botById(retry.bot.id)) store.bots = mergeCreatedBot(store.bots, retry.bot, 'event');
        if (retry.kind === 'recovered') return retry.bot;
        const text = `«${nameOf(retry.bot)}» ya se creó antes del corte, sin tus últimos cambios. Puedes editarlo desde el equipo. Si quieres otro agente más con estos datos, vuelve a pulsar «Crear agente».`;
        if (gone) store.saveNotice = text;
        else showSaveError(text);
        return undefined;
      }
    }
    unconfirmed = { beforeIds: new Set(store.bots.map((b) => b.id)), spec: wanted };
    // Al volver a la guía, sus eventos y la lectura estable mandan sobre un acuse tardío.
    const bot = onReturn ? await api.createBot(wanted) : await store.saveAgent(null, wanted);
    unconfirmed = undefined;
    return bot;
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
    const saved = name.trim();
    try {
      if (original) {
        const bot = await store.saveAgent(original.id, spec());
        for (const [file, text] of [
          [BOT_FILE_SOUL, soul],
          [BOT_FILE_AGENTS, instructions],
        ] as const) {
          if (text !== (files[file]?.content ?? '')) files[file] = await api.putBotFile(bot.id, file, text);
        }
        if (watchSt.dirty) await saveWatch();
        await saveRound(bot.id);
        await saveFallback(bot.id);
        await saveInjection(bot.id);
        if (!gone) await store.openBot(bot, { cancelled: () => gone });
      } else {
        const bot = await create();
        if (!bot) return;
        if (onReturn) {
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
    if (original && store.connected && store.teamLoad === 'ready' && !live) store.view = { kind: 'chat' };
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
</script>

{#snippet toggle(checked: boolean, onchange: () => void, label: string, hint: string, disabled = false)}
  <label class="toggle" class:disabled>
    <input type="checkbox" {checked} {onchange} {disabled} />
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
        <textarea class="textarea mono-ish" {rows} bind:value={soul} {placeholder}></textarea>
      {:else}
        <textarea class="textarea mono-ish" {rows} bind:value={instructions} {placeholder}></textarea>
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
          <h1>Nuevo agente desde plantilla</h1>
          <p class="lede">Elige una plantilla o empieza en blanco. La plantilla solo rellena el formulario: después podrás cambiarlo todo (nombre, mascota, motor, alma, instrucciones y capacidades).</p>
        </div>
      </header>

      <div class="tgroup">
        <div class="tgrid">
          <button type="button" class="tcard blank" onclick={() => applyTemplate(null)}>
            <Mascot {...BLANK} state="idle" size={76} pad={4} />
            <span class="tname">En blanco</span>
            <span class="tblurb">Sin alma ni instrucciones: lo escribes tú</span>
          </button>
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
    </div>
  </div>
{:else}
<form class="page" onsubmit={save}>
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
            {templateLabel ? `Plantilla «${templateLabel}»` : 'En blanco'}: todo lo de abajo es editable.
            <button type="button" class="link" onclick={backToPick}>Elegir otra plantilla</button>
          {/if}
        </p>
      </div>
      {#if tab === 'files' && original}
        <button type="button" class="btn" onclick={() => store.openBot(original)}>Volver al chat</button>
      {/if}
    </header>

    <div class="layout" class:library-layout={tab === 'files'}>
      {#if tab !== 'files'}
        <!-- Vista previa en directo -->
        <div class="preview card">
          <div class="stage" style:--c={mascot.color}>
            <Mascot {...mascot} state={previewState} size={230} pad={18} />
          </div>
          <span class="pv-name">{name.trim() || 'Sin nombre'}</span>
          <span class="pv-role">{isFront ? 'Principal' : (templateLabel ?? 'Agente')}</span>
          <div class="chipset states" role="group" aria-label="Probar estados">
            {#each PREVIEW_STATES as [st, label] (st)}
              <button type="button" aria-pressed={previewState === st} onclick={() => (previewState = st)}>{label}</button>
            {/each}
          </div>
        </div>
      {/if}

      <div class="form">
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

        {#if tab === 'history' && original}
          <BotHistory botId={original.id} dirty={configDirty} onApplied={applied} />
        {:else if tab === 'permissions' && original}
          <ApprovalStats />
          <PermissionsTab botId={original.id} botName={name.trim() || nameOf(original)} developer={isDeveloper(original)} />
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
        <section class="card grid2">
          <div class="field">
            <label class="field">
              <span>Nombre</span>
              <!-- svelte-ignore a11y_autofocus -->
              <input class="input" bind:this={nameInput} bind:value={name} oninput={() => (nameMissing = false)} maxlength="40"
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
        </section>

        <MascotEditor bind:look={mascot} />

        <section class="card grid2">
          <label class="field">
            <span>Motor</span>
            <select class="select" bind:value={engine}>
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
            <input class="input mono" bind:value={model} list="agent-models" placeholder="El del motor" />
            <datalist id="agent-models">
              {#each models as m (m.id)}
                <option value={m.id}>{m.display_name}</option>
              {/each}
            </datalist>
            <small>{models.length ? `${models.length} modelos conocidos; también puedes escribir uno.` : 'Escribe el identificador del modelo o déjalo vacío.'}</small>
          </label>
          <label class="field">
            <span>Esfuerzo de razonamiento</span>
            <select class="select" bind:value={effort}>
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
        </section>

        {#if fallback}
          <section class="card">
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
                <select class="select" bind:value={auxiliary}>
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
                  placeholder="codex, ollama:qwen3 (opcional)"
                />
                <small>
                  En orden, separados por comas (<code>motor</code> o <code>motor:modelo</code>). Si su motor llega al
                  límite de uso o falla la cuenta, el turno sigue una vez en el siguiente que sirva, en sesión nueva, y lo
                  avisa en el canal. Nunca después de usar herramientas.
                </small>
              </label>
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
            <span class="label">Contenido externo</span>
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
          <label class="field">
            <span>Directorio de trabajo</span>
            <input class="input mono" bind:value={workdir} placeholder="~/Documentos/proyecto (opcional)" />
            <small>Carpeta local donde trabaja con ficheros. Es opcional si solo usarás el chat; si la indicas, tiene que existir.</small>
          </label>
        </section>

        <section class="card">
          <span class="label">Capacidades</span>
          <div class="caps">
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
            {#each usablePlugins as p (p.id)}
              {@render toggle(
                capabilities.includes(pluginCap(p.id)),
                () => toggleCap(pluginCap(p.id)),
                p.display_name,
                [p.identity ? `@${p.identity}` : '', p.enabled ? '' : 'desactivado'].filter(Boolean).join(' · ') || 'Complemento',
              )}
            {/each}
          </div>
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
            <span class="label">Rondas</span>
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
                <input class="input" type="number" min={MIN_ROUND_INTERVAL_MIN} max={MAX_ROUND_INTERVAL_MIN} step="5" bind:value={roundEvery} disabled={!roundOn} />
              </label>
              <div class="field">
                <span>Entre</span>
                <span class="hours">
                  <input class="input" type="time" bind:value={roundFrom} disabled={!roundOn} />
                  <span>y</span>
                  <input class="input" type="time" bind:value={roundTo} disabled={!roundOn} />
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

        {#if error}
          <p class="result bad" role="alert" bind:this={errorNotice}>{error}</p>
        {/if}

        {#if tab !== 'files'}
          <div class="actions">
            {#if original && !wasFront}
              <button type="button" class="btn danger" class:armed={armedDelete} aria-disabled={blocked} onkeydown={ignoreRepeat} onclick={remove}>
                {deleting ? 'Retirando…' : armedDelete ? `¿Seguro? Pulsa otra vez` : 'Retirar del equipo'}
              </button>
            {:else if original && others.length}
              <!-- El principal solo se retira si otro ocupa su puesto. -->
              <label class="successor">
                <span>Nuevo principal</span>
                <select class="select" bind:value={successor}>
                  {#each others as b (b.id)}
                    <option value={b.id}>{nameOf(b)}</option>
                  {/each}
                </select>
              </label>
              <button type="button" class="btn danger" class:armed={armedDelete} aria-disabled={blocked} onkeydown={ignoreRepeat} onclick={remove}>
                {deleting ? 'Retirando…' : armedDelete ? `¿Seguro? Pulsa otra vez` : 'Retirar y pasarle el puesto'}
              </button>
            {/if}
            <span class="spacer"></span>
            <button type="button" class="btn" onclick={() => onReturn ? onReturn() : original ? store.openBot(original) : backToPick()}>{onReturn ? 'Volver al equipo' : original ? 'Cancelar' : 'Atrás'}</button>
            <button type="submit" class="btn primary" aria-disabled={blocked} bind:this={submitButton}>
              {saving ? 'Guardando…' : original ? 'Guardar cambios' : 'Crear agente'}
            </button>
          </div>
        {/if}
      </div>
    </div>
  </div>
</form>
{/if}

<style>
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
    transition: background 0.3s;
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
  .tgroup {
    margin-bottom: 18px;
  }
  .tgroup h2 {
    font-size: 13px;
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: var(--muted);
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
    border: 2px solid var(--line);
    background: var(--bg-dark);
    color: var(--soft);
    cursor: pointer;
    text-align: center;
    transition: border-color 0.15s, background 0.15s;
  }
  .tcard:hover,
  .tcard:focus-visible {
    border-color: var(--c, var(--blue));
    background: var(--surface);
  }
  .tcard.blank {
    border-style: dashed;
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
    gap: 6px;
    border-bottom: 2px solid var(--line);
  }
  .tabs button {
    border: 0;
    background: none;
    color: var(--muted);
    font-weight: 800;
    padding: 8px 12px;
    margin-bottom: -2px;
    border-bottom: 2px solid transparent;
    cursor: pointer;
  }
  .tabs button[aria-selected='true'] {
    color: var(--text-strong);
    border-bottom-color: var(--blue);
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
  .toggle {
    display: flex;
    align-items: center;
    gap: 10px;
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
    transition: background 0.15s;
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
    transition: transform 0.15s;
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
    .preview {
      position: static;
    }
  }
</style>
