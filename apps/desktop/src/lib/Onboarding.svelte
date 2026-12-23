<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { api, isCredentialError } from './api';
  import { awaitsName, cleanName, nameIdeas, nameProblem, UNNAMED } from './bot-name';
  import { seatTeam } from './handoff';
  import { lookFor, nameOf } from './look';
  import { KIND_LABELS, KINDS, normalizeShape, type MascotKind } from './mascot';
  import { accessReadyText, asksForKey, canSelectEngine, coordinatorEngine, engineLoginCommand, engineRecheckSummary, engineSetup, engineSetupHint, focusAfterKeySave, guideForgeFromConfig, keyringSaveError, onboardingBot, onboardingEngines, refreshKeepingFocus, resumeGuideAt, sameSetup, type EngineSetup, type GuideProgress } from './onboarding';
  import { language, t } from './i18n';
  import { store } from './store.svelte';
  import { firstTeamTemplates, optionalTeamTemplates } from './team-guide';
  import { templates } from './templates.svelte';
  import type { Bot, BotState, EngineEntry, MascotLook, Status } from './types';

  let { bot, savedEngine, engineUnsaved, confirmedAccess, onEngine = () => {}, onAccess = () => {}, onProgress = () => {}, onSkip, onLeaveLocally, onComplete, review = false, startAtTeam = false, resumeAt }: {
    bot: Bot; savedEngine?: string; onEngine?: (id: string) => void; onSkip: () => Promise<void>;
    /** `savedEngine` se eligió en otra sesión y aún no está en el bot: lo que tenía al elegirla. */
    engineUnsaved?: EngineSetup;
    /** Motor cuyo acceso ya se confirmó en el paso 2 (persistido por la app). */
    confirmedAccess?: string;
    onAccess?: (id: string) => void;
    onComplete: (bot: Bot, team?: boolean) => void;
    onLeaveLocally?: () => void;
    onProgress?: (progress: GuideProgress, forgeFromConfig?: boolean) => void;
    review?: boolean;
    startAtTeam?: boolean;
    resumeAt?: GuideProgress;
  } = $props();
  let editingSelection = $state(false);
  /** Lo que tenía el bot al elegir otra IA en la guía. Si después cambia en sus ajustes, manda el bot. */
  let pickedOver = $state.raw<EngineSetup | undefined>(untrack(() => engineUnsaved));
  const selectionExplicit = $derived(!!pickedOver && sameSetup(pickedOver, engineSetup(bot)));
  let configured = $state<EngineEntry>();
  let ollamaModel = $state('');
  // El puente se fija al arrancar. Cada perfil de omaBOT tiene una ruta de socket propia.
  const profileSocket = untrack(() => store.connection.socket);
  const attemptStorageKey = untrack(() => `omabot:guide-key-attempt:${JSON.stringify([profileSocket, bot.id])}`);
  type KeyAttempt = { id: string; engineId: string };
  function loadKeyAttempt(): KeyAttempt | undefined {
    if (!profileSocket) return;
    try {
      const saved = JSON.parse(localStorage.getItem(attemptStorageKey) ?? 'null');
      if (typeof saved?.id === 'string' && /^[a-f0-9]{32}$/.test(saved.id) &&
          typeof saved.engineId === 'string') return { id: saved.id, engineId: saved.engineId };
    } catch { /* El almacenamiento del perfil puede no estar disponible. */ }
  }
  let keyAttempt = $state.raw<KeyAttempt | undefined>(loadKeyAttempt());
  let retryEngine = $state<EngineEntry>();
  const candidates = $derived(onboardingEngines(store.engines?.engines ?? [], store.status?.default_engine));
  const currentEngine = $derived(bot.engine === 'default' ? store.status?.default_engine : bot.engine);
  // Con el bot ya guardado manda su motor, que pudo cambiarse en sus ajustes; no el de la guía.
  const guideOwnsEngine = $derived(pickedOver ? selectionExplicit : onboardingBot(store.status, [bot])?.id === bot.id);
  const savedChoice = $derived(candidates.find((engine) => engine.id === (guideOwnsEngine ? savedEngine : savedEngine && currentEngine)));
  const attemptEngine = $derived(store.engines?.engines.find((entry) => entry.id === keyAttempt?.engineId));
  const selected = $derived(editingSelection ? undefined : keyAttempt ? attemptEngine : retryEngine ??
    (guideOwnsEngine ? configured : undefined) ?? (savedChoice && canSelectEngine(savedChoice) &&
      (savedChoice.id !== 'ollama' || modelChoice(savedChoice)) ? savedChoice : undefined));
  const needsKey = $derived(!!selected && (!!keyAttempt || !!retryEngine || asksForKey(selected)));
  // Una IA sin clave pendiente (CLI con sesión o API con la clave ya guardada) también pasa por
  // el paso 2: muestra que ya tiene acceso y espera «Siguiente». Tras guardar la clave aquí, no.
  let accessConfirmed = $state(untrack(() => confirmedAccess));
  const awaitsAccess = $derived(!!selected && !needsKey && !configured && accessConfirmed !== selected.id);
  const step = $derived(!selected ? 1 : needsKey || awaitsAccess ? 2 : 3);

  // El paso nuevo entra por donde se avanza; al volver atrás, por el otro lado.
  let forward = $state(true);
  let lastStep = 1;
  $effect.pre(() => {
    if (step === lastStep) return;
    forward = step > lastStep;
    lastStep = step;
  });
  /** Compañeros que se asoman en el primer paso: los del catálogo, si ya se ha leído. */
  // Es un adorno: sin mascota en la plantilla, no sale, y la guía sigue.
  const cast = $derived([...firstTeamTemplates(templates.list), ...optionalTeamTemplates(templates.list)].filter((mate) => mate.mascot).slice(0, 4));
  /** Los personajes: al terminar viajan hasta el chat (ver handoff.ts). */
  let castView = $state<HTMLElement>();

  function confirmAccess(engine: EngineEntry) {
    accessConfirmed = engine.id;
    onAccess(engine.id);
  }
  const initialPath = untrack(() => resumeGuideAt(resumeAt, startAtTeam));
  let forge = $state(initialPath === 'forge');
  let team = $state(initialPath === 'team');
  let teamFromForge = $state(untrack(() => startAtTeam));
  let forgeFromTeam = $state(initialPath === 'forge' && untrack(() => !guideForgeFromConfig(bot.id)));
  let forgeBusy = $state(false);
  let forgeLauncher = $state<HTMLButtonElement>();
  let teamLauncher = $state<HTMLButtonElement>();
  let busy = $state(false);
  let error = $state('');
  let left = false;
  let copied = $state('');
  let copyError = $state('');
  let recheckStatus = $state('');
  let heading = $state<HTMLHeadingElement>();
  // Último control de la guía con foco: si una recarga lo retira, el foco vuelve al título.
  let lastFocused: HTMLElement | undefined;
  let keyField = $state<HTMLInputElement>();
  const originalLook = $derived(lookFor(bot));
  let shape = $state<MascotKind | ''>('');
  const preview = $derived({ ...originalLook, kind: shape || originalLook.kind });
  // Su nombre (#1601). `given` es el que ya ha oído: cambia al terminar de escribirlo, no a cada letra.
  let name = $state(untrack(() => awaitsName(bot, store.status) ? '' : nameOf(bot)));
  let given = $state(untrack(() => cleanName(name)));
  /** El que traía el campo: si sigue igual, la persona no lo ha tocado. */
  const initialName = untrack(() => given);
  /** Se lo acaban de poner aquí: lo celebra y lo enseña en grande. */
  let named = $state(false);
  let rejoicing = $state(false);
  let nameError = $state('');
  let ideas = $state(nameIdeas(4));
  let nameField = $state<HTMLInputElement>();
  let nameTimer: ReturnType<typeof setTimeout> | undefined;
  let joyTimer: ReturnType<typeof setTimeout> | undefined;
  const called = $derived(given || UNNAMED);
  const others = $derived(store.bots.filter((item) => item.id !== bot.id));

  function typeName() {
    nameError = '';
    clearTimeout(nameTimer);
    nameTimer = setTimeout(hearName, 900);
  }

  /** La mascota oye su nombre: si vale, lo hace suyo. */
  function hearName() {
    clearTimeout(nameTimer);
    const next = cleanName(name);
    if (next === given) return;
    nameError = next ? nameProblem(next, others) : '';
    given = next && !nameError ? next : '';
    named = !!given;
    clearTimeout(joyTimer);
    rejoicing = named;
    if (named) joyTimer = setTimeout(() => { rejoicing = false; }, 1500);
  }

  function pickName(idea: string) {
    name = idea;
    hearName();
  }

  const moreIdeas = () => { ideas = nameIdeas(4, [...ideas, name, ...others.map((item) => item.name)]); };

  function surprise() {
    pickName(nameIdeas(1, [name, ...others.map((item) => item.name)])[0]);
  }

  /** Enseña el problema junto al campo y lleva a la persona hasta él. */
  function rejectName(problem: string) {
    // Desde la forja no hay campo: se dice en esa pantalla.
    if (!nameField) { error = problem; return; }
    nameError = problem;
    void tick().then(() => nameField?.focus());
  }

  const coordiState = $derived<BotState>(step === 3 && rejoicing ? 'celebrating' : step === 3 && name.trim() && !given ? 'listening'
    : store.enginesLoading && step === 1 ? 'thinking'
    : busy ? 'working' : step === 2 && needsKey ? 'listening' : 'idle');
  const coordiSays = $derived(step === 1 ? `Hola, soy ${called}. Tú me cuentas qué necesitas y yo lo reparto entre el equipo.`
    : step === 2 ? 'Primero, que pueda pensar. Esto solo se hace una vez.'
    : named ? 'Me gusta cómo suena. ¿Y cómo me quieres ver?'
    : given ? 'Ya casi estamos. ¿Cómo me quieres ver?' : 'Ya casi estamos. ¿Cómo me vas a llamar?');
  const currentEngineLabel = $derived(store.engines?.engines.find((entry) => entry.id === currentEngine)?.display_name
    ?? currentEngine ?? 'Motor predeterminado');

  onDestroy(() => { left = true; clearTimeout(nameTimer); clearTimeout(joyTimer); if (keyField) keyField.value = ''; });

  async function recheckEngines(background = false) {
    if (store.enginesLoading) return;
    const before = candidates;
    recheckStatus = '';
    await refreshKeepingFocus(async () => {
      const snapshot = await store.loadEngines(true);
      if (!snapshot) return;
      recheckStatus = engineRecheckSummary(before, onboardingEngines(snapshot.engines, store.status?.default_engine), background);
    }, {
      settle: tick,
      active: () => document.activeElement && document.activeElement !== document.body ? document.activeElement : null,
      lastFocused: () => lastFocused,
      recover: () => heading?.focus({ preventScroll: true }),
    });
  }

  /** Devuelve el foco que soltó el campo desactivado durante el guardado (ver `focusAfterKeySave`). */
  function keepKeyFocus() {
    if (left) return;
    void focusAfterKeySave({
      settle: tick,
      active: () => document.activeElement && document.activeElement !== document.body ? document.activeElement : null,
      field: () => keyField,
      recover: () => heading?.focus({ preventScroll: true }),
    });
  }

  onMount(() => {
    if (review && !team && !forge) heading?.focus();
    const onWindowFocus = () => { void recheckEngines(true); };
    window.addEventListener('focus', onWindowFocus);
    return () => window.removeEventListener('focus', onWindowFocus);
  });

  $effect(() => {
    void step;
    if (review && !forge) return;
    void forge;
    let active = true;
    void tick().then(() => { if (active) heading?.focus(); });
    return () => { active = false; };
  });

  async function backToConfiguration(from: 'team' | 'forge') {
    team = false;
    forge = false;
    // Al revisar desde Ajustes, no reactivar la bienvenida al volver al chat.
    onProgress(review ? 'complete' : 'engine');
    await tick();
    if (!review) heading?.focus();
    else if (from === 'team') teamLauncher?.focus();
    else forgeLauncher?.focus();
  }

  function backFromForge() {
    if (forgeFromTeam) showTeam(false);
    else void backToConfiguration('forge');
  }

  function showTeam(fromForge: boolean) {
    onProgress('team');
    teamFromForge = fromForge;
    forge = false;
    team = true;
  }

  function backFromTeam() {
    if (!teamFromForge) return backToConfiguration('team');
    showForge(forgeFromTeam);
  }

  function showForge(fromTeam: boolean) {
    forgeFromTeam = fromTeam;
    team = false;
    forge = true;
    onProgress('forge', !fromTeam);
  }

  async function saveKey(event: SubmitEvent, engine: EngineEntry) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    const field = form.elements.namedItem('key') as HTMLInputElement;
    if (busy || keyAttempt || !field.value.trim()) return;
    busy = true;
    error = '';
    const attempt = {
      id: Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join(''),
      engineId: engine.id,
    };
    try {
      if (!profileSocket) throw new Error('Perfil sin identificar');
      // Solo se guarda la referencia, nunca la clave ni la petición.
      localStorage.setItem(attemptStorageKey, JSON.stringify(attempt));
    } catch {
      error = 'No se pudo guardar la referencia del intento en esta ventana. No se ha enviado la clave.';
      busy = false;
      return;
    }
    keyAttempt = attempt;
    try {
      const saved = await api.saveGuideEngineKey(engine.id, engine.base_url, field.value.trim(), attempt.id);
      acceptSavedKey(saved);
    } catch (reason) {
      if (left) return;
      if (isCredentialError(reason) && reason.kind === 'transport') {
        await checkKeyAttempt(attempt);
      } else {
        changeKey();
        error = isCredentialError(reason) && reason.code === 'conflict'
          ? 'Todavía se está guardando o borrando una clave de este motor. Espera un momento y vuelve a intentarlo.'
          : keyringSaveError(isCredentialError(reason) ? reason.keyring_status : undefined);
      }
    } finally {
      busy = false;
      keepKeyFocus();
    }
  }

  function clearKeyAttempt() {
    if (loadKeyAttempt()?.id === keyAttempt?.id) {
      try { localStorage.removeItem(attemptStorageKey); } catch { /* Perfil no disponible. */ }
    }
    keyAttempt = undefined;
  }

  function changeKey() {
    // Conserva este paso aunque el catálogo ya muestre una clave guardada.
    retryEngine = attemptEngine;
    clearKeyAttempt();
    error = '';
  }

  function acceptSavedKey(engine: EngineEntry) {
    if (left) return;
    if (keyField) keyField.value = '';
    retryEngine = undefined;
    configured = engine;
    pickedOver = engineSetup(bot);
    clearKeyAttempt();
    error = '';
    if (store.engines) store.engines = {
      ...store.engines,
      engines: store.engines.engines.map((entry) => entry.id === engine.id ? engine : entry),
    };
    if (engine.status.state !== 'ready') {
      error = 'La clave se guardó en el llavero, pero el motor sigue sin estar listo. No hace falta volver a pegarla.';
    }
  }

  async function checkKeyAttempt(attempt: NonNullable<typeof keyAttempt>) {
    try {
      const reply = await api.checkGuideEngineKeySave(attempt.engineId, attempt.id);
      if (left) return;
      if (reply.type === 'engine') {
        acceptSavedKey(reply.engine);
      } else {
        error = 'No se puede confirmar el intento anterior. Puedes comprobarlo otra vez sin reenviar la clave o pulsar «Cambiar la clave» y guardarla de nuevo, o salir sin confirmar el guardado.';
      }
    } catch (reason) {
      if (left) return;
      if (isCredentialError(reason) && reason.kind === 'daemon') {
        error = reason.code === 'bad_request'
          ? 'Esta versión del servicio de omaBOT no admite comprobar el guardado. Pulsa «Cambiar la clave» para guardarla de nuevo.'
          : 'El servicio de omaBOT no ha podido confirmar el intento anterior. Pulsa «Cambiar la clave» para guardarla de nuevo.';
      } else {
        error = 'No se pudo comprobar el guardado. Vuelve a comprobarlo cuando se restablezca la conexión.';
      }
    }
  }

  async function recheckKey() {
    if (busy || !keyAttempt) return;
    busy = true;
    try {
      await checkKeyAttempt(keyAttempt);
    } finally {
      busy = false;
      keepKeyFocus();
    }
  }

  function leaveGuideLocally() {
    if (keyField) keyField.value = '';
    left = true;
    onLeaveLocally?.();
  }

  const engineOf = (item: Bot, status: Status) => item.engine === 'default' ? status.default_engine : item.engine;

  /** El aspecto con la forma elegida aquí; sin valor si no se ha cambiado. */
  function newShape(item: Bot): MascotLook | undefined {
    if (!shape) return undefined;
    const { material, eyes, gaze, color } = lookFor(item);
    return { kind: shape, material, eyes, gaze, color, accessory: item.mascot?.accessory };
  }

  async function finish(engine: EngineEntry, continueToTeam = false) {
    if (busy) return;
    // Desde la forja se puede seguir sin haber pasado por el campo: entonces conserva el que tiene.
    const newName = cleanName(name) || (continueToTeam ? nameOf(bot) : '');
    // El que ya tenía no se discute: lo aceptó el daemon.
    const problem = newName && newName === initialName ? '' : nameProblem(newName, others);
    if (problem) { rejectName(problem); return; }
    hearName();
    busy = true;
    error = '';
    const selectedEngineId = engine.id;
    const selectedModel = selectedEngineId === 'ollama' ? modelChoice(engine) : undefined;
    let saveFailure = '';
    try {
      let updated: Bot;
      const status = await api.status();
      const bots = await api.listBots();
      const current = onboardingBot(status, bots);
      const fresh = bots.find((item) => item.id === bot.id);
      if (fresh && !sameSetup(engineSetup(fresh), engineSetup(bot))) {
        store.bots = bots;
        error = `La IA de ${nameOf(bot)} ha cambiado en sus ajustes. Revísala y vuelve a intentarlo.`;
        return;
      }
      const currentChoice = store.engines?.engines.find((entry) => entry.id === selectedEngineId);
      const choiceIsCurrent = currentChoice && canSelectEngine(currentChoice) &&
        (selectedEngineId !== 'ollama' || !store.enginesLoading && !store.enginesError &&
          !!selectedModel && currentChoice.models.some((model) => model.id === selectedModel));
      if (!choiceIsCurrent) {
        editingSelection = true;
        error = 'El motor o el modelo elegido ya no está disponible. Elige otra vez con los datos actuales.';
        return;
      }
      if (current?.id !== bot.id) {
        const existing = bots.find((item) => item.id === bot.id && item.is_front);
        if (!existing) {
          error = 'El equipo ha cambiado. Puedes continuar sin la guía.';
          return;
        }
        // La guía ya guardó una vez y se ha vuelto a ella: solo se guarda lo que se haya cambiado
        // ahora. Lo demás pudo editarse después en sus ajustes y manda.
        const renamed = newName !== initialName;
        const rechosen = selectionExplicit && (selectedEngineId !== engineOf(existing, status) ||
          selectedEngineId === 'ollama' && selectedModel !== existing.model);
        if (!renamed && !shape && !rechosen) { onComplete(existing, continueToTeam); return; }
        saveFailure = 'No se han podido guardar los cambios. Vuelve a intentarlo.';
        updated = await api.updateBot(existing.id, coordinatorEngine(existing, rechosen ? selectedEngineId : existing.engine,
          newShape(existing), rechosen ? selectedModel ?? null : undefined, renamed ? newName : existing.name));
      } else {
        updated = await api.updateBot(current.id, coordinatorEngine(current, selectedEngineId, newShape(current),
          selectedEngineId === 'ollama' ? selectedModel :
            selectedEngineId === engineOf(current, status) ? current.model : null, newName));
      }
      store.bots = store.bots.map((item) => item.id === updated.id ? updated : item);
      onProgress(continueToTeam ? 'team' : 'complete');
      seatTeam(castView);
      onComplete(updated, continueToTeam);
    } catch (reason) {
      // El nombre es lo único que el daemon puede rechazar por estar repetido.
      if (/^ya existe\b/.test(String(reason))) saveFailure = `Ya hay un bot que se llama ${newName}. Elige otro nombre.`;
      if (saveFailure) {
        busy = false;
        rejectName(saveFailure);
        return;
      }
      error = 'No se pudo preparar el chat. Vuelve a intentarlo o continúa sin la guía.';
    } finally {
      busy = false;
    }
  }

  async function copyCommand(command: string) {
    copyError = '';
    try {
      await navigator.clipboard.writeText(command);
      copied = command;
    } catch {
      copied = '';
      copyError = command;
    }
  }

  function engineStateLabel(engine: EngineEntry) {
    if (engine.checking) return t('engine.checking', {}, $language);
    if (engine.id === 'ollama' && engine.models.length === 0 && engine.status.state === 'ready') return 'Falta un modelo';
    switch (engine.status.state) {
      case 'ready': return 'Lista';
      case 'needs_login': return 'Falta iniciar sesión';
      case 'not_installed': return 'Sin instalar';
      case 'needs_api_key': return 'Falta una clave';
      case 'unchecked': return 'Sin comprobar';
      case 'broken': return 'No disponible';
    }
  }

  function engineStateClass(engine: EngineEntry) {
    if (engine.id === 'ollama' && engine.models.length === 0 && engine.status.state === 'ready') return 'setup';
    if (engine.status.state === 'ready') return 'ready';
    if (engine.status.state === 'needs_login' || engine.status.state === 'needs_api_key' ||
        engine.status.state === 'not_installed') return 'setup';
    return 'other';
  }

  function setupTitle(engine: EngineEntry) {
    if (engine.status.state === 'not_installed') return 'Cómo instalarla';
    if (loginCommandFor(engine)) return 'Cómo iniciar sesión';
    return 'Cómo configurarla';
  }

  function loginCommandFor(engine: EngineEntry) {
    if (!['needs_login', 'unchecked'].includes(engine.status.state)) return undefined;
    return engineLoginCommand(engine);
  }

  const readyEngines = $derived(candidates.filter((engine) =>
    engine.status.state === 'ready' && canSelectEngine(engine)));
  const setupEngines = $derived(candidates.filter((engine) => engine.checking ||
    (engine.id === 'ollama' && engine.models.length === 0) ||
    engine.status.state === 'needs_login' || engine.status.state === 'needs_api_key' ||
    engine.status.state === 'not_installed' || asksForKey(engine)));
  const otherEngines = $derived(candidates.filter((engine) =>
    !readyEngines.includes(engine) && !setupEngines.includes(engine)));

  function modelChoice(engine: EngineEntry) {
    if (engine.id !== 'ollama') return '';
    if (engine.models.some((model) => model.id === ollamaModel)) return ollamaModel;
    return !selectionExplicit && currentEngine === 'ollama' && engine.models.some((model) => model.id === bot.model)
      ? bot.model ?? '' : '';
  }

  function selectEngine(engine: EngineEntry) {
    const selectedModel = modelChoice(engine);
    if (engine.id === 'ollama' && !selectedModel) return;
    ollamaModel = engine.id === 'ollama' ? selectedModel : '';
    pickedOver = engineSetup(bot);
    editingSelection = false;
    onEngine(engine.id);
  }

  async function skip() {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await onSkip();
    } catch {
      error = 'No se pudo cerrar la guía. Inténtalo de nuevo.';
    } finally {
      busy = false;
    }
  }
