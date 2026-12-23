<script lang="ts">
  import { onMount } from 'svelte';
  import './work-views.css';
  import { api } from './api';
  import { approvalDayLabel, approvalStatsView, automaticResolved, humanDetail, humanTargetLabel, humanTargetMet, type ApprovalStatsView } from './approval-stats';

  /** Cómo se llama el bot principal, que puede responder por la persona. */
  let { front }: { front?: string } = $props();
  let state = $state<ApprovalStatsView>({ kind: 'loading' });

  /** Alto de la barra de cada día; el eje llega como poco al objetivo, para poder comparar. */
  const top = $derived(state.kind === 'ready' ? Math.max(6, ...state.days.map((day) => (day.has_data ? day.human_received : 0))) : 6);
  const barHeight = (day: { has_data: boolean; human_received: number }) => (day.has_data ? (60 * day.human_received) / top : 0);

  onMount(() => {
    let active = true;
    api.approvalStats()
      .then(({ days }) => { if (active) state = { kind: 'ready', days }; })
      .catch((error) => { if (active) state = approvalStatsView(error); });
    return () => { active = false; };
  });
</script>

<section class="card approval-stats wv" aria-labelledby="approval-stats-title">
  <h3 id="approval-stats-title">Aprobaciones de todos los bots · últimos siete días</h3>
  <p class="hint">Objetivo: que te lleguen menos de 5 peticiones al día. «Resueltas solas» incluye las permitidas y denegadas automáticamente.</p>
  {#if state.kind === 'loading'}
    <p class="hint" role="status">Leyendo el resumen de aprobaciones…</p>
  {:else if state.kind === 'unsupported'}
    <p class="hint" role="status">Este servicio de omaBOT no ofrece el resumen de aprobaciones. Actualízalo para ver estos datos.</p>
  {:else if state.kind === 'error'}
    <p class="hint" role="alert">{state.message}</p>
  {:else}
    <ol class="week" aria-hidden="true">
      {#each state.days as day (day.date)}
        <li class:over={day.has_data && day.human_received >= 5} class:none={!day.has_data}>
          <span class="count">{day.has_data ? day.human_received : '·'}</span>
          <svg viewBox="0 0 10 60" preserveAspectRatio="none"><rect y={60 - barHeight(day)} width="10" height={barHeight(day)} /></svg>
          <span>{approvalDayLabel(day.date)}</span>
        </li>
      {/each}
    </ol>
    <div class="table-scroll" tabindex="0" aria-label="Tabla de aprobaciones; puedes desplazarte horizontalmente">
      <!-- svelte-ignore a11y_no_redundant_roles -->
      <table role="table">
        <caption>Recuento diario. El objetivo se cumple con 0 a 4 peticiones recibidas.</caption>
        <thead role="rowgroup">
          <tr role="row"><th scope="col" role="columnheader">Día</th><th scope="col" role="columnheader">Te llegaron</th><th scope="col" role="columnheader">Resueltas solas</th><th scope="col" role="columnheader">Detalle</th></tr>
        </thead>
        <tbody role="rowgroup">
          {#each state.days as day (day.date)}
            {@const today = day.date === state.days[state.days.length - 1]?.date}
            <tr role="row">
              <th scope="row" role="rowheader">{approvalDayLabel(day.date)}</th>
              {#if day.has_data}
                <td role="cell">
                  <strong>{day.human_received}</strong>
                  <span class="target" class:met={humanTargetMet(day, today)}>{humanTargetLabel(day, today)}</span>
                  {#if day.incomplete}<span class="incomplete">Puede faltar alguna petición.</span>{/if}
                </td>
                <td role="cell">{automaticResolved(day)}</td>
                <td role="cell">
                  <details>
                    <summary>Ver desglose</summary>
                    <span>{humanDetail(day, front)}</span>
                  </details>
                </td>
              {:else}
                <td colspan="3" role="cell"><span class="no-data">Sin datos de ese día</span>{#if day.incomplete}<span class="incomplete"> Puede faltar alguna petición.</span>{/if}</td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

<style>
  .approval-stats { border: 0; box-shadow: var(--edge), var(--lift-1); font-weight: 500; }
  h3 { margin: 0 0 .45rem; font-size: 1rem; color: var(--text-strong); }
  .hint { margin: 0; }
  .week { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 6px; margin: 18px 0 14px; padding: 0; list-style: none; text-align: center; font-size: 12px; color: var(--muted); }
  .week li { display: grid; justify-items: center; gap: 5px; min-width: 0; }
  .week svg { width: min(26px, 70%); height: 60px; border-bottom: 1px solid var(--line); }
  .week rect { fill: var(--green); }
  .week .over rect { fill: var(--yellow); }
  .week .count { font-size: 13px; font-weight: 700; color: var(--text-strong); }
  .week .none .count { color: var(--muted); }
  .week span:last-child { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .table-scroll { overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; text-align: left; font-size: 13.5px; }
  caption { text-align: left; color: var(--muted); font-size: .85rem; padding: 0 0 .5rem; }
  th, td { padding: .5rem .65rem; border-top: 1px solid var(--line); vertical-align: top; }
  thead th { border: 0; font-size: 12px; font-weight: 600; color: var(--muted); }
  tbody th { white-space: nowrap; font-weight: 600; }
  .target { display: block; font-size: .78rem; color: var(--muted); }
  .target.met { color: var(--green); }
  .no-data, .incomplete { color: var(--muted); }
  .incomplete { font-size: .8rem; }
  details summary { cursor: pointer; }
  details span { display: block; min-width: min(20rem, 60cqi); margin-top: .35rem; color: var(--muted); font-size: .82rem; }
  /* En estrecho el desglose baja a su propia línea y la tabla cabe sin desplazarse. */
  @container (max-width: 560px) {
    .week { gap: 3px; }
    .week span:last-child { font-size: 11px; line-height: 1.25; }
    thead tr, tbody tr { display: grid; grid-template-columns: 5.2rem minmax(0, 1.5fr) minmax(0, 1fr); gap: 0 10px; }
    tbody tr { padding-block: 10px; border-top: 1px solid var(--line); }
    th, td { padding: 0; border: 0; }
    thead th:last-child { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    tbody td:nth-child(4) { grid-column: 2 / -1; margin-top: 4px; }
    td[colspan] { grid-column: 2 / -1; }
    details span { min-width: 0; }
  }
</style>
