<!--
  Ajustes → Uso (#38): tokens, coste y duración de los turnos por motor y por bot, en la
  ventana de hoy, de esta semana o de este mes (hora local del daemon). Los límites que pone
  la persona salen como barras con la marca de ritmo: la raya es lo que ha pasado de la
  ventana; si la barra va por delante, al ritmo actual se acaba antes del reinicio. Los avisos
  de límite de uso de la suscripción (#39) dicen cuándo se reinicia. omaBOT no inventa
  precios: sin coste informado por el motor, «—».
-->
<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import type { BudgetStatus, UsageBudget, UsageRange, UsageReport, UsageRow } from './types';
  import { HEALTH_LABEL, budgetHealth, costText, fmtTokens, fmtUsd, tokens, untilText } from './usage';

  const RANGES: { id: UsageRange; label: string }[] = [
    { id: 'day', label: 'Hoy' },
    { id: 'week', label: 'Esta semana' },
    { id: 'month', label: 'Este mes' },
  ];
  const WINDOW_LABEL: Record<UsageRange, string> = { day: 'al día', week: 'a la semana', month: 'al mes' };

  let range = $state<UsageRange>('day');
  let byEngine = $state<UsageReport | null>(null);
  let byBot = $state<UsageReport | null>(null);
  let byDay = $state<UsageReport | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let now = $state(Date.now());

  // Formulario de límite nuevo.
  let target = $state('');
  let window_ = $state<UsageRange>('day');
  let maxTokens = $state('');
  let maxUsd = $state('');
  let saving = $state(false);

  async function load() {
    if (!store.connected) return;
    loading = true;
    error = null;
    try {
      const r = range;
      const [e, b, d] = await Promise.all([
        api.usage(r, 'engine'),
        api.usage(r, 'bot'),
        r === 'day' ? Promise.resolve(null) : api.usage(r, 'day'),
      ]);
      byEngine = e;
      byBot = b;
      byDay = d;
      now = Date.now();
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  // Al cambiar de ventana, al conectar y con cada turno que informa de uso (con calma).
  let timer: ReturnType<typeof setTimeout> | null = null;
  $effect(() => {
    void range;
    void store.connected;
    void load();
  });
  $effect(() => {
    if (store.usageTick === 0) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => void load(), 1500);
    return () => {
      if (timer) clearTimeout(timer);
    };
  });

  const budgets = $derived(byEngine?.budgets ?? []);
  const maxRowTokens = $derived(Math.max(1, ...(byEngine?.rows ?? []).map((r) => tokens(r.totals))));
  const engineIds = $derived(
    [...new Set([...(store.engines?.engines ?? []).map((e) => e.id), ...(byEngine?.rows ?? []).map((r) => r.key)])].sort(),
  );

  $effect(() => {
    if (!store.engines && !store.enginesLoading) void store.loadEngines(false);
  });

  function budgetFor(row: UsageRow): BudgetStatus | undefined {
    const mine = budgets.filter((b) => b.budget.engine === row.key);
    return mine.find((b) => b.budget.window === range) ?? mine[0];
  }

  function limitOf(engine: string) {
    return byEngine?.limits.find((l) => l.engine === engine);
  }

  function describe(b: UsageBudget): string {
    const parts: string[] = [];
    if (b.max_tokens != null) parts.push(`${fmtTokens(b.max_tokens)} tokens`);
    if (b.max_cost_micros != null) parts.push(fmtUsd(b.max_cost_micros));
    return `${parts.join(' y ')} ${WINDOW_LABEL[b.window]}`;
  }

  function percent(f: number): string {
    return `${Math.round(f * 100)} %`;
  }

  function minutes(ms: number): string {
    const m = Math.round(ms / 60000);
    return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
  }

  async function save(list: UsageBudget[]) {
    saving = true;
    error = null;
    try {
      await api.setUsageBudgets(list);
      await load();
    } catch (err) {
      error = String(err);
    } finally {
      saving = false;
    }
  }

  async function addBudget() {
    const tokensN = maxTokens.trim() ? Number(maxTokens.replace(/[.\s_]/g, '')) : null;
    const usd = maxUsd.trim() ? Number(maxUsd.replace(',', '.')) : null;
    if (!target) return void (error = 'Elige un motor o un bot.');
    if ((tokensN == null || !(tokensN > 0)) && (usd == null || !(usd > 0)))
      return void (error = 'Pon un máximo de tokens o de dólares.');
    const [kind, id] = target.split(':', 2);
    const b: UsageBudget = {
      window: window_,
      ...(kind === 'engine' ? { engine: id } : { bot_id: id }),
      ...(tokensN && tokensN > 0 ? { max_tokens: Math.round(tokensN) } : {}),
      ...(usd && usd > 0 ? { max_cost_micros: Math.round(usd * 1_000_000) } : {}),
    };
    const rest = budgets
      .map((s) => s.budget)
      .filter((x) => !(x.engine === b.engine && x.bot_id === b.bot_id && x.window === b.window));
    await save([...rest, b]);
    maxTokens = '';
    maxUsd = '';
  }

  async function removeBudget(b: UsageBudget) {
    await save(budgets.map((s) => s.budget).filter((x) => x !== b));
  }
</script>

{#snippet totals(t: UsageRow['totals'])}
  <td class="num">
    {t.turns}
    {#if t.unverified_turns}
      <span class="soft"> · Uso no fiable ({t.unverified_turns} informes)</span>
    {/if}
  </td>
  <td class="num">{fmtTokens(t.input_tokens)}</td>
  <td class="num">{fmtTokens(t.output_tokens)}</td>
  <td class="num soft">{fmtTokens(t.cache_read_tokens + t.cache_write_tokens)}</td>
  <td class="num" class:unknown={t.cost_micros == null}>{costText(t)}</td>
  <td class="num soft">{minutes(t.duration_ms)}</td>
{/snippet}

{#snippet table(report: UsageReport | null, first: string)}
  {#if report && report.rows.length}
    <table>
      <thead>
        <tr>
          <th>{first}</th>
          <th class="num">Turnos</th>
          <th class="num">Entrada</th>
          <th class="num">Salida</th>
          <th class="num">Caché</th>
          <th class="num">Coste</th>
          <th class="num">Tiempo</th>
        </tr>
      </thead>
      <tbody>
        {#each report.rows as row (row.key)}
          <tr>
            <td>{row.label}</td>
            {@render totals(row.totals)}
          </tr>
        {/each}
      </tbody>
      {#if report.rows.length > 1}
        <tfoot>
          <tr>
            <td>Total</td>
            {@render totals(report.total)}
          </tr>
        </tfoot>
      {/if}
    </table>
  {:else}
    <p class="hint">Sin turnos con uso informado.</p>
  {/if}
{/snippet}

<section class="page">
  <div class="page-inner">
    <header>
      <div>
        <h1>Uso</h1>
        <p class="lede">
          Lo que gastan tus agentes, por motor y por bot. El coste es el que informa cada motor (hoy, Claude Code); si
          no lo da, verás «—»: omaBOT no inventa precios. Con un límite, la raya de la barra marca el ritmo: cuánto de
          la ventana ha pasado.
        </p>
      </div>
      <div class="ranges" role="tablist" aria-label="Ventana">
        {#each RANGES as r (r.id)}
          <button class="btn" class:primary={range === r.id} role="tab" aria-selected={range === r.id} onclick={() => (range = r.id)}>
            {r.label}
          </button>
        {/each}
      </div>
    </header>

    {#if error}<p class="result bad" role="alert">{error}</p>{/if}
    {#if !store.connected}
      <p class="hint">Sin conexión con omabotd.</p>
    {:else if !byEngine}
      <p class="hint">{loading ? 'Sumando…' : ''}</p>
    {:else}
      {#if byEngine.limits.length}
        <div class="card limits" role="status">
          {#each byEngine.limits as l (l.engine)}
            <p>
              <b>{l.engine}</b>: agotado el límite de uso de la suscripción ·
              {l.resets_at_ms
                ? `se reinicia ${untilText(l.resets_at_ms, now)} (a las ${new Date(l.resets_at_ms).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' })})`
                : 'sin hora de reinicio conocida'}
            </p>
          {/each}
        </div>
      {/if}

      <h2>Por motor</h2>
      <div class="card">
        {#if byEngine.rows.length}
          <ul class="bars">
            {#each byEngine.rows as row (row.key)}
              {@const b = budgetFor(row)}
              {@const limit = limitOf(row.key)}
              {@const health = b ? budgetHealth(b) : null}
              {@const fill = b ? Math.min(1, b.used_fraction) : tokens(row.totals) / maxRowTokens}
              <li>
                <div class="bar-head">
                  <b>{row.label}</b>
                  <span class="soft">
                    {fmtTokens(tokens(row.totals))} tokens · {costText(row.totals)} · {row.totals.turns}
                    {row.totals.turns === 1 ? 'turno' : 'turnos'}
                  </span>
                  {#if b && health}
                    <span class="pill {health === 'over' ? 'bad' : health === 'ok' ? 'ok' : 'warn'}">
                      {percent(b.used_fraction)} de {describe(b.budget)} · {HEALTH_LABEL[health]}
                      {#if b.used.unverified_turns} · incluye uso no fiable{/if}
                    </span>
                  {/if}
                  {#if limit}<span class="pill bad">límite de la suscripción</span>{/if}
                </div>
                <div
                  class="bar {health ?? 'share'}"
                  role="meter"
                  aria-valuemin="0"
                  aria-valuemax="100"
                  aria-valuenow={Math.round(fill * 100)}
                  aria-label={b ? `${row.label}: ${percent(b.used_fraction)} del límite` : `${row.label}: parte del uso`}
                >
                  <span class="fill" style="width: {fill * 100}%"></span>
                  {#if b}
                    <span class="pace" style="left: {b.elapsed_fraction * 100}%" title="Ha pasado el {percent(b.elapsed_fraction)} de la ventana"
                    ></span>
                  {/if}
                </div>
                {#if b}
                  <p class="hint">Se reinicia {untilText(b.window_end_ms, now)}.</p>
                {/if}
              </li>
            {/each}
          </ul>
          <p class="hint">
            Total: {fmtTokens(tokens(byEngine.total))} tokens ({fmtTokens(byEngine.total.input_tokens)} de entrada,
            {fmtTokens(byEngine.total.output_tokens)} de salida) · {costText(byEngine.total)}
          </p>
        {:else}
          <p class="hint">Aún no hay turnos con uso informado en esta ventana.</p>
        {/if}
      </div>

      <h2>Por bot</h2>
      <div class="card">{@render table(byBot, 'Bot')}</div>

      {#if byDay}
        <h2>Por día</h2>
        <div class="card">{@render table(byDay, 'Día')}</div>
      {/if}

      <h2>Límites</h2>
      <div class="card budgets">
        <p class="hint">
          Al pasar del 80 % queda apuntado en la actividad del bot; al llegar al 100 % no empieza turnos nuevos: sigue en
          su motor de respaldo o espera al reinicio de la ventana. Los tokens son de entrada y salida, sin caché; los
          dólares solo cuentan los turnos con coste informado.
        </p>
        {#if budgets.length}
          <ul class="budget-list">
            {#each budgets as s (`${s.budget.engine ?? s.budget.bot_id}:${s.budget.window}`)}
              {@const health = budgetHealth(s)}
              <li>
                <span><b>{s.label}</b> · {describe(s.budget)}</span>
                <span class="pill {health === 'over' ? 'bad' : health === 'ok' ? 'ok' : 'warn'}">
                  {percent(s.used_fraction)} · {HEALTH_LABEL[health]}
                  {#if s.used.unverified_turns} · incluye uso no fiable{/if}
                </span>
                <button class="btn" disabled={saving} onclick={() => removeBudget(s.budget)}>Quitar</button>
              </li>
            {/each}
          </ul>
        {/if}
        <form
          class="add"
          onsubmit={(e) => {
            e.preventDefault();
            void addBudget();
          }}
        >
          <label class="field">
            <span>De</span>
            <select class="input" bind:value={target}>
              <option value="" disabled>Elige…</option>
              <optgroup label="Motores">
                {#each engineIds as id (id)}<option value="engine:{id}">{id}</option>{/each}
              </optgroup>
              <optgroup label="Bots">
                {#each store.bots as b (b.id)}<option value="bot:{b.id}">{b.name}</option>{/each}
              </optgroup>
            </select>
          </label>
          <label class="field">
            <span>Ventana</span>
            <select class="input" bind:value={window_}>
              <option value="day">Día</option>
              <option value="week">Semana</option>
              <option value="month">Mes</option>
            </select>
          </label>
          <label class="field">
            <span>Tokens</span>
            <input class="input mono" inputmode="numeric" placeholder="500000" bind:value={maxTokens} />
          </label>
          <label class="field">
            <span>Dólares</span>
            <input class="input mono" inputmode="decimal" placeholder="5" bind:value={maxUsd} />
          </label>
          <button class="btn primary" type="submit" disabled={saving}>Poner límite</button>
        </form>
      </div>
    {/if}
  </div>
</section>

<style>
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 20px;
    flex-wrap: wrap;
  }
  h2 {
    margin: 8px 0 -6px;
    font-size: 13px;
    font-weight: 800;
    color: var(--muted);
    letter-spacing: 0.08em;
    text-transform: uppercase;
  }
  .ranges {
    display: flex;
    gap: 6px;
  }
  .soft {
    color: var(--muted);
  }
  .limits {
    border-color: var(--red);
  }
  .limits p {
    margin: 0;
  }
  .bars {
    list-style: none;
    margin: 0 0 12px;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .bar-head {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 8px 12px;
    margin-bottom: 6px;
  }
  .bar-head b {
    color: var(--text-strong);
    font-family: var(--mono);
  }
  .bar {
    position: relative;
    height: 12px;
    border-radius: 999px;
    background: var(--bg-dark);
    overflow: visible;
  }
  .fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: 999px;
    background: var(--blue);
  }
  .bar.share .fill {
    background: var(--cyan);
    opacity: 0.7;
  }
  .bar.ok .fill {
    background: var(--green);
  }
  .bar.ahead .fill,
  .bar.warn .fill {
    background: var(--yellow);
  }
  .bar.over .fill {
    background: var(--red);
  }
  .pace {
    position: absolute;
    top: -4px;
    bottom: -4px;
    width: 3px;
    margin-left: -1px;
    border-radius: 2px;
    background: var(--text-strong);
  }
  .bars .hint {
    margin: 4px 0 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13.5px;
  }
  th {
    text-align: left;
    color: var(--muted);
    font-weight: 800;
    font-size: 12px;
    padding: 0 8px 8px;
  }
  td {
    padding: 6px 8px;
    border-top: 1px solid var(--line);
  }
  tfoot td {
    font-weight: 900;
    color: var(--text-strong);
  }
  .num {
    text-align: right;
    font-family: var(--mono);
    white-space: nowrap;
  }
  td.soft {
    color: var(--muted);
  }
  .unknown {
    color: var(--muted);
  }
  .budgets {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .budgets > .hint {
    margin: 0;
  }
  .budget-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .budget-list li {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .budget-list li > span:first-child {
    flex: 1;
  }
  .add {
    display: grid;
    grid-template-columns: 2fr 1fr 1fr 1fr auto;
    gap: 10px;
    align-items: end;
  }
  @media (max-width: 900px) {
    .add {
      grid-template-columns: 1fr 1fr;
    }
  }
</style>
