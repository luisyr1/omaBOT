<script lang="ts">
  import { onMount, tick } from 'svelte';
  import UpdateNotice from './lib/UpdateNotice.svelte';
  import { desktopUpdateNotice } from './lib/updateTauri';
  import { isWeb } from './lib/transport';
  import Sidebar from './lib/Sidebar.svelte';
  import Chat from './lib/Chat.svelte';
  import CommandPalette from './lib/CommandPalette.svelte';
  import ShortcutsHelp from './lib/ShortcutsHelp.svelte';
  import SkillView from './lib/SkillView.svelte';
  import { globalKey } from './lib/palette';
  import { farewell, slideAside } from './lib/motion';
  import { api } from './lib/api';
  import { awaitsName } from './lib/bot-name';
  import { engineSetup, guideAccess, guideEngine, guideEngineUnsaved, guideInSettings, guideProgress, onboardingBot, resumeOnboardingBot, saveGuideAccess, saveGuideEngine, saveGuideProgress } from './lib/onboarding';
  import { rememberStartup } from './lib/startup';
  import CloseQuestion from './lib/CloseQuestion.svelte';
  import ContactsLeft from './lib/ContactsLeft.svelte';
  import { draftPlace, unsavedText, watchUnsaved, type DraftPlace, type UnsavedCause } from './lib/draft-keeper';
  import { store } from './lib/store.svelte';
  import { version as appVersion } from '../package.json';
  import { versionWarning } from './lib/version-warning';
  import type { Bot } from './lib/types';

  // El aviso vive en App para conservar la operación mientras se reinicia el daemon.
  let updates = $state<Awaited<ReturnType<typeof desktopUpdateNotice>>>();
  // Actualizar es cosa del escritorio: la versión web no lo ofrece.
  if (!isWeb()) void desktopUpdateNotice().then(notice => { updates = notice; });
  /** Borradores que no se han podido guardar y cuya vista ya no está: solo viven en memoria. */
  let unsaved = $state.raw<(DraftPlace & { cause: UnsavedCause })[]>([]);
  const CAUSES: Record<UnsavedCause, string> = {
    failed: 'No cabe en este equipo, o su almacenamiento no está disponible.',
    conflict: 'También se ha cambiado en otra ventana: ábrelo para elegir con cuál te quedas.',
    split: 'Hay otra copia, escrita con otra versión de la aplicación: ábrelo para elegir con cuál te quedas.',
  };
  const causes = $derived([...new Set(unsaved.map(({ cause }) => cause))].map((cause) => CAUSES[cause]).join(' '));
  const serviceVersionWarning = $derived(store.connection.state === 'connected'
    ? versionWarning(appVersion, store.connection.daemon_version ?? store.status?.daemon_version)
    : null);
  /** Lo último que se pidió copiar. Sin portapapeles, el texto se enseña para copiarlo a mano. */
  let copied = $state.raw<{ key: string; text?: string }>();
  async function copyDraft(key: string) {
    const text = unsavedText(key);
    try {
      await navigator.clipboard.writeText(text);
      copied = { key };
    } catch { copied = { key, text }; }
  }
  const draftName = (place: DraftPlace) => `${place.kind === 'documento' ? 'el documento' : `la ${place.kind}`} de ${store.channels.find((c) => c.id === place.channelId)?.name ?? 'un chat'}`;
  let panelOpen = $state(false);
  let narrow = $state(false);
  let compact = $state(false);
  let navigationOpen = $state(false);
  let navigation = $state<HTMLDivElement>();
  let navigationToggle = $state<HTMLButtonElement>();
  const overlay = $derived(narrow && panelOpen && store.view.kind === 'chat');
  // La navegación sustituye la vista. Solo la inicial puede reanudar Ajustes al cargar el perfil.
  const initialView = store.view;
  const guideBot = $derived.by(() => {
    if (store.view.kind !== 'chat') return;
    // Conserva la guía con los datos ya cargados si se pierde la conexión.
    const seeded = onboardingBot(store.status, store.bots);
    const front = seeded ?? resumeOnboardingBot(true, store.bots);
    if (!front || (store.view !== initialView && guideInSettings(front.id))) return;
    if (seeded) return seeded;
    const progress = guideProgress(front.id);
    return progress && progress !== 'complete' ? front : undefined;
  });
  let localGuide = $state<{ id: string; engine: string }>();
  const savedEngine = $derived(guideBot
    ? localGuide?.id === guideBot.id ? localGuide.engine : guideEngine(guideBot.id)
    : undefined);
  let dismissedGuide = $state<string>();
  let guideError = $state('');

  $effect.pre(() => {
    if (guideBot && dismissedGuide !== guideBot.id && guideInSettings(guideBot.id)) {
      store.view = { kind: 'onboarding' };
    }
  });

  function rememberGuide(bot: Bot, engine: string) {
    localGuide = { id: bot.id, engine };
    saveGuideEngine(bot.id, engine, engineSetup(bot));
  }

  function rememberProgress(id: string, progress: 'engine' | 'team' | 'forge' | 'complete') {
    saveGuideProgress(id, progress);
  }

  async function skipGuide(bot: NonNullable<typeof guideBot>) {
    await api.dismissOnboarding(bot.id);
    rememberProgress(bot.id, 'complete');
    await openGuidedChat(bot);
  }

  async function openGuidedChat(bot: Bot, team = false) {
    if (team) {
      store.view = { kind: 'team-onboarding' };
    } else {
      rememberProgress(bot.id, 'complete');
      dismissedGuide = bot.id;
      await openChat(bot);
    }
  }

  function exitTeamSetup() {
    if (store.front) rememberProgress(store.front.id, 'complete');
    if (store.front) void openGuidedChat(store.front);
    else store.view = { kind: 'chat' };
  }

  async function openChat(bot: Bot) {
    await store.openBot(bot);
    await tick();
    document.getElementById('msg')?.focus();
  }

  /** Lo centrado del chat y los botones de su cabecera: el panel les cambia el hueco. */
  const chatParts = () => [...document.querySelectorAll<HTMLElement>(
    '.chat-area main > :not(header, .thread), .chat-area .thread .inner, .chat-area .header-actions')];

  async function openPanel() {
    await slideAside(chatParts, () => { panelOpen = true; return tick(); });
  }

  async function closePanel() {
    await slideAside(chatParts, () => { panelOpen = false; return tick(); });
    document.getElementById('right-panel-toggle')?.focus();
  }

  onMount(() => watchUnsaved((drafts) => (unsaved = drafts.flatMap(({ key, cause }) => { const place = draftPlace(key); return place ? { ...place, cause } : []; }))));

  onMount(() => {
    void store.start();
    const narrowQuery = matchMedia('(max-width: 1200px)');
    const compactQuery = matchMedia('(max-width: 720px)');
    function resize() {
      narrow = narrowQuery.matches;
      compact = compactQuery.matches;
      if (!compact) navigationOpen = false;
      if (narrow && panelOpen && store.view.kind === 'chat' &&
          !document.activeElement?.closest('#right-panel') && !store.paletteOpen && !store.helpOpen) {
        document.querySelector<HTMLElement>('#right-panel [role="tab"][aria-selected="true"]')?.focus();
      }
    }
    resize();
    narrowQuery.addEventListener('change', resize);
    compactQuery.addEventListener('change', resize);
    return () => {
      narrowQuery.removeEventListener('change', resize);
      compactQuery.removeEventListener('change', resize);
    };
  });

  async function toggleNavigation() {
    if (navigationOpen) {
      navigationOpen = false;
      await tick();
      navigationToggle?.focus();
      return;
    }
    panelOpen = false;
    navigationOpen = true;
    await tick();
    navigation?.querySelector<HTMLElement>('button:not(:disabled)')?.focus();
  }

  async function closeNavigation() {
    if (!navigationOpen) return;
    navigationOpen = false;
    await tick();
    navigationToggle?.focus();
  }

  // Lo que se cierra se despide un instante; el foco y los atajos ya son de lo que queda.
  let shown = { palette: false, help: false, panel: false };
  $effect.pre(() => {
    const next = { palette: store.paletteOpen, help: store.helpOpen, panel: panelOpen && store.view.kind === 'chat' };
    if (shown.palette && !next.palette) farewell(document.querySelector('.overlay.palette'));
    if (shown.help && !next.help) farewell(document.querySelector('.overlay.help'));
    if (shown.panel && !next.panel) farewell(document.getElementById('right-panel'), 'right');
    shown = next;
  });

  $effect(() => {
    if (store.status) rememberStartup(store.bots.length, store.publicChannels.length);
  });

  // El chat rápido (#94) ofrece también el último bot con el que hablaste aquí.
  $effect(() => {
    if (store.view.kind === 'chat') store.rememberBot(store.activeBot);
  });

  $effect.pre(() => {
    if (store.view.kind === 'chat' || !panelOpen) return;
    // «Ver el informe en Tareas» lleva el foco al «Resultado»: Tareas lo pone al pintarlo.
    const toResult = store.view.kind === 'tasks' && store.view.focus === 'result';
    const restore = !toResult && !!document.activeElement?.closest('#right-panel');
    panelOpen = false;
    if (restore) void tick().then(() => {
      if (document.activeElement === document.body) {
        (navigation?.querySelector<HTMLElement>('[aria-current="page"]') ??
          navigation?.querySelector<HTMLElement>('button:not(:disabled)'))?.focus();
      }
    });
  });

  /** ¿El foco está en un sitio donde se escribe? (ahí «?» es texto). */
  function typing(t: EventTarget | null): boolean {
    return t instanceof HTMLElement && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName));
  }

  /** Atajos globales (#130): Ctrl+K paleta, Ctrl+1–9 bots, Ctrl+/ o ? atajos y Alt+N «Te necesita». */
  function onKey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing) return;
    if (e.key === 'Escape' && compact && navigationOpen) {
      e.preventDefault();
      void closeNavigation();
      return;
    }
    if (e.key === 'Escape' && overlay && !store.paletteOpen && !store.helpOpen) {
      e.preventDefault();
      void closePanel();
      return;
    }
    const k = globalKey(e, typing(e.target));
    if (!k) return;
    e.preventDefault();
    switch (k.kind) {
      case 'palette':
        store.helpOpen = false;
        store.paletteRoutines = false;
        if (compact) navigationOpen = false;
        store.paletteOpen = !store.paletteOpen;
        break;
      case 'help':
        store.paletteOpen = false;
        store.helpOpen = !store.helpOpen;
        break;
      case 'bot': {
        const bot = store.botOrder[k.index];
        if (bot) {
          store.paletteOpen = false;
          store.helpOpen = false;
          void store.openBot(bot);
        }
        break;
      }
      case 'settings':
        store.paletteOpen = false;
        store.helpOpen = false;
        store.view = { kind: 'settings' };
        break;
      case 'inbox':
        store.paletteOpen = false;
        store.view = { kind: 'inbox' };
        break;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="app">
  {#if compact}
    <button class="nav-toggle" type="button" bind:this={navigationToggle}
      aria-controls="compact-navigation" aria-expanded={navigationOpen}
      onclick={() => void toggleNavigation()}>
      <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d={navigationOpen ? 'M6 6l12 12 M18 6L6 18' : 'M4 7h16 M4 12h16 M4 17h10'} /></svg>
      {navigationOpen ? 'Cerrar menú' : 'Menú'}
    </button>
    {#if navigationOpen}
      <button class="nav-backdrop" type="button" aria-label="Cerrar navegación" tabindex="-1"
        onclick={() => void closeNavigation()}></button>
    {/if}
  {/if}
  <div id="compact-navigation" class="grid-content" class:compact-navigation={compact}
    class:open={navigationOpen} bind:this={navigation}
    inert={overlay || (compact && !navigationOpen)} aria-hidden={compact && !navigationOpen}>
    <Sidebar
      naming={store.view.kind === 'chat' && !!guideBot && dismissedGuide !== guideBot.id && awaitsName(guideBot, store.status)}
      onNavigate={() => { if (compact) void closeNavigation(); }}
      onOpenPalette={() => { if (compact) navigationOpen = false; }}
    />
  </div>
  <div class="main-content" inert={compact && navigationOpen}>
  <div>
    {#if serviceVersionWarning}
      <aside class="unsaved" role="status">{serviceVersionWarning}</aside>
    {/if}
    {#if updates}<UpdateNotice notice={updates} />{/if}
    <ContactsLeft />
    {#if unsaved.length}
      <aside class="unsaved" aria-label="Borradores sin guardar">
        <p role="alert"><strong>{unsaved.length === 1 ? 'Hay un borrador sin guardar.' : `Hay ${unsaved.length} borradores sin guardar.`}</strong>
          {causes} Si cierras la aplicación, {unsaved.length === 1 ? 'se pierde' : 'se pierden'}.</p>
        {#each unsaved as place (place.key)}
          <button class="btn" type="button" onclick={() => void store.openDraft(place.channelId, place.pageId)}>
            {unsaved.length === 1 ? 'Abrir el borrador' : `Abrir ${draftName(place)}`}
          </button>
          <!-- También sin abrirlo: puede que su página ya no se pueda leer. -->
          <button class="btn" type="button" onclick={() => void copyDraft(place.key)}>
            {unsaved.length === 1 ? 'Copiar el texto' : `Copiar ${draftName(place)}`}
          </button>
        {/each}
        <span role="status">{copied && unsaved.some(({ key }) => key === copied?.key) ? (copied.text === undefined ? 'Texto copiado.' : 'No se pudo copiar. Selecciónalo aquí y pulsa Ctrl+C.') : ''}</span>
        {#if copied?.text !== undefined && unsaved.some(({ key }) => key === copied?.key)}
          <textarea class="unsaved-text" readonly rows="4" aria-label="Texto del borrador sin guardar" onfocus={(event) => event.currentTarget.select()}>{copied.text}</textarea>
        {/if}
      </aside>
    {/if}
  </div>
  {#if store.view.kind === 'chat' && guideBot && dismissedGuide !== guideBot.id}
    {@const bot = guideBot}
    {#await import('./lib/Onboarding.svelte') then { default: Onboarding }}
      {#key bot.id}
        <Onboarding {bot} {savedEngine} engineUnsaved={guideEngineUnsaved(bot.id)} confirmedAccess={guideAccess(bot.id)}
          onEngine={(engine) => { rememberGuide(bot, engine); rememberProgress(bot.id, 'engine'); }}
          onAccess={(engine) => saveGuideAccess(bot.id, engine)}
          onProgress={(progress) => rememberProgress(bot.id, progress)}
          resumeAt={guideProgress(bot.id)}
          onSkip={() => skipGuide(bot)}
          onLeaveLocally={() => { dismissedGuide = bot.id; }}
          onComplete={(ready, team) => void openGuidedChat(ready, team)} />
      {/key}
    {:catch}
      <button class="btn" type="button" onclick={() => void skipGuide(bot).catch(() => {
        guideError = 'No se pudo cerrar la guía. Inténtalo de nuevo.';
      })}>
        No se pudo cargar la guía. Continuar al chat
      </button>
      {#if guideError}<p role="alert">{guideError}</p>{/if}
    {/await}
  {:else if store.view.kind === 'team-onboarding' && store.front}
    {#await import('./lib/Onboarding.svelte') then { default: Onboarding }}
      <Onboarding bot={store.front} review startAtTeam resumeAt={guideProgress(store.front.id)}
        onProgress={(progress) => rememberProgress(store.front!.id, progress)}
        onSkip={async () => exitTeamSetup()} onComplete={exitTeamSetup} />
    {:catch}
      <button type="button" class="btn" onclick={exitTeamSetup}>No se pudo cargar el equipo. Continuar al chat</button>
    {/await}
  {:else if store.view.kind === 'chat'}
    <div class="chat-area" class:panel-open={panelOpen}>
      <div class="grid-content" inert={overlay}>
        <Chat {panelOpen} onTogglePanel={() => panelOpen ? closePanel() : openPanel()} />
      </div>
      {#if panelOpen}
        {#await import('./lib/RightPanel.svelte') then { default: RightPanel }}
          <RightPanel onClose={closePanel} />
        {:catch}
          <p role="alert">No se pudo cargar el panel derecho.</p>
        {/await}
      {/if}
    </div>
  {:else if store.view.kind === 'inbox'}
    {#await import('./lib/InboxView.svelte') then { default: InboxView }}
      <InboxView selectedKey={store.view.key ?? null} />
    {:catch}
      <p role="alert">No se pudo cargar «Te necesita».</p>
    {/await}
  {:else if store.view.kind === 'work-inbox'}
    {#await import('./lib/PublishedWorkSources.svelte') then { default: PublishedWorkSources }}
      <PublishedWorkSources />
    {:catch}
      <p role="alert">No se pudo cargar la bandeja de trabajo.</p>
    {/await}
  {:else if store.view.kind === 'skill'}
    {#key store.view.name}
      <SkillView name={store.view.name} />
    {/key}
  {:else if store.view.kind === 'routines'}
    {#await import('./lib/RoutinesView.svelte') then { default: RoutinesView }}
      <RoutinesView botId={store.view.botId} routineId={store.view.routineId} />
    {:catch}
      <p role="alert">No se pudo cargar Rutinas.</p>
    {/await}
  {:else if store.view.kind === 'tasks'}
    {#await import('./lib/TasksView.svelte') then { default: TasksView }}
      <TasksView taskId={store.view.taskId ?? null} botId={store.view.botId ?? null} openTab={store.view.tab ?? null} focusResult={store.view.focus === 'result'} />
    {:catch}
      <p role="alert">No se pudo cargar Tareas.</p>
    {/await}
  {:else if store.view.kind === 'minutes'}
    {#await import('./lib/MinutesReview.svelte') then { default: MinutesReview }}
      <MinutesReview />
    {:catch}
      <p role="alert">No se pudo cargar la revisión de actas.</p>
    {/await}
  {:else}
    {#await import('./lib/SettingsView.svelte') then { default: SettingsView }}
      <SettingsView onOpenGuideChat={(bot) => void openGuidedChat(bot)} />
    {:catch}
      <p role="alert">No se pudo cargar Ajustes.</p>
    {/await}
  {/if}
  </div>
</div>

<CloseQuestion />
{#if store.saveNotice}
  <div class="save-notice">
    <span role="alert">{store.saveNotice}</span>
    <button type="button" aria-label="Cerrar aviso" onclick={() => (store.saveNotice = null)}><svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M6 6l12 12 M18 6L6 18" /></svg></button>
  </div>
{/if}
{#if store.paletteOpen}
  <CommandPalette />
{/if}
{#if store.helpOpen}
  <ShortcutsHelp />
{/if}

<style>
  .grid-content { display: contents; }
  .app {
    position: relative;
    height: 100%;
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    grid-template-columns: 344px minmax(0, 1fr);
    min-width: 0;
    overflow: hidden;
  }
  .main-content {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  /* Cada pantalla sube un poco al llegar; al cambiar de chat, la pantalla es la misma y no se repite. */
  .main-content > :global(:not(:first-child)) {
    animation: view-in var(--t-2) var(--ease-out) backwards;
  }
  @keyframes view-in {
    from { transform: translateY(8px); }
  }
  .chat-area > :global(#right-panel) {
    animation: panel-in var(--t-3) var(--ease-out) backwards;
  }
  @keyframes panel-in {
    from { opacity: 0; transform: translateX(36px); }
  }
  .chat-area {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
  }
  @media (min-width: 1201px) {
    .chat-area.panel-open {
      grid-template-columns: minmax(0, 1fr) 320px;
    }
    /* Por encima de lo que viaja bajo su sitio al abrirse. */
    .chat-area > :global(#right-panel) {
      position: relative;
      z-index: 4;
    }
  }
  @media (max-width: 1200px) {
    .chat-area.panel-open::after {
      content: '';
      position: absolute;
      inset: 0;
      z-index: 3;
      background: var(--overlay);
      animation: fade-in var(--t-2) backwards;
    }
    .chat-area > :global(#right-panel) {
      position: absolute;
      inset-block: 0;
      inset-inline-end: 0;
      width: min(320px, 100%);
      z-index: 4;
      box-shadow: var(--lift-3);
    }
  }
  .unsaved {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 10px;
    padding: 10px 20px;
    background: var(--error-bg);
    color: var(--error-text);
    font-size: 14px;
    line-height: 1.45;
  }
  .unsaved p {
    flex: 1 1 260px;
    margin: 0;
  }
  .unsaved [role='status']:empty {
    display: none;
  }
  .unsaved-text {
    flex: 1 1 100%;
    max-height: 30vh;
    padding: 8px 10px;
    border: 1px solid var(--error-line);
    border-radius: var(--r-2);
    background: var(--bg-dark);
    color: var(--text);
    font: 13px/1.5 var(--mono);
  }
  .save-notice {
    position: fixed;
    z-index: 40;
    top: 16px;
    left: 50%;
    translate: -50% 0;
    animation: notice-in var(--t-3) var(--ease-spring) backwards;
    width: max-content;
    max-width: min(640px, calc(100% - 32px));
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 8px 8px 16px;
    border: 1px solid var(--error-line);
    border-radius: 14px;
    box-shadow: var(--lift-3);
    background: var(--error-bg);
    color: var(--error-text);
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  @keyframes notice-in {
    from { opacity: 0; transform: translateY(-16px); }
  }
  .save-notice button {
    flex: none;
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: 9px;
    background: none;
    color: inherit;
    cursor: pointer;
    transition: background-color var(--t-1);
  }
  .save-notice button:hover { background: var(--neutral-tint); }
  @media (max-width: 1080px) {
    .app {
      grid-template-columns: clamp(216px, 33vw, 344px) minmax(0, 1fr);
    }
  }
  @media (max-width: 720px) {
    .app {
      --compact-header-height: max(44px, calc(2em + 16px));
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: var(--compact-header-height) minmax(0, 1fr);
    }
    .nav-toggle {
      grid-row: 1;
      justify-self: start;
      align-self: center;
      display: inline-flex;
      align-items: center;
      gap: 8px;
      min-width: 44px;
      min-height: 40px;
      margin-inline-start: 8px;
      padding: 4px 12px 4px 10px;
      border: 0;
      border-radius: 12px;
      background: transparent;
      color: var(--text-strong);
      font: inherit;
      font-size: 14.5px;
      font-weight: 700;
      cursor: pointer;
      transition: background-color var(--t-1), transform var(--t-2) var(--ease-spring);
    }
    .nav-toggle:hover { background: var(--neutral-wash); }
    .nav-toggle:active { transform: scale(0.96); }
    .nav-toggle:focus-visible,
    .nav-backdrop:focus-visible {
      outline: 2px solid var(--blue);
      outline-offset: 2px;
    }
    .nav-backdrop {
      position: absolute;
      z-index: 19;
      inset: var(--compact-header-height) 0 0;
      border: 0;
      background: var(--overlay);
      cursor: default;
      animation: fade-in var(--t-2) backwards;
    }
    :global(.app > .grid-content.compact-navigation) {
      position: absolute;
      z-index: 20;
      inset: var(--compact-header-height) auto 0 0;
      display: block;
      width: min(280px, calc(100% - 24px));
      background: var(--bg-dark);
      box-shadow: var(--lift-3);
      animation: fade-in var(--t-2) var(--ease-out) backwards;
    }
    :global(.app > .grid-content.compact-navigation:not(.open)) {
      display: none;
    }
    :global(.app > .grid-content.compact-navigation .navigation) {
      height: 100%;
      min-width: 0;
    }
  }
</style>
