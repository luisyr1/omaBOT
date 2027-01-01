<script lang="ts">
  // Parte diario (#356): la tarjeta que publica omabotd cada día en el canal del Coordinador,
  // hecha sin modelo y editada en su sitio. Una sección por cosa, con su recuento; cada
  // elemento abre donde se atiende (la bandeja, la tarea o el bot). Los datos llegan con
  // `list_briefs` y `brief_changed`; el texto del mensaje es lo que ve quien no tiene tarjeta.
  import { store } from './store.svelte';
  import type { Brief, BriefItem, BriefSection } from './types';
  import { costText, fmtTokens, tokens } from './usage';

  let { brief }: { brief: Brief } = $props();

  const c = $derived(brief.content);
  const runs = $derived(c.routine_runs ?? {});
  const runTotal = $derived((runs.ok ?? 0) + (runs.silent ?? 0) + (runs.failed ?? 0) + (runs.skipped ?? 0));

  const sections = $derived(
    [
      { id: 'needs', title: 'Te necesita', tone: 'warn', s: c.needs_you },
      { id: 'prs', title: 'PR listos para aprobar', tone: 'ok', s: c.ready_prs },
      { id: 'done', title: 'Cerradas', tone: 'ok', s: c.done },
      { id: 'failed', title: 'Fallidas', tone: 'bad', s: c.failed },
      { id: 'progress', title: 'En marcha', tone: '', s: c.in_progress },
      { id: 'suggestions', title: 'Sugerencias sin decidir', tone: '', s: c.suggestions },
      { id: 'waits', title: 'Esperas por el límite de uso', tone: '', s: c.usage_waits },
    ].filter((x) => (x.s?.total ?? 0) > 0) as { id: string; title: string; tone: string; s: BriefSection }[],
  );

  const quiet = $derived(sections.length === 0 && runTotal === 0 && (c.routine_trouble?.total ?? 0) === 0);

  function day(ms: number): string {
    return new Date(ms).toLocaleDateString('es-ES', { weekday: 'long', day: 'numeric', month: 'long' });
  }
  function time(ms: number): string {
    return new Date(ms).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' });
  }
  function hours(ms: number): string {
    const min = Math.floor(ms / 60000);
    const h = Math.floor(min / 60);
    const m = min % 60;
    if (!h) return `${m} min`;
    return m ? `${h} h ${m} min` : `${h} h`;
  }

  /** ¿Se puede abrir? */
  const linked = (i: BriefItem) => !!(i.key || i.task_id || i.bot_id);

  /** Abre donde se atiende: la bandeja (lo que sale de ella), la tarea o el chat del bot. */
  function open(i: BriefItem) {
    if (i.key) return void (store.view = { kind: 'inbox', key: i.key });
    if (i.task_id) return store.openTasks({ taskId: i.task_id });
    const bot = store.botById(i.bot_id);
    if (bot) void store.openBot(bot);
  }

  const runParts = $derived(
    [
      [runs.ok ?? 0, 'con informe', 'con informe'],
      [runs.silent ?? 0, 'sin novedades', 'sin novedades'],
      [runs.failed ?? 0, 'fallida', 'fallidas'],
      [runs.skipped ?? 0, 'sin turno', 'sin turno'],
    ]
      .filter(([n]) => (n as number) > 0)
      .map(([n, one, many]) => `${n} ${n === 1 ? one : many}`),
  );

</script>

