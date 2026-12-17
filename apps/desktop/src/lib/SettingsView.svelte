<script lang="ts">
  import { tick } from 'svelte';
  import AgentEditor from './AgentEditor.svelte';
  import AppearanceView from './AppearanceView.svelte';
  import ChannelEditor from './ChannelEditor.svelte';
  import CheckSettingsView from './CheckSettingsView.svelte';
  import CompactionSettings from './CompactionSettings.svelte';
  import GatewaysView from './GatewaysView.svelte';
  import AuxModelsView from './AuxModelsView.svelte';
  import ModelsView from './ModelsView.svelte';
  import Mascot from './Mascot.svelte';
  import Onboarding from './Onboarding.svelte';
  import PluginsView from './PluginsView.svelte';
  import SharingView from './SharingView.svelte';
  import SystemView from './SystemView.svelte';
  import TeamSetup, { teamAvailability } from './TeamSetup.svelte';
  import { teamListState, type Availability } from './team-status';
  import UsageView from './UsageView.svelte';
  import UserView from './UserView.svelte';
  import VaultView from './VaultView.svelte';
  import { lookFor, nameOf } from './look';
  import { guideProgress, resumeOnboardingBot, saveGuideProgress } from './onboarding';
  import { botLabel } from './templates.svelte';
  import {
    agentSetting, channelSetting, groupSettings, matchesSetting, sectionAlerts, sectionForSetting,
    settingsNotices, SETTINGS_PAGES, type SettingsSection,
  } from './settings';
  import { store, type View } from './store.svelte';
  import type { Bot } from './types';

  let { onOpenGuideChat }: { onOpenGuideChat: (bot: Bot) => void } = $props();

  interface Entry {
    section: SettingsSection;
    label: string;
    keywords: string;
    hint?: string;
    target: View;
    bot?: Bot;
    availability?: Availability;
    notice?: string;
  }

  let query = $state('');
  let selected = $state<SettingsSection>('General');
  let content = $state<HTMLElement>();
  let search = $state<HTMLInputElement>();
  // La identidad distingue una entrada nueva desde fuera de un cambio de sección o búsqueda.
  let keepFocus: View | undefined;
  $effect(() => {
    const view = store.view;
    if (view === keepFocus) {
      keepFocus = undefined;
      return;
    }
    let active = true;
    void tick().then(() => {
      if (!active || store.view !== view) return;
      // La guía y, al volver de una pasarela, Complementos colocan su propio foco.
      if ((view.kind === 'onboarding' || view.kind === 'plugins') && content?.contains(document.activeElement)) return;
      (view.kind === 'settings' ? search : content)?.focus();
    });
    return () => { active = false; };
  });
  const active = $derived(sectionForSetting(store.view.kind) ?? selected);
  const resumeBot = $derived(resumeOnboardingBot(store.connected, store.bots));
  const searching = $derived(query.trim() !== '' && store.view.kind === 'settings');
  const teamState = $derived(teamListState(store.connection.state, store.status !== null, store.bots.length));
  const notices = $derived(settingsNotices({
    proposals: store.profileProposals.length,
    lowDisk: store.attention.some((item) => item.kind === 'disk_low'),
    gatewayError: Object.values(store.gateways).some((gateway) => gateway.state === 'error'),
  }));
  const sections = $derived.by(() => {
    const pages: Entry[] = SETTINGS_PAGES.map((page) => ({
      ...page,
      target: { kind: page.kind },
      notice: notices[page.kind],
    }));
    pages.push(
      ...store.botOrder.map((bot): Entry => ({
        ...agentSetting(nameOf(bot)),
        hint: `${botLabel(bot)} · ${bot.engine === 'default' ? store.status?.default_engine ?? 'Motor predeterminado' : bot.engine}`,
        bot,
        availability: teamAvailability(bot.id),
        target: { kind: 'agent', botId: bot.id },
      })),
      ...store.publicChannels.map((channel): Entry => ({
        ...channelSetting(channel.name),
        hint: store.membersOf(channel).map(nameOf).join(', ') || 'Sin miembros',
        target: { kind: 'channel', channelId: channel.id },
      })),
    );
    return groupSettings(pages);
  });

  const sectionIcons: Record<SettingsSection, string> = {
    General: 'M4 10l8-6 8 6v10H4zM10 20v-6h4v6',
    'Bots y permisos': 'M5 8h14v11H5zM12 8V4m-4 9h1m6 0h1',
    Canales: 'M10 4L6 20M18 4l-4 16M5 9h15M3 15h15',
    Pasarelas: 'M4 5h16v11H9l-5 4zM8 9h8m-8 3h6',
    Motores: 'M13 3L5 14h6l-1 7 9-11h-6z',
    'Privacidad y seguridad': 'M12 3l8 3v5c0 5-4 8-8 10-4-2-8-5-8-10V6zM9 12l2 2 4-4',
    Avanzado: 'M4 7h16M4 12h16M4 17h16M8 5v4m8 1v4m-6 1v4',
  };
  const rowIcons: Record<string, string> = {
    appearance: 'M12 3a9 9 0 1 0 0 18h2a2 2 0 0 0 0-4h-1a2 2 0 0 1 0-4h4a4 4 0 0 0 4-4c0-3-4-6-9-6zM7 10h.01M10 7h.01M15 7h.01',
    user: 'M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0zM4 20a8 6 0 0 1 16 0',
    usage: 'M4 20h16M7 16v-4m5 4V8m5 8V4',
    system: 'M4 5h16v14H4zM4 14h16m-12 3h.01',
    sharing: 'M12 3v12m-4-4 4 4 4-4M5 15v5h14v-5',
    team: 'M9 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM3 20a6 5 0 0 1 12 0M17 8v6m-3-3h6',
    plugins: 'M8 4h8v4h4v8h-4v4H8v-4H4V8h4z',
  };

  function creation(section: SettingsSection): { label: string; target: View } | undefined {
    const item = section === 'Bots y permisos' ? agentSetting() : section === 'Canales' ? channelSetting() : null;
    if (!item || (searching && !matchesSetting(query, item))) return;
    return {
      label: item.label,
      target: section === 'Canales' ? { kind: 'channel', channelId: null } : { kind: 'agent', botId: null },
    };
  }

  function choose(section: SettingsSection) {
    selected = section;
    query = '';
    openIndexKeepingFocus();
    if (content) content.scrollTop = 0;
  }

  function searchFromHere() {
    if (store.view.kind !== 'settings') {
      selected = active;
      openIndexKeepingFocus();
    }
  }

  function openIndexKeepingFocus() {
    store.view = { kind: 'settings' };
    keepFocus = store.view;
  }

  /** «Volver a Ajustes» desaparece al cambiar de vista: el foco vuelve a la fila que abrió la guía. */
  async function backToTeamRow() {
    choose('Bots y permisos');
    await tick();
    content?.querySelector<HTMLElement>('button.row[data-target="team"]')?.focus();
  }

  function open(target: View) {
    selected = active;
    store.view = target;
    if (content) content.scrollTop = 0;
  }
