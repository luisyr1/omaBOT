<script lang="ts">
  import { tick } from 'svelte';
  import './settings.css';
  import AgentEditor from './AgentEditor.svelte';
  import { api, onDaemonEvent } from './api';
  import AppearanceView from './AppearanceView.svelte';
  import ChannelEditor from './ChannelEditor.svelte';
  import CheckSettingsView from './CheckSettingsView.svelte';
  import CompactionSettings from './CompactionSettings.svelte';
  import GatewaysView from './GatewaysView.svelte';
  import AuxModelsView from './AuxModelsView.svelte';
  import ModelsView from './ModelsView.svelte';
  import Mascot from './Mascot.svelte';
  import Onboarding from './Onboarding.svelte';
  import SettingsSummary from './SettingsSummary.svelte';
  import PluginsView from './PluginsView.svelte';
  import AgentImport from './AgentImport.svelte';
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
    agentSetting, channelSetting, groupSettings, matchesSetting, pageTarget, sectionAlerts, sectionForSetting,
    settingsNotices, SETTINGS_PAGES, type SettingsSection,
  } from './settings';
  import { highlight, hiddenMatches } from './settingsSearch';
  import { SKINS, skinState } from './skin';
  import { store, type View } from './store.svelte';
  import type { Bot } from './types';

  let { onOpenGuideChat }: { onOpenGuideChat: (bot: Bot) => void } = $props();

  interface Entry {
    section: SettingsSection;
    label: string;
    keywords: string;
    aliases?: string;
    hint?: string;
    target: View;
    bot?: Bot;
    availability?: Availability;
    notice?: string;
    /** Cómo está ahora, si se sabe: se lee sin tener que entrar. */
    current?: string;
  }

  let query = $state('');
  let selected = $state<SettingsSection>('General');
  let content = $state<HTMLElement>();
  let search = $state<HTMLInputElement>();
  let pauseReasons = $state<Record<string, string | undefined>>({});
  $effect(() => {
    const bots = store.botOrder.map((bot) => bot.id);
    if (!store.connected || store.view.kind !== 'settings') {
      pauseReasons = {};
      return;
    }
    let alive = true;
    let generation = 0;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      const request = ++generation;
      void Promise.all(bots.map(async (id) => {
        try {
          const reason = (await api.permissionMode(id)).pause_reason;
          return [id, reason ? `Automático en pausa: ${reason}` : undefined] as const;
        }
        catch { return [id, 'Permisos sin confirmar; abre su ficha para volver a intentar.'] as const; }
      })).then((rows) => {
        if (alive && request === generation) pauseReasons = Object.fromEntries(rows.filter((row) => row[1]));
      });
    };
    refresh();
    void onDaemonEvent((event) => {
      if (event.type === 'timeline_entry' && event.entry.kind === 'error'
        && event.entry.message.startsWith('Permisos automáticos en pausa:')) refresh();
    })
      .then((dispose) => { if (alive) unlisten = dispose; else dispose(); });
    window.addEventListener('focus', refresh);
    return () => { alive = false; unlisten?.(); window.removeEventListener('focus', refresh); };
  });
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
      target: pageTarget(page.kind),
      notice: notices[page.kind],
      current: currentValue(page.kind),
    }));
    pages.push(
      ...store.botOrder.map((bot): Entry => ({
        ...agentSetting(nameOf(bot)),
        hint: `${botLabel(bot)} · ${bot.engine === 'default' ? engineName ?? 'Motor predeterminado' : engineLabel(bot.engine)}`,
        bot,
        availability: teamAvailability(bot.id),
        notice: pauseReasons[bot.id],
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

  function currentValue(kind: string): string | undefined {
    const count = (n: number, one: string, many: string) => n ? `${n} ${n === 1 ? one : many}` : undefined;
    if (kind === 'appearance') {
      const { choice, available } = $skinState;
      return choice === 'omarchy' ? (available ? 'Omarchy' : SKINS.noche) : SKINS[choice];
    }
    if (!store.connected) return undefined;
    if (kind === 'team') return count(store.bots.length, 'bot en el equipo', 'bots en el equipo');
    if (kind === 'plugins') return count(store.plugins.length, 'conexión guardada', 'conexiones guardadas');
    if (kind === 'models') return engineName;
    return undefined;
  }
  const engineName = $derived.by(() => {
    const id = store.status?.default_engine;
    return id ? engineLabel(id) : undefined;
  });
  function engineLabel(id: string) {
    return store.engines?.engines.find((entry) => entry.id === id)?.display_name ?? id;
  }

  const sectionIntro: Record<SettingsSection, string> = {
    General: 'Cómo se ve omaBOT y qué sabe de ti.',
    'Bots y permisos': 'Quién está en el equipo, cómo es cada uno y qué puede hacer.',
    Canales: 'Espacios separados para cada tema, con sus miembros e instrucciones.',
    Pasarelas: 'Habla con el equipo desde fuera de esta ventana.',
    Motores: 'La IA con la que piensan tus bots y lo que consume.',
    'Privacidad y seguridad': 'Tus credenciales y quién puede usarlas.',
    Avanzado: 'Conexiones, disco y ajustes finos. Casi nunca hace falta tocarlos.',
  };
  /** Página abierta desde el índice: lleva «volver» a su sección. La guía y el equipo traen el suyo. */
  const detail = $derived(!['settings', 'onboarding', 'team'].includes(store.view.kind));
  const matches = $derived(searching
    ? sections.reduce((sum, { section, items }) =>
      sum + items.filter((item) => matchesSetting(query, item)).length + (creation(section) ? 1 : 0), 0)
    : 0);

  // La marca de sección viaja por la barra: se mide la fila activa y se mueve con `transform`.
  let nav = $state<HTMLElement>();
  let marker = $state<{ y: number; h: number }>();
  $effect(() => {
    void active;
    if (!nav) return;
    const measure = () => {
      const row = nav?.querySelector<HTMLElement>(`[data-section="${active}"]`);
      marker = row ? { y: row.offsetTop, h: row.offsetHeight } : undefined;
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(nav);
    return () => observer.disconnect();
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
    notices: 'M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 21h4',
    user: 'M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0zM4 20a8 6 0 0 1 16 0',
    usage: 'M4 20h16M7 16v-4m5 4V8m5 8V4',
    system: 'M4 5h16v14H4zM4 14h16m-12 3h.01',
    import: 'M10 4H5v16h5M20 12H10m4-4-4 4 4 4',
    sharing: 'M12 3v12m-4-4 4 4 4-4M5 15v5h14v-5',
    team: 'M9 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM3 20a6 5 0 0 1 12 0M17 8v6m-3-3h6',
    plugins: 'M8 4h8v4h4v8h-4v4H8v-4H4V8h4z',
    onboarding: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM15.5 8.5l-2 5-5 2 2-5z',
    gateways: 'M4 5h16v11H9l-5 4zM8 9h8m-8 3h6',
    models: 'M7 7h10v10H7zM10 3v4m4-4v4m-4 10v4m4-4v4M3 10h4m-4 4h4m10-4h4m-4 4h4',
    'aux-models': 'M12 4l1.8 4.7L18.5 10.5l-4.7 1.8L12 17l-1.8-4.7L5.5 10.5l4.7-1.8zM19 16v4m-2-2h4',
    vault: 'M5 11h14v9H5zM8 11V8a4 4 0 0 1 8 0v3m-4 4v2',
    checks: 'M4 6h9M4 12h6m-6 6h6m4-3 2.5 2.5L21 12',
    compaction: 'M4 12h16M12 3v6m-3-3 3 3 3-3m-3 15v-6m-3 3 3-3 3 3',
    channel: 'M10 4L6 20M18 4l-4 16M5 9h15M3 15h15',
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

  /** Del detalle a su fila del índice: el foco vuelve a donde se abrió. */
  async function backToIndex() {
    const view = store.view;
    const id = view.kind === 'agent' ? view.botId : view.kind === 'channel' ? view.channelId : undefined;
    choose(active);
    await tick();
    const rows = [...(content?.querySelectorAll<HTMLElement>('button.row') ?? [])];
    (rows.find((row) => row.dataset.target === view.kind && (!id || row.dataset.id === id)) ?? content)?.focus();
  }

  /** Flecha abajo pasa a los resultados e Intro abre el primero; Escape limpia la búsqueda. */
  function searchKey(event: KeyboardEvent) {
    if (!searching || event.isComposing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      query = '';
    } else if (event.key === 'ArrowDown' || event.key === 'Enter') {
      const first = content?.querySelector<HTMLElement>('button.row') ?? content?.querySelector<HTMLElement>('button.create:enabled');
      if (!first) return;
      event.preventDefault();
      if (event.key === 'Enter') first.click();
      else first.focus();
    }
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
{#snippet marked(text: string)}
  {#each highlight(text, searching ? query : '') as part}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
{/snippet}
{#snippet rowBody(item: Entry)}
  {@const found = searching ? hiddenMatches(query, item.keywords, `${item.label} ${item.hint ?? item.keywords}`) : []}
  <span class="tile" class:face={!!item.bot} aria-hidden="true">
    {#if item.bot}
      <Mascot {...lookFor(item.bot)} state={item.availability?.tone === 'unknown' ? 'sleeping' : store.stateOf(item.bot.id)} size={52} pad={0} />
    {:else}
      {@render icon(rowIcons[item.target.kind] ?? sectionIcons[item.section])}
    {/if}
  </span>
  <span class="row-copy">
    <strong>{@render marked(item.label)}</strong>
    <span>{@render marked(item.hint ?? item.keywords)}</span>
    {#if item.availability}
      <span class="availability" data-tone={item.availability.tone}>
        <b>{item.availability.label}</b> · {item.availability.next}
      </span>
    {/if}
    {#if item.current}<span class="current"><span class="sr-only">Ahora: </span>{item.current}</span>{/if}
    {#if item.notice}<span class="badge">{item.notice}</span>{/if}
    {#if found.length}<span class="found">Incluye: {#each found as word, i (word)}{i ? ', ' : ''}{@render marked(word)}{/each}</span>{/if}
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
          bind:this={search} bind:value={query} oninput={searchFromHere} onkeydown={searchKey} />
      </label>
    </header>
    <nav aria-label="Secciones de Ajustes" bind:this={nav}>
      {#if marker && !searching}
        <span class="marker" aria-hidden="true" style:height="{marker.h}px" style:transform="translateY({marker.y}px)"></span>
      {/if}
      {#each sections as { section, items } (section)}
        {@const alerts = sectionAlerts(items)}
        <button type="button" data-section={section} aria-current={!searching && active === section ? 'true' : undefined}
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
        {#if searching}
          <h2>Resultados de búsqueda</h2>
          {#if matches}<p class="count" role="status">{matches === 1 ? '1 ajuste coincide' : `${matches} ajustes coinciden`}</p>{/if}
        {/if}
        {#each sections.filter(({ section, items }) => searching
          ? items.some((item) => matchesSetting(query, item)) || !!creation(section)
          : section === active) as { section, items } (section)}
          {@const action = creation(section)}
          {@const visible = searching ? items.filter((item) => matchesSetting(query, item)) : items}
          {@const pages = visible.filter((item) => !item.bot)}
          {@const people = visible.filter((item) => item.bot)}
          <section class="group" class:enter={!searching} aria-label={section}>
            <header class="section-head">
              <span class="hero" aria-hidden="true">{@render icon(sectionIcons[section])}</span>
              <div class="section-title">
                <h2>{section}</h2>
                {#if !searching}<p>{sectionIntro[section]}</p>{/if}
              </div>
              {#if action}
                <button class="create" type="button" disabled={!store.connected} onclick={() => open(action.target)}>
                  <span aria-hidden="true">+</span> {action.label}
                </button>
              {/if}
            </header>
            {#if section === 'General' && !searching}<SettingsSummary onOpen={open} onTeam={() => choose('Bots y permisos')}
              notices={[...(notices.gateways ? [{ text: notices.gateways, view: { kind: 'gateways' } as View }] : []), ...(notices.user ? [{ text: `Sobre ti: ${notices.user}`, view: { kind: 'user' } as View }] : [])]} />{/if}
            {#if section === 'Bots y permisos' && !searching}
              <p class="team-state" data-state={teamState} role={teamState === 'team' ? undefined : 'status'}>
                {#if teamState === 'connecting'}Conectando con omabotd para cargar el equipo…
                {:else if teamState === 'loading'}Cargando el equipo…
                {:else if teamState === 'offline'}Sin conexión con omabotd: el estado de los bots no está al día y no puedes crear ni cambiar bots hasta que vuelva.
                {:else if teamState === 'alone'}Por ahora solo está {store.front ? nameOf(store.front) : 'el bot principal'}. Abre «Preparar el equipo» para añadir compañeros con una propuesta preparada.
                {:else}Cada bot indica si está disponible, trabajando o esperándote, y qué puedes hacer después.{/if}
              </p>
            {/if}
            {#each [pages, people] as list}
              {#if list.length}
                <ul class:people={list === people}>
                  {#each list as item}
                    <li>
                      <button class="row" type="button" data-target={item.target.kind} onclick={() => open(item.target)}
                        data-id={item.target.kind === 'agent' ? item.target.botId : item.target.kind === 'channel' ? item.target.channelId : undefined}>
                        {@render rowBody(item)}
                      </button>
                    </li>
                  {/each}
                </ul>
              {/if}
            {/each}
            {#if !visible.length && !searching}<p class="empty">Todavía no hay entradas en esta sección.</p>{/if}
          </section>
        {:else}
          <div class="nothing">
            <span aria-hidden="true"><Mascot {...lookFor(store.front)} state="sleeping" size={84} pad={6} /></span>
            <p role="status" class="empty">No hay ajustes que coincidan con la búsqueda.</p>
          </div>
        {/each}
      </div>
    {:else}
    <div class="pane" class:still={store.view.kind === 'team'}>
    {#if detail}
      <div class="back-bar">
        <button type="button" class="back" onclick={() => void backToIndex()}>
          {@render icon('M15 5l-7 7 7 7')}<span class="sr-only">Volver a </span>{active}
        </button>
      </div>
    {/if}
    {#if store.view.kind === 'agent'}
      {#key `${store.view.botId ?? ''}:${store.view.tab ?? ''}:${store.view.design ?? ''}`}
        <AgentEditor botId={store.view.botId} designId={store.view.design} />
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
    {:else if store.view.kind === 'import'}
      <AgentImport />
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
    </div>
    {/if}
    </svelte:element>
  </div>
</svelte:element>

<style>
  .settings { min-width: 0; min-height: 0; container-type: inline-size; background: var(--bg); }
  .layout {
    display: grid;
    grid-template-columns: minmax(200px, 236px) minmax(0, 1fr);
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
    padding: 18px 24px 14px;
  }
  h1, h2 { margin: 0; color: var(--text-strong); }
  h1 { font-size: 28px; font-weight: 800; letter-spacing: -0.01em; }
  h2 { font-size: 22px; font-weight: 800; overflow-wrap: anywhere; }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    width: min(100%, 320px);
    padding: 0 12px;
    background: var(--bg-dark);
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 999px;
    transition: border-color var(--t-1), background-color var(--t-1);
  }
  .search:hover { border-color: var(--control-line); }
  .search svg { flex: none; }
  .search input { min-width: 0; width: 100%; min-height: 40px; background: transparent; color: var(--text); border: 0; }
  .search input::placeholder { color: var(--muted); }
  .search input:focus-visible { outline: none; }
  .search:focus-within, button:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }
  /* El panel recibe el foco por programa (tabindex="-1") al abrir una página, para que el
     lector de pantalla y el teclado partan de ella (#770); no es un control, así que no lleva
     contorno. Los controles de dentro conservan el suyo. */
  .content:focus { outline: none; }
  nav { position: relative; min-width: 0; overflow: auto; padding: 10px 12px 16px 16px; }
  .marker {
    position: absolute;
    inset: 0 12px auto 16px;
    border-radius: var(--r-2);
    background: var(--surface);
    box-shadow: var(--edge);
    transition: transform var(--t-2) var(--ease-in-out);
    pointer-events: none;
  }
  .marker::before {
    content: '';
    position: absolute;
    inset: 12px auto 12px 0;
    width: 3px;
    border-radius: 3px;
    background: var(--blue);
  }
  nav button {
    position: relative;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 44px;
    margin-bottom: 4px;
    padding: 8px 10px 8px 14px;
    text-align: start;
    color: var(--muted);
    background: transparent;
    border: 0;
    border-radius: var(--r-2);
    overflow-wrap: anywhere;
    transition: color var(--t-1), background-color var(--t-1);
  }
  nav button:hover { color: var(--text); background: var(--neutral-wash); }
  nav button[aria-current] { color: var(--text-strong); font-weight: 700; background: transparent; }
  nav button[aria-current] :global(svg) { color: var(--blue); }
  .content { min-width: 0; min-height: 0; overflow: auto; }
  .pane { min-width: 0; animation: pane-in var(--t-3) var(--ease-out) backwards; }
  .pane > :global(.page) { overflow: visible; }
  /* El equipo mide su propia posición para no moverse (#128): solo se funde. */
  .pane.still { animation-name: fade-in; }
  .group.enter { animation: group-in var(--t-3) var(--ease-out) backwards; }
  @keyframes pane-in { from { opacity: 0; transform: translateY(18px); } }
  @keyframes fade-in { from { opacity: 0; } }
  @keyframes group-in { from { opacity: 0; transform: translateY(10px); } }
  .back-bar { max-width: 1100px; margin-inline: auto; padding: 14px 24px 0; }
  .back-bar + :global(.page > .page-inner) { padding-top: 12px; }
  .back {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 4px 14px 4px 6px;
    border: 0;
    border-radius: 999px;
    background: transparent;
    color: var(--muted);
    font-weight: 700;
    transition: color var(--t-1), background-color var(--t-1);
  }
  .back:hover { color: var(--text-strong); background: var(--surface); }
  .back :global(svg) { transition: transform var(--t-2) var(--ease-spring); }
  .back:hover :global(svg) { transform: translateX(-3px); }
  .readable { max-width: 860px; padding: 14px clamp(14px, 3cqw, 36px) 56px; margin-inline: auto; }
  .readable > section:not(:last-child) { margin-bottom: 32px; }
  .count { margin: 4px 0 22px; color: var(--muted); font-size: 14px; }
  .section-head { display: flex; align-items: center; flex-wrap: wrap; gap: 12px 16px; margin-bottom: 20px; }
  .section-title { flex: 1 1 200px; min-width: 0; }
  .section-title p { margin: 3px 0 0; color: var(--muted); line-height: 1.45; }
  .hero, .tile { display: grid; place-items: center; flex: none; color: var(--blue); }
  .hero {
    width: 48px;
    height: 48px;
    border-radius: var(--r-2);
    background: color-mix(in srgb, var(--blue) 14%, var(--bg));
    box-shadow: var(--edge);
  }
  .hero :global(svg) { width: 24px; height: 24px; }
  .create {
    min-height: 44px;
    border: 1px solid var(--control-line);
    border-radius: var(--r-2);
    background: var(--surface);
    color: var(--text-strong);
    padding: 6px 16px;
    font-weight: 700;
    transition: background-color var(--t-1), transform var(--t-1);
  }
  .create:hover:not(:disabled) { background: var(--selection); }
  .create:active:not(:disabled) { transform: scale(0.97); }
  .create:disabled { opacity: 0.5; }
  ul { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr)); gap: 12px; margin: 0; padding: 0; list-style: none; }
  ul + ul { margin-top: 24px; }
  li { display: grid; min-width: 0; }
  .row {
    display: grid;
    grid-template-columns: 44px minmax(0, 1fr) 20px;
    align-items: start;
    gap: 14px;
    width: 100%;
    min-height: 92px;
    padding: 16px 14px 16px 16px;
    text-align: start;
    color: var(--muted);
    background: var(--surface);
    border: 1px solid transparent;
    border-radius: var(--r-3);
    box-shadow: var(--lift-1), var(--edge);
    transition: transform var(--t-2) var(--ease-out), border-color var(--t-1);
  }
  button { cursor: pointer; }
  button:disabled { cursor: default; }
  .row:hover { border-color: var(--control-line); transform: translateY(-2px); }
  .row:active { transform: scale(0.985); transition-duration: var(--t-1); }
  .tile { width: 44px; height: 44px; border-radius: var(--r-2); background: var(--bg-dark); }
  .people .row { grid-template-columns: 60px minmax(0, 1fr) 20px; align-items: center; }
  .tile.face { width: 60px; height: 60px; background: transparent; }
  .row-copy { display: grid; justify-items: start; gap: 4px; min-width: 0; overflow-wrap: anywhere; font-size: 13.5px; line-height: 1.4; }
  .row-copy strong { color: var(--text-strong); font-size: 16px; }
  .current { margin-top: 4px; padding: 2px 10px; border-radius: 999px; background: var(--bg-dark); color: var(--text); font-size: 12.5px; font-weight: 700; }
  .found { color: var(--soft); font-size: 12.5px; }
  mark { padding: 0 1px; border-radius: 3px; background: color-mix(in srgb, var(--blue) 30%, transparent); color: var(--text-strong); }
  .badge { background: var(--bg-dark); color: var(--yellow); border: 1px solid var(--line); border-radius: 999px; padding: 2px 8px; font-size: 12px; }
  .nothing { display: grid; justify-items: center; gap: 8px; padding: 56px 16px; text-align: center; }
  .empty { margin: 0; color: var(--muted); }
  .team-state { margin: 0 0 16px; color: var(--muted); overflow-wrap: anywhere; }
  .team-state[data-state='offline'] { color: var(--error-text); }
  .availability { color: var(--text); }
  .availability b { color: var(--text-strong); }
  .availability[data-tone='free'] b { color: var(--green); }
  .availability[data-tone='busy'] b { color: var(--purple); }
  .availability[data-tone='waiting'] b { color: var(--yellow); }
  .availability[data-tone='problem'] b { color: var(--red); }
  .arrow { align-self: center; color: var(--muted); opacity: 0.55; transition: transform var(--t-2) var(--ease-spring), opacity var(--t-1); }
  .row:is(:hover, :focus-visible) .arrow { opacity: 1; transform: translateX(3px); }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @media (prefers-reduced-motion: reduce) {
    .pane, .group.enter { animation: none; }
    .row:hover, .row:active, .create:active:not(:disabled), .back:hover :global(svg), .row:is(:hover, :focus-visible) .arrow { transform: none; }
  }
  @container (max-width: 620px) {
    .settings .layout { display: block; overflow: auto; }
    .masthead { padding: 14px; }
    .search { width: 100%; }
    /* Con poco ancho, las secciones son fichas que saltan de línea: todas a la vista sin empujar tanto. */
    nav { display: flex; flex-wrap: wrap; gap: 6px; padding: 4px 14px 10px; }
    .marker { display: none; }
    nav button { flex: none; width: auto; margin: 0; padding: 6px 12px; gap: 7px; background: var(--bg-dark); font-size: 14px; }
    nav button[aria-current] { background: var(--surface); box-shadow: inset 0 0 0 1px var(--blue); }
    .content { overflow: visible; }
    .content :global(.page-inner) { padding-inline: 14px; }
    .back-bar { padding: 8px 8px 0; }
  }
</style>