<article class="brief" aria-label="Parte del día">
  <header>
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" style="stroke-width: 2.2; stroke-linecap: round; stroke-linejoin: round"><rect x="4" y="3" width="16" height="18" rx="2"></rect><path d="M8 8h8M8 12h8M8 16h5"></path></svg>
    <div>
      <h2>Parte del día</h2>
      <span class="sub">{day(brief.created_at_ms)} · desde {day(brief.since_ms) === day(brief.created_at_ms) ? 'hoy' : day(brief.since_ms)} a las {time(brief.since_ms)}</span>
    </div>
  </header>

  {#if quiet}
    <p class="quiet">Todo tranquilo: nada te espera y no ha pasado nada desde el parte anterior.</p>
  {/if}

  {#each sections as sec (sec.id)}
    <section class={sec.tone}>
      <h3>{sec.title} <span class="count">{sec.s.total}</span></h3>
      <ul>
        {#each sec.s.items ?? [] as item, i (i)}
          <li>
            {#if linked(item)}
              <button class="link" onclick={() => open(item)}>{item.title}</button>
            {:else}
              {item.title}
            {/if}
          </li>
        {/each}
        {#if sec.s.total > (sec.s.items?.length ?? 0)}
          <li class="more">… y {sec.s.total - (sec.s.items?.length ?? 0)} más</li>
        {/if}
      </ul>
    </section>
  {/each}

  {#if runTotal > 0 || (c.routine_trouble?.total ?? 0) > 0}
    <section class={(c.routine_trouble?.total ?? 0) > 0 ? 'bad' : ''}>
      <h3>Rutinas {#if runTotal > 0}<span class="count">{runTotal}</span>{/if}</h3>
      {#if runParts.length}
        <p class="runs">{runParts.join(' · ')}</p>
      {/if}
      {#if c.routine_trouble?.items?.length}
        <ul>
          {#each c.routine_trouble.items as item, i (i)}
            <li><button class="link" onclick={() => open(item)}>{item.title}</button></li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if c.approvals_yesterday && c.approvals_yesterday.rules + c.approvals_yesterday.judge + (c.approvals_yesterday.alone ?? 0) > 0}
    {@const a = c.approvals_yesterday}
    {@const all = a.rules + a.judge + (a.alone ?? 0)}
    <p>Ayer, el equipo permitió automáticamente {all} {all === 1 ? 'acción' : 'acciones'}.</p>
  {/if}
  {#if c.usage_yesterday}
    {@const u = c.usage_yesterday}
    <section>
      <h3>Uso de ayer</h3>
      <p class="runs">
        <button class="link" onclick={() => (store.view = { kind: 'usage' })}>
          {u.turns} {u.turns === 1 ? 'turno' : 'turnos'} · {fmtTokens(tokens(u))} tokens ({fmtTokens(u.input_tokens)} de entrada,
          {fmtTokens(u.output_tokens)} de salida) · coste {costText(u)}
        </button>
      </p>
    </section>
  {/if}

  <footer>
    {#if c.awake_ms && c.awake_ms >= 60000}
      <span>Equipo despierto {hours(c.awake_ms)}</span> ·
    {/if}
    <span>Actualizado a las {time(brief.updated_at_ms)}</span>
  </footer>
</article>

<style>
  .brief {
    align-self: stretch;
    border: 1px solid var(--line);
    background: var(--bg-dark);
    border-radius: var(--r-4);
    padding: 18px 20px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--blue);
  }
  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 800;
    color: var(--text-strong);
  }
  .sub {
    font-size: 13px;
    color: var(--muted);
  }
  section {
    --tone: var(--soft);
  }
  section.warn {
    --tone: var(--yellow);
  }
  section.ok {
    --tone: var(--green);
  }
  section.bad {
    --tone: var(--red);
  }
  h3 {
    margin: 0 0 4px;
    font-size: 14px;
    font-weight: 800;
    color: var(--soft);
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .count {
    font-size: 12px;
    font-weight: 800;
    min-width: 20px;
    padding: 0 6px;
    border-radius: 10px;
    background: var(--surface);
    color: var(--tone);
    text-align: center;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 14px;
  }
  li {
    overflow-wrap: anywhere;
  }
  .link {
    border: 0;
    margin: 0 -8px;
    padding: 5px 8px;
    border-radius: var(--r-1);
    background: transparent;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background var(--t-1), color var(--t-1);
  }
  .link:hover,
  .link:focus-visible {
    background: var(--surface);
    color: var(--text-strong);
  }
  .more,
  .runs,
  .quiet {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
  }
  footer {
    font-size: 12px;
    color: var(--muted);
  }
</style>
