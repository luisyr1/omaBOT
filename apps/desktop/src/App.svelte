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
  import { api } from './lib/api';
  import { guideAccess, guideEngine, guideInSettings, guideProgress, onboardingBot, resumeOnboardingBot, saveGuideAccess, saveGuideEngine, saveGuideProgress } from './lib/onboarding';
  import { rememberStartup } from './lib/startup';
  import { store } from './lib/store.svelte';
  import type { Bot } from './lib/types';

  // El aviso vive en App para conservar la operación mientras se reinicia el daemon.
  let updates = $state<Awaited<ReturnType<typeof desktopUpdateNotice>>>();
  // Actualizar es cosa del escritorio: la versión web no lo ofrece.
  if (!isWeb()) void desktopUpdateNotice().then(notice => { updates = notice; });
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

  function rememberGuide(id: string, engine: string) {
    localGuide = { id, engine };
    saveGuideEngine(id, engine);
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

  async function closePanel() {
    panelOpen = false;
    await tick();
    document.getElementById('right-panel-toggle')?.focus();
  }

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
      onNavigate={() => { if (compact) void closeNavigation(); }}
      onOpenPalette={() => { if (compact) navigationOpen = false; }}
    />
  </div>
  <div class="main-content" inert={compact && navigationOpen}>
  <div>{#if updates}<UpdateNotice notice={updates} />{/if}</div>
  {#if store.view.kind === 'chat' && guideBot && dismissedGuide !== guideBot.id}
    {@const bot = guideBot}
    {#await import('./lib/Onboarding.svelte') then { default: Onboarding }}
      {#key bot.id}
        <Onboarding {bot} {savedEngine} confirmedAccess={guideAccess(bot.id)}
          onEngine={(engine) => { rememberGuide(bot.id, engine); rememberProgress(bot.id, 'engine'); }}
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
        <Chat {panelOpen} onTogglePanel={() => panelOpen ? closePanel() : (panelOpen = true)} />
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
    {#await import('./lib/WorkInboxView.svelte') then { default: WorkInboxView }}
      <WorkInboxView />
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

{#if store.saveNotice}
  <div class="save-notice">
    <span role="alert">{store.saveNotice}</span>
    <button type="button" aria-label="Cerrar aviso" onclick={() => (store.saveNotice = null)}>×</button>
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
  }
  @media (max-width: 1200px) {
    .chat-area > :global(#right-panel) {
      position: absolute;
      inset-block: 0;
      inset-inline-end: 0;
      width: min(320px, 100%);
      z-index: 4;
      box-shadow: -8px 0 24px var(--shadow);
    }
  }
  .save-notice {
    position: fixed;
    z-index: 40;
    top: 16px;
    left: 50%;
    transform: translateX(-50%);
    width: max-content;
    max-width: min(640px, calc(100% - 32px));
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--error-bg);
    color: var(--error-text);
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  .save-notice button {
    border: 0;
    background: none;
    color: inherit;
    font-size: 18px;
    cursor: pointer;
  }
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
      min-width: 44px;
      min-height: 44px;
      margin-inline-start: 8px;
      padding: 6px 12px;
      border: 1px solid var(--line);
      border-radius: 8px;
      background: var(--surface);
      color: var(--text-strong);
      font: inherit;
      cursor: pointer;
    }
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
      background: rgb(0 0 0 / 45%);
      cursor: default;
    }
    :global(.app > .grid-content.compact-navigation) {
      position: absolute;
      z-index: 20;
      inset: var(--compact-header-height) auto 0 0;
      display: block;
      width: min(280px, calc(100% - 24px));
      background: var(--bg-dark);
      box-shadow: 8px 0 24px var(--shadow);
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
