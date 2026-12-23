<!--
  Resumen de Ajustes → General: lo que la app ya sabe, sin pedir nada nuevo. Cada dato lleva a donde
  se cambia. Sin conexión, o mientras no se ha leído, lo dice en vez de enseñar un cero.
-->
<script lang="ts">
  import Mascot from './Mascot.svelte';
  import { attentionSummary, withoutAnswered } from './inbox';
  import { lookFor, nameOf } from './look';
  import { engineStatus } from './status';
  import { store, type View } from './store.svelte';
  import { teamListState } from './team-status';

  let { onOpen, onTeam, notices }: {
    onOpen: (view: View) => void; onTeam: () => void;
    /** Avisos de Ajustes que no pasan por «Te necesita». */
    notices: { text: string; view: View }[];
  } = $props();

  const version = $derived(store.connection.daemon_version ?? store.status?.daemon_version);
  const link = $derived({
    connected: { text: 'Conectado', cls: 'ok' },
    connecting: { text: 'Conectando…', cls: 'warn' },
    disconnected: { text: 'Sin conexión', cls: 'bad' },
  }[store.connection.state]);
  const engineId = $derived(store.status?.default_engine);
  const engine = $derived(store.engines?.engines.find((entry) => entry.id === engineId));
  const engineState = $derived(engine && engineStatus(engine.status, engine.personal_session_only));
  const teamState = $derived(teamListState(store.connection.state, store.status !== null, store.bots.length));
  const busy = $derived(store.bots.filter((bot) => ['working', 'thinking'].includes(store.stateOf(bot.id))).length);
  const pending = $derived(withoutAnswered(store.attention, new Set(store.answeredKeys)));

  const shortcuts: { label: string; view: View }[] = [
    { label: 'Nuevo agente', view: { kind: 'agent', botId: null } },
    { label: 'Nuevo canal', view: { kind: 'channel', channelId: null } },
    { label: 'Complementos', view: { kind: 'plugins' } },
    { label: 'Pasarelas', view: { kind: 'gateways' } },
    { label: 'Uso', view: { kind: 'usage' } },
  ];
</script>

{#snippet go()}
  <svg class="go" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 5l7 7-7 7" /></svg>
{/snippet}

<section class="summary" aria-label="Cómo está omaBOT ahora">
  <div class="state">
    <button type="button" onclick={() => onOpen({ kind: 'system' })}>
      <span class="name">omaBOT{version ? ` ${version}` : ''}</span>
      <span class="pill {link.cls}">{link.text}</span>
      {@render go()}
    </button>
    <button type="button" onclick={() => onOpen({ kind: 'models' })}>
      <span class="name">Motor por defecto</span>
      <span class="value">{engine?.display_name ?? engineId ?? 'Sin confirmar'}</span>
      {#if store.connected && engineState}<span class="pill {engineState.cls}">{engineState.text}</span>{/if}
      {@render go()}
    </button>
    <button type="button" onclick={onTeam}>
      <span class="name">Equipo</span>
      {#if teamState === 'team' || teamState === 'alone'}
        <span class="value">{store.bots.length} {store.bots.length === 1 ? 'bot' : 'bots'}{busy ? ` · ${busy} trabajando` : ''}</span>
        <span class="faces" aria-hidden="true">
          {#each store.botOrder.slice(0, 5) as bot (bot.id)}<Mascot {...lookFor(bot)} state={store.stateOf(bot.id)} size={26} pad={1} still />{/each}
        </span>
      {:else}<span class="value">{teamState === 'offline' ? 'Sin confirmar' : 'Cargando…'}</span>{/if}
      {@render go()}
    </button>
  </div>

  <div class="pending">
    <div class="pending-head">
      <h3>Te necesita</h3>
      <span>{attentionSummary(pending.length, store.attentionLoad, store.connected)}</span>
      {#if pending.length}<button type="button" class="btn" onclick={() => onOpen({ kind: 'inbox' })}>Abrir «Te necesita»</button>{/if}
    </div>
    {#if pending.length || notices.length}
      <ul>
        {#each pending.slice(0, 3) as item (item.key)}
          {@const bot = store.botById(item.bot_id)}
          <li>
            <button type="button" onclick={() => onOpen({ kind: 'inbox', key: item.key })}>
              {#if bot}<span aria-hidden="true"><Mascot {...lookFor(bot)} state="waiting_approval" size={26} pad={1} still /></span>{/if}
              <span class="what">{item.title}{#if bot}<small>{nameOf(bot)}</small>{/if}</span>
              {@render go()}
            </button>
          </li>
        {/each}
        {#each notices as { text, view } (text)}
          <li><button type="button" onclick={() => onOpen(view)}><span class="mark" aria-hidden="true"></span><span class="what">{text}</span>{@render go()}</button></li>
        {/each}
      </ul>
    {/if}
  </div>

  <div class="shortcuts" role="group" aria-label="Accesos directos">
    {#each shortcuts as { label, view } (label)}
      <button type="button" class="btn" disabled={view.kind === 'agent' || view.kind === 'channel' ? !store.connected : false}
        onclick={() => onOpen(view)}>{label}</button>
    {/each}
  </div>
</section>

<style>
  .summary { display: grid; gap: 14px; margin-bottom: 26px; }
  .state, .pending { border-radius: var(--r-3); background: var(--surface); box-shadow: var(--lift-1), var(--edge); }
  .state { display: grid; padding: 6px; }
  button { font: inherit; color: inherit; cursor: pointer; }
  .state button, li button {
    display: flex; align-items: center; gap: 12px; width: 100%; min-width: 0; min-height: 48px; padding: 8px 12px;
    border: 0; border-radius: var(--r-2); background: transparent; text-align: start; transition: background-color var(--t-1);
  }
  .state button:hover, li button:hover { background: var(--neutral-wash); }
  button:focus-visible { outline: 2px solid var(--blue); outline-offset: -2px; }
  .state .name { flex: 1 1 auto; min-width: 0; color: var(--soft); font-weight: 700; overflow-wrap: anywhere; }
  .state .value { color: var(--text-strong); font-weight: 800; overflow-wrap: anywhere; }
  .state .pill { background: var(--bg-dark); }
  .faces { display: flex; }
  .go { flex: none; color: var(--muted); }
  .pending { padding: 16px 18px; }
  .pending-head { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 14px; }
  .pending-head > span { flex: 1 1 160px; color: var(--muted); }
  h3 { margin: 0; color: var(--text-strong); font-size: 16px; }
  ul { display: grid; margin: 10px -12px -8px; padding: 0; list-style: none; }
  li .what { display: grid; flex: 1; min-width: 0; color: var(--text-strong); overflow-wrap: anywhere; }
  .mark { flex: none; width: 10px; height: 10px; margin-inline: 9px; border-radius: 50%; background: var(--yellow); }
  li small { color: var(--muted); font-size: 13px; }
  .shortcuts { display: flex; flex-wrap: wrap; gap: 8px; }
  @container (max-width: 620px) {
    .state button { flex-wrap: wrap; gap: 4px 10px; }
    .state .go { display: none; }
  }
</style>