</script>

{#snippet useEngine(engine: EngineEntry, main: boolean)}
  {#if canSelectEngine(engine) && (engine.id !== 'ollama' || modelChoice(engine))}
    <button type="button" class="btn engine-action" class:primary={main} onclick={() => selectEngine(engine)}>
      {asksForKey(engine) ? 'Añadir clave' : 'Usar esta IA'}
    </button>
  {/if}
{/snippet}

{#snippet engineCard(engine: EngineEntry, proposed: boolean = false, openSetup: boolean = false)}
  {@const login = loginCommandFor(engine)}
  {@const command = engine.status.state === 'not_installed' ? engine.install?.command : login}
  <article class="engine-card" class:proposed>
    <header class="engine-heading">
      <div>
        <h3>{engine.display_name}</h3>
        <span class="state-badge" class:ready={engineStateClass(engine) === 'ready'} class:setup={engineStateClass(engine) === 'setup'} class:other={engineStateClass(engine) === 'other'}>
          {engineStateLabel(engine)}
        </span>
      </div>
      {#if proposed}<span class="proposal">Propuesta</span>{/if}
      {#if engine.id !== 'ollama'}{@render useEngine(engine, proposed)}{/if}
    </header>
    {#if engine.id === 'ollama' && engine.models.length === 0 && engine.status.state === 'ready'}
      <p>Ollama está disponible, pero {called} necesita un modelo. Descarga uno en una terminal, por ejemplo con <code>ollama pull &lt;modelo&gt;</code>; omaBOT no ejecuta instalaciones. Después pulsa «Volver a comprobar».</p>
    {:else if engine.id === 'ollama' && engine.models.length === 0 && ['broken', 'unchecked'].includes(engine.status.state)}
      <p>{engineSetupHint(engine)} Pulsa «Volver a comprobar» cuando Ollama esté disponible.</p>
    {:else if engine.id === 'ollama'}
      <label for="guide-ollama-model">Modelo para {called}</label>
      <select id="guide-ollama-model" value={modelChoice(engine)} onchange={(event) => ollamaModel = event.currentTarget.value}>
        <option value="">Elige un modelo</option>
        {#each engine.models as model (model.id)}
          <option value={model.id}>{model.display_name}</option>
        {/each}
      </select>
    {/if}
    {#if engine.id === 'ollama'}{@render useEngine(engine, proposed)}{/if}
    {#if engine.status.state === 'not_installed' || login || engine.next_step}
      <details class="engine-details" open={openSetup}>
        <summary>{setupTitle(engine)}</summary>
        <div class="details-body">
          {#if command}
            <div class="command-block">
              <pre><code>{command}</code></pre>
              <button type="button" class="btn copy-button" aria-live="polite" onclick={() => void copyCommand(command)}>
                {copied === command ? 'Copiada' : 'Copiar'}
              </button>
            </div>
            {#if copyError === command}<p role="status" class="copy-feedback">No se pudo copiar. Selecciona la orden y cópiala.</p>{/if}
          {:else}
            <p>{engine.next_step || 'Consulta la guía del proveedor para instalar esta IA.'}</p>
          {/if}
          {#if engine.install?.note}<small>{engine.install.note}</small>{/if}
        </div>
      </details>
    {/if}
    {#if engine.detail}
      <details class="engine-details">
        <summary>Detalles</summary>
        <div class="details-body"><p>{engine.detail}</p></div>
      </details>
    {/if}
  </article>
{/snippet}

{#if team}
  {#await import('./TeamSetup.svelte')}
    <main class="guide"><p role="status">Cargando el equipo…</p></main>
  {:then { default: TeamSetup }}
      <TeamSetup onExit={() => onComplete(bot)} onBack={backFromTeam} onForge={() => showForge(true)} />
  {:catch}
    <main class="guide">
      <button type="button" class="btn" onclick={() => onComplete(bot)}>No se pudo cargar el equipo. Continuar al chat</button>
    </main>
  {/await}
{:else}
<main class="guide" aria-labelledby="guide-title"
  onfocusin={(event) => { if (event.target instanceof HTMLElement) lastFocused = event.target; }}>
  <div class="inner">
    {#if forge}
    <p class="step">Primer arranque · Opcional</p>
    <h1 id="guide-title" bind:this={heading} tabindex="-1">Conecta GitHub, Gitea o Forgejo</h1>
    <p>Una forja es el servicio donde se guardan proyectos y cambios, como GitHub, Gitea o Forgejo. Puedes conectar una ahora o volver a este paso más adelante. Conectarla no concede permisos a ningún bot.</p>
    {#await import('./PluginsView.svelte') then { default: PluginsView }}
      <PluginsView guide bind:working={forgeBusy} />
    {:catch}
      <p role="alert">No se pudo cargar el formulario de forja. Puedes continuar sin conectarla.</p>
    {/await}
    {#if error}<p role="alert" class="error">{error}</p>{/if}
    <footer>
      <button type="button" class="btn" disabled={busy || forgeBusy} onclick={backFromForge}>Atrás</button>
      {#if review}
        <button type="button" class="btn" disabled={forgeBusy} onclick={() => showTeam(true)}>Configurar equipo</button>
        <button type="button" class="btn primary" disabled={forgeBusy} onclick={() => onComplete(bot)}>Continuar al chat</button>
      {:else if selected}
        {@const engine = selected}
        {#if forgeFromTeam}
          <button type="button" class="btn primary" disabled={forgeBusy} onclick={() => backFromForge()}>Volver al equipo</button>
          <button type="button" class="btn" disabled={forgeBusy} onclick={() => onComplete(bot)}>Continuar al chat</button>
        {:else}
          <p>Al continuar se guardan el motor y la mascota que elegiste para {called}.</p>
          <button type="button" class="btn primary" disabled={busy || forgeBusy} onclick={() => finish(engine, true)}>Crear mi primer equipo</button>
        {/if}
      {:else}
        <button type="button" class="btn" disabled={busy || forgeBusy} onclick={skip}>Saltar la guía</button>
      {/if}
    </footer>
    {:else if review}
    <p class="step">Primer arranque · Configuración actual</p>
    <h1 id="guide-title" bind:this={heading} tabindex="-1">Retomar la guía</h1>
    <p>omaBOT es un equipo de asistentes que trabaja contigo. Empieza por revisar el motor de {nameOf(bot)} y prepara un primer encargo; puedes cambiar la configuración después.</p>
    <div class="coordi">
      <span aria-hidden="true"><Mascot {...originalLook} state="idle" size={92} pad={10} /></span>
      <p><strong>{nameOf(bot)}</strong><br />Motor: {currentEngineLabel}<br />Mascota: {KIND_LABELS[originalLook.kind]}</p>
    </div>
    <div class="links">
      <button type="button" class="btn" onclick={() => { store.view = { kind: 'models' }; }}>Ver modelos y claves</button>
      <button type="button" class="btn" onclick={() => { store.view = { kind: 'agent', botId: bot.id }; }}>Ver ajustes de {nameOf(bot)}</button>
    </div>
    <footer>
      <button type="button" class="btn" onclick={() => void onSkip()}>Volver a Ajustes</button>
      <button type="button" class="btn" bind:this={forgeLauncher} onclick={() => showForge(false)}>Conectar un servicio de proyectos</button>
      <button type="button" class="btn" bind:this={teamLauncher} onclick={() => showTeam(false)}>Configurar equipo</button>
      <button type="button" class="btn primary" onclick={() => onComplete(bot)}>Abrir chat</button>
    </footer>
    {:else}
    <div class="cast" bind:this={castView} data-step={step} aria-hidden="true">
      {#each cast as mate, i (mate.id)}
        <span class="mate" style:--i={i + 1} class:left={i % 2 === 0}>
          <Mascot {...normalizeShape(mate.mascot)} color={mate.mascot.color} state="idle" seed={(i + 1) * 977} size={58} pad={4} />
        </span>
      {/each}
      <span class="lead" data-lead>
        {#key preview.kind}<span class="pop"><Mascot {...preview} state={coordiState} size={112} pad={8} /></span>{/key}
      </span>
    </div>
    {#key coordiSays}<p class="says" class:naming-now={step === 3}>{#if step === 3 && named}{#key given}<strong class="nameplate">{given}</strong>{/key}{/if}{coordiSays}</p>{/key}
    <ol class="guide-progress" aria-label="Pasos de la bienvenida">
      {#each ['Elige una IA', 'Prepara el acceso', 'Nombre y aspecto'] as title, index}
        <li class:current={step === index + 1} class:complete={step > index + 1} aria-current={step === index + 1 ? 'step' : undefined}>
          <span class="progress-number">{#if step > index + 1}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 13l4 4L19 7" /></svg><span class="sr-only">Hecho: </span>{:else}{index + 1}{/if}</span><span>{title}</span>
        </li>
      {/each}
    </ol>
    {#key step}
    <div class="step-body" class:back={!forward}>
    <h1 id="guide-title" bind:this={heading} tabindex="-1">
      {step === 1 ? '¿Con qué IA quieres trabajar?' : step === 2 ? 'Prepara el acceso' : given ? `Prepara a ${given}` : 'Ponle nombre a tu asistente'}
    </h1>
    <p class="intro">
      {step === 1
        ? `Elige la IA de ${called}. Después prepararás el acceso si hace falta y podrás elegir su nombre y su aspecto.`
        : step === 2 && awaitsAccess && selected?.needs_api_key && selected.has_api_key
        ? `Ya tienes la clave guardada. Después podrás elegir el nombre y el aspecto de ${called}.`
        : step === 2 && awaitsAccess
        ? `Esta IA no necesita ninguna clave. Después podrás elegir el nombre y el aspecto de ${called}.`
        : step === 2
        ? `Guarda la clave de ${selected?.display_name} en el llavero. Después podrás elegir el nombre y el aspecto de ${called}.`
        : 'Ponle un nombre y elige su forma. Al terminar se abrirá el chat con una idea para tu primer encargo.'}
    </p>
    {#if error}<p role="alert" class="error">{error}</p>{/if}
    {#if !keyAttempt && (!selected || (selected.kind === 'cli' && store.enginesError))}
      {#if !selected && !editingSelection && savedChoice?.status.state === 'needs_login' && loginCommandFor(savedChoice)}
        <p class="guide-help">Conservamos tu elección de {savedChoice.display_name}. Abre «Cómo iniciar sesión» en su tarjeta, ejecuta la orden en una terminal y pulsa «Volver a comprobar» para continuar.</p>
      {:else if !selected && candidates.some((engine) => engine.install?.command || loginCommandFor(engine))}
        {#if !readyEngines.length}
        <div class="guide-help">
          <p>Con una sola IA basta. omaBOT no ejecuta estas órdenes por ti.</p>
          <ol>
            <li>Abre la terminal, la aplicación para escribir órdenes: está en el menú de aplicaciones como «Terminal» o similar.</li>
            <li>Copia la orden de una tarjeta, pégala en la terminal y pulsa Intro.</li>
            <li>Vuelve aquí sin reiniciar omaBOT y pulsa «Volver a comprobar». Cuando esté lista, pulsa «Usar esta IA».</li>
          </ol>
        </div>
        {/if}
      {/if}
      <button type="button" class="btn recheck" onclick={() => void recheckEngines()} aria-disabled={store.enginesLoading}>
        Volver a comprobar
      </button>
      {#if store.enginesLoading}
        <p role="status">Comprobando motores…</p>
      {:else if store.enginesError}
        <p role="alert" class="error">{store.enginesError} {candidates.length ? 'Se muestran los últimos datos disponibles. ' : ''}Pulsa «Volver a comprobar» para reintentar.</p>
      {:else if recheckStatus && candidates.length}
        <p role="status">{recheckStatus}</p>
      {:else if !candidates.length}
        {#if recheckStatus}<p role="status">{recheckStatus}</p>{/if}
        <p>No hay datos del catálogo de motores: no se encontró ningún motor. Esto no significa que falte iniciar sesión: cuando un motor sí aparece como «Falta iniciar sesión», abre «Cómo iniciar sesión» en su tarjeta, ejecuta la orden y vuelve a comprobar.</p>
        <p>Si no tienes ningún motor instalado, sigue las instrucciones de instalación de su proveedor. omaBOT no instala motores por su cuenta. Después vuelve aquí y pulsa «Volver a comprobar».</p>
        <p>Puedes pulsar «Saltar» para abrir el chat con {called} sin cambiar el motor. Retoma la guía en Ajustes → General → Retomar la guía; para configurar la IA directamente, ve a Ajustes → Motores → Modelos.</p>
        <p>Para preparar el primer equipo, ve a Ajustes → Bots y permisos → Preparar el equipo.</p>
      {/if}
    {/if}
    {#if keyAttempt && !selected}
      <p role="status">Hay un guardado sin confirmar para el motor {keyAttempt.engineId}.</p>
      <button type="button" class="btn" disabled={busy} onclick={recheckKey}>Comprobar guardado</button>
      <button type="button" class="btn" disabled={busy} onclick={changeKey}>Olvidar el intento</button>
    {:else if selected}
      {@const engine = selected}
      <div class="selected-engine">
        <span class="state-badge" class:ready={engineStateClass(engine) === 'ready'} class:setup={engineStateClass(engine) === 'setup'} class:other={engineStateClass(engine) === 'other'}>
          {engineStateLabel(engine)}
        </span>
        <strong>{engine.display_name}</strong>
        {#if engine.id === 'ollama'}<span>Modelo: {engine.models.find((model) => model.id === modelChoice(engine))?.display_name}</span>{/if}
      </div>
      {#if needsKey}
        <form onsubmit={(e) => saveKey(e, engine)}>
          <label for="guide-key">Clave de API (código privado del proveedor)</label>
          <input id="guide-key" bind:this={keyField} type="password" name="key" required autocomplete="off" aria-label="Clave de API del proveedor para {engine.display_name}" disabled={busy || !!keyAttempt} />
          <p>Clave de API: código privado que el proveedor te da para autorizar este motor. Se guarda en el llavero y no aparece en otros campos.</p>
          {#if keyAttempt}
            <p role="status">Guardado sin confirmar. Puedes consultar el intento sin reenviar la clave.</p>
            <button type="button" class="btn" disabled={busy} onclick={recheckKey}>Comprobar guardado</button>
            <button type="button" class="btn" disabled={busy} onclick={changeKey}>Cambiar la clave</button>
          {:else}
            <button type="submit" class="btn primary" disabled={busy}>{retryEngine ? 'Guardar de nuevo' : 'Guardar clave'}</button>
          {/if}
        </form>
      {:else if awaitsAccess}
        <p role="status" class="access-ready">{accessReadyText(engine, called)}</p>
        <button type="button" class="btn primary" onclick={() => confirmAccess(engine)}>Siguiente</button>
      {:else}
        <div class="naming">
          <label for="guide-name">¿Cómo se llama?</label>
          <div class="name-row">
            <input id="guide-name" bind:this={nameField} bind:value={name} type="text" autocomplete="off" autocapitalize="words" spellcheck="false"
              placeholder="Su nombre" disabled={busy} oninput={typeName} onblur={hearName}
              onkeydown={(event) => { if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); hearName(); } }}
              aria-invalid={nameError ? 'true' : undefined} aria-describedby={nameError ? 'guide-name-error' : 'guide-name-hint'} />
            <button type="button" class="btn" disabled={busy} onclick={surprise}>Sorpréndeme</button>
          </div>
          <div class="ideas" role="group" aria-label="Ideas de nombre">
            {#each ideas as idea, i (idea)}
              <button type="button" class="idea" style:--i={i} disabled={busy} aria-pressed={given === idea} onclick={() => pickName(idea)}>{idea}</button>
            {/each}
            <button type="button" class="idea more" disabled={busy} onclick={moreIdeas}>Otras ideas</button>
          </div>
          {#if nameError}
            <p id="guide-name-error" role="alert" class="error">{nameError}</p>
          {:else}
            <p id="guide-name-hint">{given ? `Es tu interlocutor principal. En un canal con más bots, escríbele con @${given}.`
              : 'Vale cualquiera, también con tildes, espacios o emoji. Podrás cambiarlo en sus ajustes.'}</p>
          {/if}
          <span class="sr-only" role="status">{named ? `Se llamará ${given}.` : ''}</span>
        </div>
        <fieldset id="guide-mascot" class="shapes" disabled={busy}>
          <legend>Forma de la mascota</legend>
          {#each KINDS as kind (kind)}
            {@const value = kind === originalLook.kind ? '' : kind}
            <label class="shape" title={KIND_LABELS[kind]}>
              <input type="radio" name="guide-mascot" {value} checked={shape === value} onchange={() => (shape = value)}
                aria-label={value ? KIND_LABELS[kind] : `${KIND_LABELS[kind]}, la actual`} />
              <span aria-hidden="true"><Mascot {...originalLook} {kind} state="idle" size={40} pad={2} still /></span>
            </label>
          {/each}
        </fieldset>
        <button type="button" class="btn primary open-chat" disabled={busy} onclick={() => finish(engine)}>Abrir el chat</button>
      {/if}
      <button type="button" class="btn other-engine" disabled={busy || !!keyAttempt} onclick={() => { editingSelection = true; pickedOver = engineSetup(bot); ollamaModel = ''; retryEngine = undefined; configured = undefined; error = ''; }}>
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 5l-7 7 7 7" /></svg>Elegir otra IA
      </button>
    {:else}
      {#if candidates.length}
        {#if readyEngines.length}
          <section class="engine-group" aria-labelledby="ready-title">
            <h2 id="ready-title">Listas para usar</h2>
            {#each readyEngines as engine, index (engine.id)}
              {@render engineCard(engine, index === 0)}
            {/each}
          </section>
        {/if}
        {#if setupEngines.length}
          <section class="engine-group" aria-labelledby="setup-title">
            <h2 id="setup-title">Necesitan un paso</h2>
            {#if readyEngines.length && setupEngines.some((engine) => engine.install?.command || loginCommandFor(engine))}
              <p class="group-help">Para instalar una IA o iniciar sesión, copia la orden de su tarjeta y ejecútala en una terminal. omaBOT no la ejecuta. Vuelve aquí sin reiniciar omaBOT y pulsa «Volver a comprobar». Cuando esté lista, pulsa «Usar esta IA».</p>
            {/if}
            {#each setupEngines as engine, index (engine.id)}
              {@render engineCard(engine, false, !readyEngines.length && index === 0)}
            {/each}
          </section>
        {/if}
        {#if otherEngines.length}
          <details class="other-options">
            <summary>Otras opciones</summary>
            <div class="engine-group">
              {#each otherEngines as engine (engine.id)}
                {@render engineCard(engine)}
              {/each}
            </div>
          </details>
        {/if}
      {/if}
    {/if}
    </div>
    {/key}
    <footer>
      <button type="button" class="btn" disabled={busy} onclick={skip}>Saltar</button>
      {#if onLeaveLocally}
        <button type="button" class="btn" onclick={leaveGuideLocally}>Salir de la guía</button>
      {/if}
    </footer>
    {#if onLeaveLocally && keyAttempt}
      <p>Salir borra el campo de esta pantalla. No cancela un guardado en curso.</p>
    {/if}
    {/if}
  </div>
</main>
{/if}

<style>
  .guide { min-width: 0; min-height: 0; overflow: auto; background: var(--bg); }
  .inner { max-width: 660px; margin-inline: auto; padding: 32px clamp(14px, 4vw, 40px); overflow-wrap: anywhere; }
  h1 { margin: 0; font-weight: 800; letter-spacing: -0.01em; color: var(--text-strong); }
  .inner > :is(h1, p) { text-wrap: pretty; }
  .intro, .guide-help { margin-block: 8px 18px; line-height: 1.5; }
  .intro { color: var(--soft); }
  .guide-help { padding: 14px 18px; border-radius: var(--r-3); background: var(--surface); }
  .guide-help > p { margin-top: 0; }
  .guide-help > :global(ol) { margin-bottom: 0; padding-inline-start: 20px; }
  .guide-help > :global(ol > li + li) { margin-top: 6px; }
  .group-help { margin: 0; color: var(--muted); font-size: 14px; line-height: 1.5; }
  /* El principal al frente y sus compañeros asomando: entran uno a uno y se quedan durante toda la guía. */
  .cast { position: relative; display: grid; justify-items: center; height: 132px; }
  .lead { position: relative; z-index: 1; animation: arrive var(--t-4) var(--ease-spring) backwards; }
  .pop { display: block; animation: pop var(--t-3) var(--ease-spring); transform-origin: 50% 90%; }
  .mate {
    position: absolute;
    bottom: 6px;
    left: calc(50% - 33px);
    --x: calc((var(--i) - 2) * 32px + 80px);
    transform: translateX(var(--x));
    transition: transform var(--t-4) var(--ease-in-out), opacity var(--t-3);
    animation: peek var(--t-4) var(--ease-spring) calc(var(--i) * 110ms + 160ms) backwards;
  }
  .mate.left { --x: calc((var(--i) - 1) * -32px - 80px); }
  /* En los pasos siguientes dejan sitio: esperan detrás hasta que se les llama. */
  .cast:not([data-step='1']) .mate { transform: translateX(0) scale(0.6); opacity: 0; }
  .says { max-width: 440px; margin: 6px auto 26px; color: var(--text-strong); font-size: 17px; line-height: 1.45; text-align: center; text-wrap: balance; animation: group-in var(--t-3) var(--ease-out) backwards; }
  /* Sitio para el nombre antes de tenerlo: al ponerlo, el campo no se mueve bajo el puntero. */
  .says.naming-now { display: grid; align-content: center; min-height: 62px; }
  .step-body { animation: from-right var(--t-3) var(--ease-out) backwards; }
  .step-body.back { animation-name: from-left; }
  @keyframes arrive { from { opacity: 0; transform: translateY(26px) scale(0.7); } }
  @keyframes peek { from { opacity: 0; transform: translateX(0) scale(0.5); } }
  @keyframes pop { from { transform: scale(0.86, 1.1); } }
  @keyframes christen { from { opacity: 0; transform: translateY(-14px) scale(0.6); } }
  @keyframes group-in { from { opacity: 0; transform: translateY(8px); } }
  @keyframes from-right { from { opacity: 0; transform: translateX(28px); } }
  @keyframes from-left { from { opacity: 0; transform: translateX(-28px); } }
  .guide-progress { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px; padding: 0; margin: 0 0 26px; list-style: none; }
  .guide-progress li { position: relative; padding-top: 12px; display: flex; align-items: center; gap: 7px; min-width: 0; color: var(--text-strong); font-size: 13px; }
  /* La barra de cada paso se llena al alcanzarlo. */
  .guide-progress li::before, .guide-progress li::after { content: ''; position: absolute; inset: 0 0 auto; height: 4px; border-radius: 4px; background: var(--surface); }
  .guide-progress li::after { background: var(--blue); transform: scaleX(0); transform-origin: 0 50%; transition: transform var(--t-4) var(--ease-in-out); }
  .guide-progress :is(.current, .complete)::after { transform: none; }
  .guide-progress li:not(.current, .complete) { color: var(--muted); }
  .progress-number { display: grid; place-items: center; flex: 0 0 24px; width: 24px; height: 24px; border: 1px solid var(--control-line); border-radius: 50%; color: inherit; font-size: 12.5px; }
  .guide-progress .current .progress-number { border-color: var(--blue); background: var(--blue); color: var(--on-accent); }
  .guide-progress .complete .progress-number { border-color: var(--blue); color: var(--blue); }
  .engine-group { display: grid; gap: 10px; margin-block: 18px; }
  .engine-group h2 { margin: 0; color: var(--text-strong); font-size: 18px; }
  .engine-card { display: grid; gap: 10px; min-width: 0; padding: 14px 16px; border: 1px solid transparent; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--lift-1), var(--edge); transition: border-color var(--t-1); }
  .engine-card:hover { border-color: var(--control-line); }
  .engine-card.proposed { border: 2px solid var(--blue); }
  .engine-heading { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; }
  .engine-heading > div { flex: 1 1 200px; }
  .engine-heading h3 { margin: 0 0 6px; color: var(--text-strong); font-size: 17px; }
  .state-badge { display: inline-flex; align-items: center; min-height: 28px; padding: 3px 9px; border: 1px solid var(--control-line); border-radius: 999px; background: var(--bg); color: var(--text-strong); font-size: 13px; font-weight: 800; }
  .state-badge.ready { border-color: var(--green); }
  .state-badge.setup { border-color: var(--yellow); }
  .state-badge.other { border-color: var(--red); }
  .proposal { color: var(--text-strong); font-size: 13px; font-weight: 800; }
  .engine-action { justify-self: start; }
  .engine-details { min-width: 0; }
  .engine-details summary, .other-options > summary { min-height: 40px; padding-block: 8px; color: var(--soft); cursor: pointer; }
  :is(.engine-details, .other-options) > summary:hover { color: var(--text-strong); }
  .details-body { display: grid; gap: 8px; min-width: 0; padding-top: 6px; }
  .details-body p, .details-body small { margin: 0; color: var(--text-strong); overflow-wrap: anywhere; }
  .command-block { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: start; gap: 8px; min-width: 0; }
  .command-block pre { min-width: 0; margin: 0; padding: 10px; border: 1px solid var(--line); border-radius: 8px; background: var(--bg); color: var(--text-strong); white-space: pre-wrap; overflow-wrap: anywhere; }
  .command-block code { font-family: var(--mono); font-size: 13px; }
  .copy-button { justify-self: start; }
  .copy-feedback { color: var(--text-strong); }
  .other-options { margin-block: 18px; border-top: 1px solid var(--line); }
  .selected-engine { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; margin-block: 14px; color: var(--text-strong); }
  form { display: grid; gap: 8px; margin-block: 16px; }
  form .btn { justify-self: start; }
  form input, select { min-width: 0; min-height: 44px; padding: 10px; background: var(--surface); color: var(--text); border: 1px solid var(--control-line); border-radius: 8px; }
  .btn { min-height: 44px; margin-block: 4px; white-space: normal; }
  .coordi { display: flex; gap: 12px; align-items: center; }
  .links { display: flex; flex-wrap: wrap; gap: 8px; }
  .naming { display: grid; gap: 8px; margin: 4px 0 22px; }
  .naming label { color: var(--text-strong); font-weight: 800; }
  .naming p { margin: 0; color: var(--soft); font-size: 14px; line-height: 1.45; }
  .naming .error { color: var(--error-text); }
  .name-row { display: flex; flex-wrap: wrap; gap: 8px; }
  .name-row input { flex: 1 1 220px; min-width: 0; min-height: 48px; padding: 10px 14px; border: 1px solid var(--control-line); border-radius: var(--r-2); background: var(--surface); color: var(--text-strong); font-size: 18px; font-weight: 700; }
  .name-row input[aria-invalid] { border-color: var(--red); }
  .ideas { display: flex; flex-wrap: wrap; gap: 6px; }
  .idea { min-height: 34px; padding: 4px 13px; border: 1px solid transparent; border-radius: 999px; background: var(--surface); color: var(--text-strong); font: inherit; font-size: 14px; cursor: pointer; transition: border-color var(--t-1), transform var(--t-2) var(--ease-spring); animation: group-in var(--t-2) var(--ease-out) calc(var(--i, 0) * 40ms) backwards; }
  .idea:hover:not(:disabled) { border-color: var(--control-line); transform: translateY(-1px); }
  .idea[aria-pressed='true'] { border-color: var(--blue); background: var(--selection); }
  .idea.more { background: transparent; color: var(--muted); animation: none; }
  .nameplate { justify-self: center; max-width: 100%; margin-bottom: 2px; font-size: 30px; font-weight: 900; letter-spacing: -0.01em; line-height: 1.15; overflow-wrap: anywhere; animation: christen var(--t-4) var(--ease-spring) backwards; }
  .shapes { display: grid; grid-template-columns: repeat(auto-fill, minmax(62px, 1fr)); gap: 8px; min-width: 0; margin: 0 0 20px; padding: 0; border: 0; }
  .shapes legend { margin-bottom: 10px; padding: 0; color: var(--text-strong); font-weight: 800; }
  .shape { position: relative; display: grid; place-items: center; height: 58px; border: 2px solid transparent; border-radius: var(--r-2); background: var(--surface); transition: border-color var(--t-1), background-color var(--t-1); }
  .shape > span { transition: transform var(--t-2) var(--ease-spring); }
  .shape:hover > span { transform: translateY(-2px) scale(1.08); }
  .shape:has(input:checked) { border-color: var(--blue); background: var(--selection); }
  .shape:has(input:focus-visible) { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .shape input { position: absolute; inset: 0; z-index: 1; width: 100%; height: 100%; min-height: 0; margin: 0; padding: 0; opacity: 0; cursor: pointer; }
  .open-chat { padding: 12px 28px; font-size: 16px; }
  .other-engine { display: flex; margin-top: 10px; border-color: transparent; background: transparent; color: var(--muted); padding-inline: 6px 12px; }
  .other-engine:hover:not(:disabled) { color: var(--text-strong); background: var(--surface); }
  .recheck { border-color: transparent; background: var(--neutral-wash); }
  .step-body + footer .btn { border-color: transparent; background: transparent; color: var(--muted); }
  .step-body + footer .btn:hover:not(:disabled) { color: var(--text-strong); background: var(--surface); }
  .access-ready { color: var(--text-strong); }
  .error { color: var(--error-text); white-space: pre-line; }
  footer { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; margin-top: 24px; border-top: 1px solid var(--line); padding-top: 10px; }
  footer > p { flex: 1 1 100%; margin: 0; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  :is(button, input, select, summary):focus-visible { outline: 2px solid var(--blue); outline-offset: 2px; }
  /* El título recibe el foco por programa (tabindex="-1") para anunciar el paso al lector de
     pantalla; no es un control, así que no lleva contorno permanente. */
  h1:focus { outline: none; }
  @media (prefers-reduced-motion: reduce) {
    .lead, .pop, .mate, .says, .step-body, .idea, .nameplate { animation: none; }
    .shape:hover > span, .idea:hover:not(:disabled) { transform: none; }
  }
  @media (max-width: 520px) {
    .inner { padding: 20px 14px; }
    .guide-progress { gap: 4px; }
    .guide-progress li { align-items: flex-start; flex-direction: column; font-size: 12px; }
    .inner { padding-top: 10px; }
    .cast { height: 88px; transform: scale(0.72); transform-origin: 50% 0; }
    .says { margin-bottom: 14px; font-size: 16px; }
    .guide-progress { margin-bottom: 16px; }
    /* Sin margen a los lados, entrar en horizontal sacaría el paso de la pantalla. */
    .step-body, .step-body.back { animation-name: group-in; }
    .command-block { grid-template-columns: minmax(0, 1fr); }
    .copy-button { width: 100%; }
  }
</style>