</script>

{#snippet icon(path: string)}
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={path} /></svg>
{/snippet}
{#snippet rowBody(item: Entry)}
  <span class="tile" aria-hidden="true">
    {#if item.bot}
      <Mascot {...lookFor(item.bot)} state={item.availability?.tone === 'unknown' ? 'sleeping' : store.stateOf(item.bot.id)} size={32} pad={0} still />
    {:else}
      {@render icon(rowIcons[item.target.kind] ?? sectionIcons[item.section])}
    {/if}
  </span>
  <span class="row-copy">
    <strong>{item.label}</strong>
    <span>{item.hint ?? item.keywords}</span>
    {#if item.availability}
      <span class="availability" data-tone={item.availability.tone}>
        <b>{item.availability.label}</b> · {item.availability.next}
      </span>
    {/if}
    {#if item.notice}<span class="badge">{item.notice}</span>{/if}
  </span>
  <span class="arrow" aria-hidden="true">{@render icon('M9 5l7 7-7 7')}</span>
{/snippet}

<svelte:element this={store.view.kind === 'onboarding' ? 'div' : 'section'}
  class="settings" aria-labelledby={store.view.kind === 'onboarding' ? undefined : 'settings-title'}>
  <div class="layout">
    <header class="masthead">
      <h1 id="settings-title">Ajustes</h1>
      <label class="search">
        {@render icon('M16 16l4 4m-2-9a7 7 0 1 1-14 0 7 7 0 1 1 14 0z')}
        <input type="search" aria-label="Buscar en todos los ajustes" placeholder="Buscar ajustes"
          bind:this={search} bind:value={query} oninput={searchFromHere} />
      </label>
    </header>
    <nav aria-label="Secciones de Ajustes">
      {#each sections as { section, items } (section)}
        {@const alerts = sectionAlerts(items)}
        <button type="button" aria-current={!searching && active === section ? 'true' : undefined}
          onclick={() => choose(section)}>
          {@render icon(sectionIcons[section])}
          <span>{section}</span>
          {#if alerts.length}
            <span class="badge" aria-hidden="true" title={alerts.join('. ')}>{alerts.length}</span>
            <span class="sr-only">{alerts.join('. ')}</span>
          {/if}
        </button>
      {/each}
    </nav>
    <svelte:element this={store.view.kind === 'onboarding' ? 'div' : 'section'}
      class="content" bind:this={content} tabindex="-1"
      aria-label={store.view.kind === 'onboarding' ? undefined : searching ? 'Resultados de ajustes' : active}>
    {#if store.view.kind === 'settings'}
      <div class="readable">
        {#if searching}<h2>Resultados de búsqueda</h2>{/if}
        {#each sections.filter(({ section, items }) => searching
          ? items.some((item) => matchesSetting(query, item)) || !!creation(section)
          : section === active) as { section, items } (section)}
          {@const action = creation(section)}
          {@const visible = searching ? items.filter((item) => matchesSetting(query, item)) : items}
          <section aria-label={section}>
            <header class="section-head">
              <h2>{section}</h2>
              {#if action}
                <button class="create" type="button" disabled={!store.connected} onclick={() => open(action.target)}>
                  <span aria-hidden="true">+</span> {action.label}
                </button>
              {/if}
            </header>
            {#if section === 'Bots y permisos' && !searching}
              <p class="team-state" data-state={teamState} role={teamState === 'team' ? undefined : 'status'}>
                {#if teamState === 'connecting'}Conectando con omabotd para cargar el equipo…
                {:else if teamState === 'loading'}Cargando el equipo…
                {:else if teamState === 'offline'}Sin conexión con omabotd: el estado de los bots no está al día y no puedes crear ni cambiar bots hasta que vuelva.
                {:else if teamState === 'alone'}Por ahora solo está {store.front ? nameOf(store.front) : 'el bot principal'}. Abre «Preparar el equipo» para añadir compañeros con una propuesta preparada.
                {:else}Cada bot indica si está disponible, trabajando o esperándote, y qué puedes hacer después.{/if}
              </p>
            {/if}
            <ul>
              {#each visible as item}
                <li>
                  <button class="row" type="button" data-target={item.target.kind} onclick={() => open(item.target)}>
                    {@render rowBody(item)}
                  </button>
                </li>
              {/each}
            </ul>
            {#if !visible.length && !searching}<p class="empty">Todavía no hay entradas en esta sección.</p>{/if}
          </section>
        {:else}
          <p role="status" class="empty">No hay ajustes que coincidan con la búsqueda.</p>
        {/each}
      </div>
    {:else}
    {#if store.view.kind === 'agent'}
      {#key `${store.view.botId ?? ''}:${store.view.tab ?? ''}`}
        <AgentEditor botId={store.view.botId} />
      {/key}
    {:else if store.view.kind === 'channel'}
      {#key store.view.channelId}
        <ChannelEditor channelId={store.view.channelId} />
      {/key}
    {:else if store.view.kind === 'appearance'}
      <AppearanceView />
    {:else if store.view.kind === 'onboarding'}
      {#if resumeBot}
        <Onboarding bot={resumeBot} review resumeAt={guideProgress(resumeBot.id)}
          onProgress={(progress, forgeFromConfig) => saveGuideProgress(resumeBot.id, progress, { review: true, forgeFromConfig })}
          onSkip={async () => { store.view = { kind: 'settings' }; }}
          onComplete={onOpenGuideChat} />
      {:else}
        <main class="readable" aria-labelledby="resume-guide-title">
          <h2 id="resume-guide-title">Retomar la guía</h2>
          <p role="status">{store.connected ? 'El bot principal aún no está disponible.' : 'Conecta con el servicio de omaBOT para revisar tu configuración.'}</p>
        </main>
      {/if}
    {:else if store.view.kind === 'team'}
      <TeamSetup fromSettings
        onExit={() => { if (store.front) onOpenGuideChat(store.front); else store.view = { kind: 'chat' }; }}
        onBack={() => void backToTeamRow()}
        onForge={() => { store.view = { kind: 'plugins' }; }} />
    {:else if store.view.kind === 'sharing'}
      <SharingView />
    {:else if store.view.kind === 'aux-models'}
      <AuxModelsView />
    {:else if store.view.kind === 'models'}
      <ModelsView />
    {:else if store.view.kind === 'usage'}
      <UsageView />
    {:else if store.view.kind === 'user'}
      <UserView />
    {:else if store.view.kind === 'vault'}
      <VaultView />
    {:else if store.view.kind === 'gateways'}
      <GatewaysView />
    {:else if store.view.kind === 'system'}
      <SystemView />
    {:else if store.view.kind === 'checks'}
      <CheckSettingsView />
    {:else if store.view.kind === 'plugins'}
      <PluginsView />
    {:else if store.view.kind === 'compaction'}
      <CompactionSettings />
    {/if}
    {/if}
    </svelte:element>
  </div>
</svelte:element>

<style>
  .settings { min-width: 0; min-height: 0; container-type: inline-size; background: var(--bg); }
  .layout {
    display: grid;
    grid-template-columns: minmax(190px, 220px) minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
    height: 100%;
  }
  .masthead {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px 24px;
    padding: 18px 24px;
    border-bottom: 1px solid var(--line);
  }
  h1, h2 { margin: 0; color: var(--text-strong); }
  h1 { font-size: 24px; }
  h2 { font-size: 20px; overflow-wrap: anywhere; }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    width: min(100%, 280px);
    padding: 0 10px;
    background: var(--bg-dark);
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 10px;
  }
  .search svg { flex: none; }
  .search input { min-width: 0; width: 100%; min-height: 40px; background: transparent; color: var(--text); border: 0; }
  .search input:focus-visible { outline: none; }
  .search:focus-within, button:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }
  /* El panel recibe el foco por programa (tabindex="-1") al abrir una página, para que el
     lector de pantalla y el teclado partan de ella (#770); no es un control, así que no lleva
     contorno. Los controles de dentro conservan el suyo. */
  .content:focus { outline: none; }
  nav {
    min-width: 0;
    overflow: auto;
    padding: 16px 10px;
    border-inline-end: 1px solid var(--line);
    background: var(--bg-dark);
  }
  nav button {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: 44px;
    margin-bottom: 4px;
    padding: 8px;
    text-align: start;
    color: var(--text);
    background: transparent;
    border: 1px solid transparent;
    border-radius: 10px;
    overflow-wrap: anywhere;
  }
  nav button:hover, nav button[aria-current] { background: var(--surface); }
  nav button[aria-current] { border-color: var(--blue); color: var(--text-strong); font-weight: 700; }
  .content { min-width: 0; min-height: 0; overflow: auto; }
  .content > :global(.page) { overflow: visible; }
  .readable { max-width: 800px; padding: 28px clamp(14px, 3cqw, 36px) 48px; margin-inline: auto; }
  .readable > :is(h2, section:not(:last-child)) { margin-bottom: 24px; }
  .section-head { display: flex; align-items: center; flex-wrap: wrap; justify-content: space-between; gap: 12px; margin-bottom: 14px; }
  .create {
    min-height: 44px;
    border: 1px solid var(--control-line);
    border-radius: 10px;
    background: var(--surface);
    color: var(--text-strong);
    padding: 6px 12px;
  }
  ul { margin: 0; padding: 0; list-style: none; }
  ul:not(:empty) { border: 1px solid var(--line); border-radius: 14px; background: var(--surface); }
  li + li { border-top: 1px solid var(--line); }
  .row {
    display: grid;
    grid-template-columns: 38px minmax(0, 1fr) 20px;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 66px;
    padding: 10px 12px;
    text-align: start;
    color: var(--muted);
    background: transparent;
    border: 0;
    border-radius: 10px;
  }
  button { cursor: pointer; }
  button:disabled { cursor: default; }
  button.row:hover, .create:hover:not(:disabled) { background: var(--surface-2); }
  .tile { display: grid; place-items: center; width: 38px; height: 38px; border-radius: 10px; background: var(--bg-dark); color: var(--blue); }
  .row-copy { display: grid; justify-items: start; gap: 3px; min-width: 0; overflow-wrap: anywhere; font-size: 13px; line-height: 1.4; }
  .row-copy strong { color: var(--text-strong); font-size: 15px; }
  .badge { background: var(--bg-dark); color: var(--yellow); border: 1px solid var(--line); border-radius: 999px; padding: 2px 6px; font-size: 12px; }
  .empty { color: var(--muted); }
  .team-state { margin: 0 0 14px; color: var(--muted); overflow-wrap: anywhere; }
  .team-state[data-state='offline'] { color: var(--error-text); }
  .availability { color: var(--text); }
  .availability b { color: var(--text-strong); }
  .availability[data-tone='free'] b { color: var(--green); }
  .availability[data-tone='busy'] b { color: var(--purple); }
  .availability[data-tone='waiting'] b { color: var(--yellow); }
  .availability[data-tone='problem'] b { color: var(--red); }
  .arrow { color: var(--muted); }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @container (max-width: 620px) {
    .settings .layout { display: block; overflow: auto; }
    .masthead { padding: 14px; }
    nav { padding: 8px 14px; border-inline-end: 0; border-bottom: 1px solid var(--line); }
    .content { overflow: visible; }
    .content :global(.page-inner) { padding-inline: 14px; }
  }
</style>
