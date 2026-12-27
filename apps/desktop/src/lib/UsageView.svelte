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
  import { lookFor } from './look';
  import Mascot from './Mascot.svelte';
  import './work-views.css';
  import type { BudgetStatus, UsageBudget, UsageRange, UsageReport, UsageRow } from './types';
  import { HEALTH_LABEL, askedText, askedTurns, budgetHealth, costText, fmtTokens, fmtUsd, tokens, untilText } from './usage';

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

  // Gráfico por día: una sola serie (entrada y salida, sin caché), con todos los días de la ventana.
  // Se dibuja al ancho real de la tarjeta: en una ventana estrecha los rótulos no encogen.
  let plotWidth = $state(640);
  const CHART = $derived({ w: Math.max(240, plotWidth), h: 190, top: 14, bottom: 26, left: 44 });
  /** Escalón «redondo» de los ejes: 1, 2 o 5 por su potencia de diez. */
  function niceStep(max: number, ticks = 4): number {
    const raw = Math.max(1, max / ticks);
    const base = 10 ** Math.floor(Math.log10(raw));
    return base * ([1, 2, 5, 10].find((m) => m * base >= raw) ?? 10);
  }
  const days = $derived.by(() => {
    if (!byDay?.rows.length) return null;
    const known = new Map(byDay.rows.map((row) => [row.key, row]));
    const keys = byDay.rows.map((row) => row.key).sort();
    const filled: { key: string; row?: UsageRow }[] = [];
    // Los días sin turnos también se ven: un hueco en el eje, no una barra que falta.
    if (keys.every((key) => /^\d{4}-\d{2}-\d{2}$/.test(key))) {
      const end = Date.parse(`${keys.at(-1)}T00:00:00Z`);
      for (let at = Date.parse(`${keys[0]}T00:00:00Z`); at <= end && filled.length < 62; at += 86_400_000) {
        const key = new Date(at).toISOString().slice(0, 10);
        filled.push({ key, row: known.get(key) });
      }
    } else for (const key of keys) filled.push({ key, row: known.get(key) });
    const values = filled.map(({ row }) => (row ? tokens(row.totals) : 0));
    const step = niceStep(Math.max(...values));
    const max = Math.max(step, Math.ceil(Math.max(...values) / step) * step);
    const slot = (CHART.w - CHART.left) / filled.length;
    const plot = CHART.h - CHART.top - CHART.bottom;
    const bar = Math.min(34, Math.max(3, slot * 0.6));
    // En una ventana larga no caben todas las fechas: se rotula una de cada tantas.
    const every = Math.ceil(filled.length / Math.max(1, Math.floor((CHART.w - CHART.left) / 46)));
    return {
      ticks: Array.from({ length: Math.round(max / step) + 1 }, (_, i) => ({ value: i * step, y: CHART.h - CHART.bottom - (plot * i * step) / max })),
      bars: filled.map(({ key, row }, i) => {
        const height = (plot * values[i]) / max;
        const x = CHART.left + slot * i;
        return { key, row, value: values[i], slot: x, slotWidth: slot, x: x + (slot - bar) / 2, width: bar, height, y: CHART.h - CHART.bottom - height,
          label: dayLabel(key, filled.length > 7), named: i % every === 0 };
      }),
      peak: Math.max(...values),
    };
  });
  function dayLabel(key: string, short: boolean): string {
    const at = Date.parse(`${key}T12:00:00Z`);
    if (Number.isNaN(at)) return key;
    return new Date(at).toLocaleDateString('es-ES', short ? { day: 'numeric', month: 'numeric', timeZone: 'UTC' } : { weekday: 'short', day: 'numeric', timeZone: 'UTC' });
  }
  /** Barra con la punta redondeada y la base recta. */
  function barPath(b: { x: number; y: number; width: number; height: number }): string {
    const r = Math.min(4, b.width / 2, b.height);
    return `M${b.x} ${b.y + b.height}V${b.y + r}q0 ${-r} ${r} ${-r}h${b.width - 2 * r}q${r} 0 ${r} ${r}V${b.y + b.height}z`;
  }
  let picked = $state<string | null>(null);
  const pickedBar = $derived(days?.bars.find((b) => b.key === picked));
  /** Cuántos turnos pidió la persona y cuántos salieron solos (#1649). */
  const asked = $derived(askedTurns(byBot?.origins));
  const maxBotTokens = $derived(Math.max(1, ...(byBot?.rows ?? []).map((r) => tokens(r.totals))));

  // La entrada de los gráficos se ve una vez, con los primeros datos; al cambiar de ventana, no.
  let entrance = $state<'wait' | 'play' | 'done'>('wait');
  $effect(() => {
    if (!byEngine || entrance !== 'wait') return;
    entrance = 'play';
    setTimeout(() => (entrance = 'done'), 1200);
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
    <div class="scroll">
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
    </div>
  {:else}
    <p class="hint">Sin turnos con uso informado.</p>
  {/if}
{/snippet}

<section class="page wv" class:enter={entrance === 'play'}>
  <div class="page-inner">
    <header>
      <div>
        <h1>Uso</h1>
        <p class="lede">
          Lo que gastan tus agentes. El coste es el que informa cada motor (hoy, Claude Code); si no lo da, verás «—»:
          omaBOT no inventa precios.
        </p>
      </div>
      <div class="ranges" role="tablist" aria-label="Ventana">
        {#each RANGES as r (r.id)}
          <button role="tab" aria-selected={range === r.id} onclick={() => (range = r.id)}>
            {r.label}
          </button>
        {/each}
      </div>
    </header>

    {#if error}<p class="result bad" role="alert">{error}</p>{/if}
    {#if !store.connected}
      <p class="hint">Sin conexión con omabotd.</p>
    {:else if !byEngine}
      {#if loading}
        <p class="hint" role="status">Sumando…</p>
        <div class="skeleton" aria-hidden="true"><span></span><span></span><span></span></div>
      {/if}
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

      <dl class="figures">
        <div class="lead"><dt>Tokens</dt><dd>{fmtTokens(tokens(byEngine.total))}
          <small>{fmtTokens(byEngine.total.input_tokens)} de entrada, {fmtTokens(byEngine.total.output_tokens)} de salida</small></dd></div>
        <div><dt>Coste informado</dt><dd>{byEngine.total.cost_micros == null ? '—' : fmtUsd(byEngine.total.cost_micros)}
          {#if byEngine.total.cost_micros != null && byEngine.total.unpriced}<small>+ {byEngine.total.unpriced} sin precio</small>{/if}</dd></div>
        <div><dt>Turnos</dt><dd>{byEngine.total.turns}
          {#if asked}<small>{asked.person} {asked.person === 1 ? 'pedido' : 'pedidos'} por ti, {asked.automatic} {asked.automatic === 1 ? 'automático' : 'automáticos'}</small>{/if}</dd></div>
        <div><dt>Tiempo</dt><dd>{minutes(byEngine.total.duration_ms)}</dd></div>
      </dl>

      {#if byDay}
        <h2 id="usage-days">Por día</h2>
        <div class="card">
          {#if days}
            <div class="plot" bind:clientWidth={plotWidth}>
              <svg viewBox="0 0 {CHART.w} {CHART.h}" role="img" aria-labelledby="usage-days" aria-describedby="usage-days-text">
                {#each days.ticks as tick (tick.value)}
                  <line class:base={!tick.value} x1={CHART.left} x2={CHART.w} y1={tick.y} y2={tick.y} />
                  <text class="tick" x={CHART.left - 8} y={tick.y + 4}>{fmtTokens(tick.value)}</text>
                {/each}
                {#each days.bars as b, i (b.key)}
                  {#if b.height}<path class="column" class:dim={picked && picked !== b.key} d={barPath(b)} style:--i={i} />{/if}
                  {#if b.named}<text class="day" x={b.slot + b.slotWidth / 2} y={CHART.h - 8}>{b.label}</text>{/if}
                  {#if b.value === days.peak && !picked}<text class="value" x={b.slot + b.slotWidth / 2} y={b.y - 5}>{fmtTokens(b.value)}</text>{/if}
                  <!-- El ratón apunta a toda la franja del día; con teclado y lector está la tabla. -->
                  <rect class="hit" role="presentation" x={b.slot} y="0" width={b.slotWidth} height={CHART.h}
                    onpointerenter={() => (picked = b.key)} onpointerleave={() => (picked = null)} />
                {/each}
              </svg>
              {#if pickedBar}
                <div class="tip" aria-hidden="true" style:left="{((pickedBar.slot + pickedBar.slotWidth / 2) / CHART.w) * 100}%"
                  class:end={pickedBar.slot > CHART.w * 0.75} class:start={pickedBar.slot < CHART.w * 0.2}>
                  <b>{pickedBar.label}</b>
                  {#if pickedBar.row}
                    <span>{fmtTokens(pickedBar.value)} tokens</span><span>{pickedBar.row.totals.turns} {pickedBar.row.totals.turns === 1 ? 'turno' : 'turnos'} · {costText(pickedBar.row.totals)}</span>
                  {:else}<span>Sin turnos</span>{/if}
                </div>
              {/if}
            </div>
            <p class="hint" id="usage-days-text">Tokens de entrada y salida, sin caché. El día con más: {days.bars.find((b) => b.value === days.peak)?.label}, {fmtTokens(days.peak)}.</p>
            <details><summary>Ver la tabla por día</summary>{@render table(byDay, 'Día')}</details>
          {:else}<p class="hint">Sin turnos con uso informado.</p>{/if}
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
                  <svg viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true"><rect class="fill" width={fill * 100} height="10" /></svg>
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
          {#if byEngine.rows.some((row) => budgetFor(row))}
            <p class="hint">La raya vertical marca el ritmo: cuánto de la ventana ha pasado. Si la barra va por delante, el límite llega antes que el reinicio.</p>
          {/if}
        {:else}
          <p class="hint">Aún no hay turnos con uso informado en esta ventana.</p>
        {/if}
      </div>

      <h2>Por bot</h2>
      <div class="card">
        {#if byBot?.rows.length}
          <ul class="bots" aria-label="Tokens por bot">
            {#each byBot.rows as row (row.key)}
              {@const bot = store.botById(row.key)}
              <li>
                <span class="face" aria-hidden="true">{#if bot}<Mascot {...lookFor(bot)} state="idle" size={26} pad={0} still />{/if}</span>
                <span class="name">{row.label}</span>
                <span class="track" aria-hidden="true"><svg viewBox="0 0 100 10" preserveAspectRatio="none"><rect class="fill" width={(tokens(row.totals) / maxBotTokens) * 100} height="10" /></svg></span>
                <span class="amount">{fmtTokens(tokens(row.totals))}</span>
              </li>
            {/each}
          </ul>
          <details><summary>Ver la tabla por bot</summary>{@render table(byBot, 'Bot')}</details>
          {#if asked}
            <details>
              <summary>Quién pidió los turnos</summary>
              <ul class="asked">
                {#each byBot.rows as row (row.key)}
                  {@const mine = askedTurns(byBot.origins, row.key)}
                  {#if mine}<li><b>{row.label}</b>: {askedText(mine)}</li>{/if}
                {/each}
              </ul>
            </details>
          {/if}
        {:else}<p class="hint">Sin turnos con uso informado.</p>{/if}
      </div>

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
                <button class="btn quiet" disabled={saving} onclick={() => removeBudget(s.budget)}>Quitar</button>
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
  .page-inner { max-width: 860px; gap: 16px; font-weight: 500; }
  h1 { font-size: 28px; font-weight: 800; letter-spacing: -0.01em; }
  .lede { font-size: 14px; max-width: 480px; }
  h2 {
    margin: 14px 0 -4px;
    font-size: 16px;
    font-weight: 700;
    color: var(--text-strong);
  }
  .card { border: 0; box-shadow: var(--edge), var(--lift-1); min-width: 0; }
  .hint { font-weight: 500; }
  .figures { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 14px 44px; margin: 6px 0; }
  .figures dt, .figures small { font-size: 12.5px; color: var(--muted); }
  .figures small { display: block; min-height: 1.3em; font-weight: 500; letter-spacing: 0; line-height: 1.3; }
  .figures div { display: grid; align-content: end; min-height: 74px; }
  .figures div:not(:has(small)) { padding-bottom: 1.3em; }
  .figures dd { margin: 0; font-size: 22px; font-weight: 700; color: var(--text-strong); line-height: 1.25; }
  .figures .lead dd { font-size: 40px; letter-spacing: -0.02em; line-height: 1.1; }

  .plot { position: relative; }
  .plot svg { display: block; width: 100%; height: auto; overflow: visible; }
  .plot line { stroke: var(--line); stroke-width: 1; opacity: 0.6; }
  .plot line.base { opacity: 1; }
  .plot text { font-size: 11px; font-weight: 500; fill: var(--muted); }
  .plot .tick { text-anchor: end; }
  .plot .day, .plot .value { text-anchor: middle; }
  .plot .value { fill: var(--text-strong); font-weight: 700; }
  .column { fill: var(--blue); transform-origin: 0 164px; transition: opacity var(--t-1); }
  .column.dim { opacity: 0.4; }
  .hit { fill: transparent; }
  .tip {
    position: absolute;
    top: -8px;
    display: grid;
    padding: 8px 12px;
    border-radius: 10px;
    background: var(--bg-dark);
    box-shadow: var(--edge), var(--lift-3);
    font-size: 12.5px;
    color: var(--soft);
    white-space: nowrap;
    pointer-events: none;
    transform: translateX(-50%);
  }
  .tip.start { transform: translateX(-10%); }
  .tip.end { transform: translateX(-90%); }
  .tip b { color: var(--text-strong); }
  details { margin-top: 12px; }
  summary { min-height: 28px; width: fit-content; font-size: 13px; color: var(--soft); cursor: pointer; }
  .scroll { overflow-x: auto; padding-top: 10px; }

  .asked { margin: 8px 0 0; padding: 0; list-style: none; display: grid; gap: 6px; font-size: 14px; }
  .bots { list-style: none; margin: 0; padding: 0; display: grid; gap: 12px; }
  .bots li { display: grid; grid-template-columns: 28px minmax(4rem, 7rem) minmax(0, 1fr) 4rem; align-items: center; gap: 12px; font-size: 14px; }
  .bots .name { font-weight: 600; color: var(--text-strong); overflow: hidden; text-overflow: ellipsis; }
  .bots .track { height: 10px; }
  .track svg, .bar svg { display: block; width: 100%; height: 100%; border-radius: 0 4px 4px 0; overflow: hidden; }
  .bots .fill { fill: var(--blue); }
  .amount { text-align: end; font-variant-numeric: tabular-nums; color: var(--soft); }

  /* Entrada breve con los primeros datos: crecen desde su base. */
  .enter .column { animation: grow-up var(--t-4) calc(min(var(--i), 8) * 35ms) var(--ease-out) backwards; }
  .enter .fill { animation: grow-right var(--t-4) var(--ease-out) backwards; }
  @keyframes grow-up { from { transform: scaleY(0); } }
  @keyframes grow-right { from { transform: scaleX(0); } }
  @media (prefers-reduced-motion: reduce) {
    .enter .column, .enter .fill { animation: none; }
  }
  .ranges {
    display: flex;
    gap: 2px;
    padding: 3px;
    border-radius: 12px;
    background: var(--neutral-wash);
  }
  .ranges button {
    min-height: 34px;
    padding: 5px 14px;
    border: 0;
    border-radius: 9px;
    background: transparent;
    color: var(--muted);
    font-size: 13.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background-color var(--t-2), color var(--t-1);
  }
  .ranges button:hover { color: var(--text-strong); }
  .ranges button[aria-selected='true'] {
    background: var(--surface);
    color: var(--text-strong);
    box-shadow: var(--edge), var(--lift-1);
  }
  .soft {
    color: var(--muted);
  }
  .limits {
    background: var(--error-wash);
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
    font-size: 14.5px;
  }
  .bar-head .soft { font-size: 13px; }
  .bar-head .pill { white-space: normal; background: var(--neutral-wash); font-weight: 600; }
  .bar {
    position: relative;
    height: 10px;
    border-radius: 0 4px 4px 0;
    background: var(--neutral-tint);
  }
  .fill {
    fill: var(--blue);
    transition: fill var(--t-3);
  }
  .bar.share {
    background: none;
  }
  .bar.ok .fill {
    fill: var(--green);
  }
  .bar.ahead .fill,
  .bar.warn .fill {
    fill: var(--yellow);
  }
  .bar.over .fill {
    fill: var(--red);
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
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }
  th {
    text-align: left;
    color: var(--muted);
    font-weight: 600;
    font-size: 12px;
    padding: 0 8px 8px;
  }
  td {
    padding: 6px 8px;
    border-top: 1px solid var(--line);
  }
  tfoot td {
    font-weight: 700;
    color: var(--text-strong);
  }
  .num {
    text-align: right;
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
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
  }
  .budget-list li > span:first-child {
    flex: 1 1 200px;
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
