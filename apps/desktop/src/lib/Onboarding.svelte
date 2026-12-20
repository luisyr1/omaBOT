<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { api, isCredentialError } from './api';
  import { lookFor, nameOf } from './look';
  import { KIND_LABELS, KINDS, type MascotKind } from './mascot';
  import { accessReadyText, asksForKey, canSelectEngine, coordinatorEngine, engineLoginCommand, engineRecheckSummary, engineSetupHint, focusAfterKeySave, guideForgeFromConfig, keyringSaveError, onboardingBot, onboardingEngines, refreshKeepingFocus, resumeGuideAt, type GuideProgress } from './onboarding';
  import { store } from './store.svelte';
  import type { Bot, EngineEntry } from './types';

  let { bot, savedEngine, confirmedAccess, onEngine = () => {}, onAccess = () => {}, onProgress = () => {}, onSkip, onLeaveLocally, onComplete, review = false, startAtTeam = false, resumeAt }: {
    bot: Bot; savedEngine?: string; onEngine?: (id: string) => void; onSkip: () => Promise<void>;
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
  let selectionExplicit = $state(false);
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
  const savedChoice = $derived(candidates.find((engine) => engine.id === savedEngine));
  const attemptEngine = $derived(store.engines?.engines.find((entry) => entry.id === keyAttempt?.engineId));
  const selected = $derived(editingSelection ? undefined : keyAttempt ? attemptEngine : retryEngine ??
    configured ?? (savedChoice && canSelectEngine(savedChoice) &&
      (savedChoice.id !== 'ollama' || modelChoice(savedChoice)) ? savedChoice : undefined));
  const needsKey = $derived(!!selected && (!!keyAttempt || !!retryEngine || asksForKey(selected)));
  // Una IA sin clave pendiente (CLI con sesión o API con la clave ya guardada) también pasa por
  // el paso 2: muestra que ya tiene acceso y espera «Siguiente». Tras guardar la clave aquí, no.
  let accessConfirmed = $state(untrack(() => confirmedAccess));
  const awaitsAccess = $derived(!!selected && !needsKey && !configured && accessConfirmed !== selected.id);
  const step = $derived(!selected ? 1 : needsKey || awaitsAccess ? 2 : 3);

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
  const currentEngine = $derived(bot.engine === 'default' ? store.status?.default_engine : bot.engine);
  const currentEngineLabel = $derived(store.engines?.engines.find((entry) => entry.id === currentEngine)?.display_name
    ?? currentEngine ?? 'Motor predeterminado');

  onDestroy(() => { left = true; if (keyField) keyField.value = ''; });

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

  async function finish(engine: EngineEntry, continueToTeam = false) {
    if (busy) return;
    busy = true;
    error = '';
    const selectedEngineId = engine.id;
    const selectedModel = selectedEngineId === 'ollama' ? modelChoice(engine) : undefined;
    try {
      const status = await api.status();
      const bots = await api.listBots();
      const current = onboardingBot(status, bots);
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
        if (existing) { onComplete(existing, continueToTeam); return; }
        error = 'El equipo ha cambiado. Puedes continuar sin la guía.';
        return;
      }
      const { kind, material, eyes, gaze, color } = { ...lookFor(current), ...(shape ? { kind: shape } : {}) };
      const updated = await api.updateBot(current.id, coordinatorEngine(current, selectedEngineId,
        shape ? { kind, material, eyes, gaze, color, accessory: current.mascot?.accessory } : undefined,
        selectedEngineId === 'ollama' ? selectedModel :
          selectedEngineId === (current.engine === 'default' ? status.default_engine : current.engine) ? current.model : null));
      store.bots = store.bots.map((item) => item.id === updated.id ? updated : item);
      onProgress(continueToTeam ? 'team' : 'complete');
      onComplete(updated, continueToTeam);
    } catch {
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
  const setupEngines = $derived(candidates.filter((engine) =>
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
    selectionExplicit = true;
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
    </header>
    {#if engine.id === 'ollama' && engine.models.length === 0 && engine.status.state === 'ready'}
      <p>Ollama está disponible, pero Coordi necesita un modelo. Descarga uno en una terminal, por ejemplo con <code>ollama pull &lt;modelo&gt;</code>; omaBOT no ejecuta instalaciones. Después pulsa «Volver a comprobar».</p>
    {:else if engine.id === 'ollama' && engine.models.length === 0 && ['broken', 'unchecked'].includes(engine.status.state)}
      <p>{engineSetupHint(engine)} Pulsa «Volver a comprobar» cuando Ollama esté disponible.</p>
    {:else if engine.id === 'ollama'}
      <label for="guide-ollama-model">Modelo para Coordi</label>
      <select id="guide-ollama-model" value={modelChoice(engine)} onchange={(event) => ollamaModel = event.currentTarget.value}>
        <option value="">Elige un modelo</option>
        {#each engine.models as model (model.id)}
          <option value={model.id}>{model.display_name}</option>
        {/each}
      </select>
    {/if}
    {#if canSelectEngine(engine) && (engine.id !== 'ollama' || modelChoice(engine))}
      <button type="button" class="btn primary engine-action" onclick={() => selectEngine(engine)}>
        {asksForKey(engine) ? 'Añadir clave' : 'Usar esta IA'}
      </button>
    {/if}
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
          <p>Al continuar se guardan el motor y la mascota que elegiste para Coordi.</p>
          <button type="button" class="btn primary" disabled={busy || forgeBusy} onclick={() => finish(engine, true)}>Crear mi primer equipo</button>
        {/if}
      {:else}
        <button type="button" class="btn" disabled={busy || forgeBusy} onclick={skip}>Saltar la guía</button>
      {/if}
    </footer>
    {:else if review}
    <p class="step">Primer arranque · Configuración actual</p>
    <h1 id="guide-title" bind:this={heading} tabindex="-1">Retomar la guía</h1>
    <p>omaBOT es un equipo de asistentes que trabaja contigo. Empieza por revisar el motor de Coordi y prepara un primer encargo; puedes cambiar la configuración después.</p>
    <div class="coordi">
      <span aria-hidden="true"><Mascot {...originalLook} state="idle" size={76} still /></span>
      <p><strong>{nameOf(bot)}</strong><br />Motor: {currentEngineLabel}<br />Mascota: {KIND_LABELS[originalLook.kind]}</p>
    </div>
    <button type="button" class="btn" onclick={() => { store.view = { kind: 'models' }; }}>Ver modelos y claves</button>
    <button type="button" class="btn" onclick={() => { store.view = { kind: 'agent', botId: bot.id }; }}>Ver ajustes de {nameOf(bot)}</button>
    <footer>
      <button type="button" class="btn" onclick={() => void onSkip()}>Volver a Ajustes</button>
      <button type="button" class="btn" bind:this={forgeLauncher} onclick={() => showForge(false)}>Conectar un servicio de proyectos</button>
      <button type="button" class="btn" bind:this={teamLauncher} onclick={() => showTeam(false)}>Configurar equipo</button>
      <button type="button" class="btn primary" onclick={() => onComplete(bot)}>Abrir chat</button>
    </footer>
    {:else}
    <ol class="guide-progress" aria-label="Pasos de la bienvenida">
      {#each ['Elige una IA', 'Prepara el acceso', 'Prepara a Coordi'] as title, index}
        <li class:current={step === index + 1} class:complete={step > index + 1} aria-current={step === index + 1 ? 'step' : undefined}>
          <span class="progress-number">{index + 1}</span><span>{title}</span>
        </li>
      {/each}
    </ol>
    <h1 id="guide-title" bind:this={heading} tabindex="-1">
      {step === 1 ? '¿Con qué IA quieres trabajar?' : step === 2 ? 'Prepara el acceso' : 'Prepara a Coordi'}
    </h1>
    <p class="intro">
      {step === 1
        ? 'Elige la IA de Coordi. Después prepararás el acceso si hace falta y podrás elegir su aspecto.'
        : step === 2 && awaitsAccess && selected?.needs_api_key && selected.has_api_key
        ? 'Ya tienes la clave guardada. Después podrás elegir el aspecto de Coordi.'
        : step === 2 && awaitsAccess
        ? 'Esta IA no necesita ninguna clave. Después podrás elegir el aspecto de Coordi.'
        : step === 2
        ? `Guarda la clave de ${selected?.display_name} en el llavero. Después podrás elegir el aspecto de Coordi.`
        : 'Elige la forma de Coordi. Al terminar se abrirá el chat con una idea para tu primer encargo.'}
    </p>
    {#if error}<p role="alert" class="error">{error}</p>{/if}
    {#if !keyAttempt && (!selected || (selected.kind === 'cli' && store.enginesError))}
      {#if !selected && !editingSelection && savedChoice?.status.state === 'needs_login' && loginCommandFor(savedChoice)}
        <p class="guide-help">Conservamos tu elección de {savedChoice.display_name}. Abre «Cómo iniciar sesión» en su tarjeta, ejecuta la orden en una terminal y pulsa «Volver a comprobar» para continuar.</p>
      {:else if !selected && candidates.some((engine) => engine.install?.command || loginCommandFor(engine))}
        {#if readyEngines.length}
        <p class="guide-help">Para instalar una IA o iniciar sesión, copia la orden de su tarjeta y ejecútala en una terminal. omaBOT no la ejecuta. Vuelve aquí sin reiniciar omaBOT y pulsa «Volver a comprobar». Cuando esté lista, pulsa «Usar esta IA».</p>
        {:else}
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
      <button type="button" class="btn" onclick={() => void recheckEngines()} aria-disabled={store.enginesLoading}>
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
        <p>Puedes pulsar «Saltar» para abrir el chat con Coordi sin cambiar el motor. Retoma la guía en Ajustes → General → Retomar la guía; para configurar la IA directamente, ve a Ajustes → Motores → Modelos.</p>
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
        <p role="status" class="access-ready">{accessReadyText(engine)}</p>
        <button type="button" class="btn primary" onclick={() => confirmAccess(engine)}>Siguiente</button>
      {:else}
        <div class="coordi">
          <span aria-hidden="true"><Mascot {...preview} state="idle" size={76} still /></span>
          <p><strong>{nameOf(bot)}</strong><br />Tu interlocutor principal, en #general.</p>
        </div>
        <div class="mascot-field">
          <label for="guide-mascot">Forma de la mascota</label>
          <select id="guide-mascot" bind:value={shape} disabled={busy}>
            <option value="">Conservar la actual</option>
            {#each KINDS.filter((kind) => kind !== originalLook.kind) as kind}
              <option value={kind}>{KIND_LABELS[kind]}</option>
            {/each}
          </select>
          <button type="button" class="btn primary" disabled={busy} onclick={() => finish(engine)}>Abrir el chat</button>
        </div>
      {/if}
      <button type="button" class="btn" disabled={busy || !!keyAttempt} onclick={() => { editingSelection = true; selectionExplicit = true; ollamaModel = ''; retryEngine = undefined; configured = undefined; error = ''; }}>
        Elegir otra IA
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
  .inner { max-width: 640px; margin-inline: auto; padding: 32px clamp(14px, 4vw, 40px); overflow-wrap: anywhere; }
  h1 { margin: 0; color: var(--text-strong); }
  .intro, .guide-help { margin-block: 10px 18px; }
  .guide-help { padding: 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--surface); }
  .guide-progress { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px; padding: 0; margin: 0 0 22px; list-style: none; }
  .guide-progress li { display: flex; align-items: center; gap: 7px; min-width: 0; color: var(--text-strong); font-size: 13px; }
  .progress-number { display: grid; place-items: center; flex: 0 0 28px; width: 28px; height: 28px; border: 1px solid var(--control-line); border-radius: 50%; color: var(--text-strong); }
  .guide-progress .current .progress-number { border-color: var(--blue); background: var(--blue); color: var(--on-accent); }
  .guide-progress .complete .progress-number { border-color: var(--green); }
  .engine-group { display: grid; gap: 10px; margin-block: 18px; }
  .engine-group h2 { margin: 0; color: var(--text-strong); font-size: 18px; }
  .engine-card { display: grid; gap: 10px; min-width: 0; padding: 14px; border: 1px solid var(--line); border-radius: 14px; background: var(--surface); }
  .engine-card.proposed { border: 2px solid var(--blue); }
  .engine-heading { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 8px; }
  .engine-heading h3 { margin: 0 0 7px; color: var(--text-strong); font-size: 17px; }
  .state-badge { display: inline-flex; align-items: center; min-height: 28px; padding: 3px 9px; border: 1px solid var(--control-line); border-radius: 999px; background: var(--bg); color: var(--text-strong); font-size: 13px; font-weight: 800; }
  .state-badge.ready { border-color: var(--green); }
  .state-badge.setup { border-color: var(--yellow); }
  .state-badge.other { border-color: var(--red); }
  .proposal { color: var(--text-strong); font-size: 13px; font-weight: 800; }
  .engine-action { justify-self: start; }
  .engine-details { min-width: 0; }
  .engine-details summary, .other-options > summary { min-height: 44px; padding-block: 10px; color: var(--text-strong); cursor: pointer; }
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
  .mascot-field { display: grid; justify-items: start; gap: 8px; margin-block: 14px 4px; }
  .mascot-field select { min-width: min(100%, 260px); }
  .access-ready { color: var(--text-strong); }
  .error { color: var(--error-text); white-space: pre-line; }
  footer { margin-top: 20px; border-top: 1px solid var(--line); padding-top: 10px; }
  :is(button, input, select, summary):focus-visible { outline: 2px solid var(--blue); outline-offset: 2px; }
  /* El título recibe el foco por programa (tabindex="-1") para anunciar el paso al lector de
     pantalla; no es un control, así que no lleva contorno permanente. */
  h1:focus { outline: none; }
  @media (max-width: 520px) {
    .inner { padding: 20px 14px; }
    .guide-progress { gap: 4px; }
    .guide-progress li { align-items: flex-start; flex-direction: column; font-size: 12px; }
    .command-block { grid-template-columns: minmax(0, 1fr); }
    .copy-button { width: 100%; }
  }
</style>
