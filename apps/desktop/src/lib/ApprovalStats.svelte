<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import { approvalDayLabel, approvalStatsView, automaticResolved, humanDetail, humanTargetLabel, humanTargetMet, type ApprovalStatsView } from './approval-stats';

  let state = $state<ApprovalStatsView>({ kind: 'loading' });

  onMount(() => {
    let active = true;
    api.approvalStats()
      .then(({ days }) => { if (active) state = { kind: 'ready', days }; })
      .catch((error) => { if (active) state = approvalStatsView(error); });
    return () => { active = false; };
  });
</script>

<section class="card approval-stats" aria-labelledby="approval-stats-title">
  <h3 id="approval-stats-title">Aprobaciones de todos los bots · últimos siete días</h3>
  <p class="hint">Objetivo: que te lleguen menos de 5 peticiones al día. «Resueltas solas» incluye las permitidas y denegadas automáticamente.</p>
  {#if state.kind === 'loading'}
    <p class="hint" role="status">Leyendo el resumen de aprobaciones…</p>
  {:else if state.kind === 'unsupported'}
    <p class="hint" role="status">Este servicio de omaBOT no ofrece el resumen de aprobaciones. Actualízalo para ver estos datos.</p>
  {:else if state.kind === 'error'}
    <p class="hint" role="alert">{state.message}</p>
  {:else}
    <div class="table-scroll" tabindex="0" aria-label="Tabla de aprobaciones; puedes desplazarte horizontalmente">
      <table>
        <caption>Recuento diario. El objetivo se cumple con 0 a 4 peticiones recibidas.</caption>
        <thead>
          <tr><th scope="col">Día</th><th scope="col">Te llegaron</th><th scope="col">Resueltas solas</th><th scope="col">Detalle</th></tr>
        </thead>
        <tbody>
          {#each state.days as day (day.date)}
            {@const today = day.date === state.days[state.days.length - 1]?.date}
            <tr>
              <th scope="row">{approvalDayLabel(day.date)}</th>
              {#if day.has_data}
                <td>
                  <strong>{day.human_received}</strong>
                  <span class="target" class:met={humanTargetMet(day, today)}>{humanTargetLabel(day, today)}</span>
                  {#if day.incomplete}<span class="incomplete">Puede faltar alguna petición.</span>{/if}
                </td>
                <td>{automaticResolved(day)}</td>
                <td>
                  <details>
                    <summary>Ver desglose</summary>
                    <span>{humanDetail(day)}</span>
                  </details>
                </td>
              {:else}
                <td colspan="3"><span class="no-data">Sin datos de ese día</span>{#if day.incomplete}<span class="incomplete"> Puede faltar alguna petición.</span>{/if}</td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

<style>
  h3 { margin: 0 0 .45rem; font-size: 1rem; }
  .table-scroll { overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; text-align: left; }
  caption { text-align: left; color: var(--muted, #777); font-size: .85rem; padding: 0 0 .5rem; }
  th, td { padding: .5rem .65rem; border-bottom: 1px solid var(--border, #ddd); vertical-align: top; }
  thead th { font-size: .82rem; }
  tbody th { white-space: nowrap; }
  .target { display: block; font-size: .78rem; color: var(--muted, #777); }
  .target.met { color: var(--success, #287a46); }
  .no-data, .incomplete { color: var(--muted, #777); }
  .incomplete { font-size: .8rem; }
  details summary { cursor: pointer; }
  details span { display: block; min-width: 20rem; margin-top: .35rem; color: var(--muted, #777); font-size: .82rem; }
</style>
