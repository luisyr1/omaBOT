<!--
  Sistema (#388, #389): el disco que usa omaBOT y los procesos que dejan los bots.

  - Disco: espacio libre del directorio de datos y de los worktrees, lo que más ocupa y
    «Liberar espacio». Primero se ve la lista de lo que se borraría (solo worktrees de tareas
    fusionadas o canceladas sin trabajo sin empujar y, si se marca, los target/ que nadie usa);
    después hay que confirmarla. El daemon vuelve a comprobar cada ruta antes de borrarla.
  - Procesos: lo que lanzaron los bots y sigue vivo, por bot. «Suelto» es lo que ya no es de
    ningún turno ni orden en marcha (un servidor de desarrollo, un watcher…). Se para con
    SIGTERM y, si no obedece, SIGKILL; el daemon solo toca procesos suyos.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import ReceiptsPanel from './ReceiptsPanel.svelte';
  import { nameOf } from './look';
  import { store } from './store.svelte';
  import type { BotProcess, DiskItemKind, DiskStatus, FreeSpacePlan } from './types';

  let disk = $state<DiskStatus | null>(null);
  let plan = $state<FreeSpacePlan | null>(null);
  let result = $state<FreeSpacePlan | null>(null);
  let targets = $state(false);
  let procs = $state<BotProcess[]>([]);
  /** Ya se han podido leer: sin ello, una lista vacía no significa que no quede ninguno. */
  let procsRead = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let thresholdGb = $state('');
  let thresholdPct = $state('');

  const ITEM_LABEL: Record<DiskItemKind, string> = {
    worktrees: 'Carpetas de trabajo de tareas',
    checkpoints: 'Puntos de control (tamaño lógico)',
    targets: 'de ellos, compilaciones (target/)',
    archive: 'Parches archivados',
    logs: 'Logs del servicio de omaBOT',
    data: 'Resto de datos de omaBOT',
    other: 'Otros',
  };
  const KIND_LABEL: Record<string, string> = {
    turn: 'turno',
    job: 'orden en segundo plano',
    setup: 'preparación de la carpeta de trabajo',
    routine: 'rutina',
    other: 'otro',
  };

  function size(bytes?: number): string {
    if (bytes === undefined) return '';
    const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
    let v = bytes;
    let u = 0;
    while (v >= 1024 && u < units.length - 1) {
      v /= 1024;
      u++;
    }
    return u === 0 ? `${bytes} B` : `${v.toFixed(1).replace('.', ',')} ${units[u]}`;
  }

  function ago(ms?: number): string {
    if (!ms) return '';
    const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (s < 60) return 'hace un momento';
    if (s < 3600) return `hace ${Math.floor(s / 60)} min`;
    if (s < 86400) return `hace ${Math.floor(s / 3600)} h`;
    const days = Math.floor(s / 86400);
    return `hace ${days} ${days === 1 ? 'día' : 'días'}`;
  }

  function botName(id?: string): string {
    if (!id) return '(sin bot)';
    const bot = store.bots.find((b) => b.id === id);
    return bot ? nameOf(bot) : id.slice(0, 8);
  }

  async function run(f: () => Promise<void>) {
    busy = true;
    error = null;
    try {
      await f();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  const loadDisk = () =>
    run(async () => {
      disk = await api.diskStatus(true);
      thresholdGb = disk.thresholds.min_free_bytes
        ? String(Math.round((disk.thresholds.min_free_bytes / 2 ** 30) * 10) / 10)
        : '0';
      thresholdPct = String(disk.thresholds.min_free_percent);
    });
  let revision = $state(0);
  function loadProcs() {
    error = null;
    revision += 1;
  }

  onMount(() => {
    if (store.connected) void loadDisk();
  });

  // Una lectura al abrir, reconectar o volver a la ventana. Sin procesos, otra al
  // cambiar la actividad de los bots o cuando la persona pulse «Actualizar».
  const working = $derived(Object.values(store.states).some(state => state === 'working' || state === 'thinking'));
  $effect(() => {
    if (!store.visible || !store.connected || busy) return;
    void revision;
    const pending = working;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh(initial = false) {
      try {
        const list = await api.listProcesses();
        if (!active) return;
        procs = list;
        procsRead = true;
        if (!pending && !list.length) return;
      } catch (err) {
        if (!active) return;
        if (initial) error = String(err);
      }
      timer = setTimeout(() => void refresh(), 10_000);
    }
    void refresh(true);
    return () => { active = false; clearTimeout(timer); };
  });

  function preview() {
    result = null;
    note = null;
    void run(async () => {
      plan = await api.freeSpace(targets);
    });
  }

  function confirmFree() {
    const p = plan;
    if (!p || !p.items.length) return;
    void run(async () => {
      result = await api.freeSpace(
        targets,
        p.items.map((i) => i.path),
      );
      plan = null;
      disk = await api.diskStatus(true);
    });
  }

  function saveThreshold(e: Event) {
    e.preventDefault();
    const gb = Number(thresholdGb.replace(',', '.'));
    const pct = Number(thresholdPct);
    if (!Number.isFinite(gb) || gb < 0 || !Number.isInteger(pct) || pct < 0 || pct > 100) {
      error = 'El umbral es un número de GiB (0 apaga el aviso) y un porcentaje entero de 0 a 100.';
      return;
    }
    void run(async () => {
      disk = await api.setDiskThresholds(Math.round(gb * 2 ** 30), pct);
      note = 'Umbral guardado.';
    });
  }

  function stop(sel: { pids?: number[]; botId?: string; leftovers?: boolean }) {
    note = null;
    void run(async () => {
      const res = await api.stopProcesses(sel);
      const ok = res.filter((r) => r.stopped).length;
      const bad = res.filter((r) => !r.stopped);
      note = bad.length
        ? `Parados ${ok}; no se pudo con ${bad.map((b) => `${b.pid} (${b.error ?? 'error'})`).join(', ')}.`
        : `Parados ${ok}.`;
    });
  }

  const groups = $derived.by(() => {
    const by = new Map<string, BotProcess[]>();
    for (const p of procs) {
      const k = p.bot_id ?? '';
      by.set(k, [...(by.get(k) ?? []), p]);
    }
    return [...by.entries()];
  });
  const loose = $derived(procs.filter((p) => !p.active).length);
</script>

<section class="page">
  <div class="page-inner">
    <header>
      <h1>Sistema</h1>
      <p class="lede">
        El disco que usa omaBOT y los procesos que han dejado los bots. Nada se borra ni se para sin que lo confirmes
        aquí.
      </p>
    </header>

    {#if error}
      <p class="result bad" role="alert">{error}</p>
    {/if}
    {#if note}
      <p class="result ok">{note}</p>
    {/if}

    <article class="card block">
      <div class="top">
        <h3>Disco</h3>
        {#if disk}
          <span class="pill {disk.low ? 'bad' : 'ok'}">{disk.low ? 'Queda poco' : 'Hay sitio'}</span>
        {/if}
        <span class="spacer"></span>
        <button class="btn" disabled={busy || !store.connected} onclick={loadDisk}>Volver a medir</button>
      </div>

      {#if disk}
        <ul class="plain">
          {#each disk.filesystems as f (f.path)}
            <li>
              <span class="space"><b>{size(f.free_bytes)} libres</b> de {size(f.total_bytes)} <span class="mono">{f.mount ?? f.path}</span></span>
              <span class="bar" aria-hidden="true"
                ><span class:low={f.low} style="width: {Math.min(100, 100 - (f.free_bytes / Math.max(1, f.total_bytes)) * 100)}%"
                ></span></span
              >
            </li>
          {/each}
        </ul>
        {#if disk.error}<p class="hint">No se pudo medir todo: {disk.error}</p>{/if}

        {#if disk.breakdown?.length}
          <h4>Lo que ocupa omaBOT</h4>
          <table class="usage">
            <tbody>
              {#each disk.breakdown as i (i.kind)}
                <tr class:sub={i.kind === 'targets'}>
                  <th scope="row">{ITEM_LABEL[i.kind] ?? i.kind}</th>
                  <td class="num">{size(i.size_bytes)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}

        {#if disk.backup}
          <p class="hint">
            Copia diaria de tus datos: {disk.backup.last_at_ms ? `la última, ${ago(disk.backup.last_at_ms)}` : disk.backup.error ? 'sin datos de la última' : 'aún no hay ninguna'}{disk
              .backup.error
              ? `. El último intento falló: ${disk.backup.error}`
              : ''}. Lo que borres en omaBOT sigue en las copias hasta que se renuevan.
          </p>
        {/if}

        <h4>Liberar espacio</h4>
        <p class="hint">
          Borra las carpetas de trabajo de tareas fusionadas o canceladas que no tienen cambios sin confirmar ni commits sin empujar{disk.freeable_bytes
            ? ` (ahora, ${size(disk.freeable_bytes)})`
            : ''}. Con la casilla, también las compilaciones (target/) de las carpetas de trabajo que nadie está usando: se regeneran al
          compilar.
        </p>
        <div class="row">
          <label class="check"><input class="toggle-switch" type="checkbox" bind:checked={targets} disabled={busy} /> Incluir target/</label>
          <span class="spacer"></span>
          <button class="btn" disabled={busy || !store.connected} onclick={preview}>Ver qué se borraría</button>
        </div>

        {#if plan}
          {#if plan.items.length}
            <ul class="paths">
              {#each plan.items as i (i.path)}
                <li>
                  <span class="mono">{i.path}</span> <b>{size(i.size_bytes)}</b>
                  <small>{i.title ? `${i.title} · ` : ''}{i.reason}</small>
                </li>
              {/each}
            </ul>
            <div class="row">
              <span>Total: <b>{size(plan.total_bytes)}</b></span>
              <span class="spacer"></span>
              <button class="btn" disabled={busy} onclick={() => (plan = null)}>Cancelar</button>
              <button class="btn danger" disabled={busy || !store.connected} onclick={confirmFree}
                >Borrar {plan.items.length} {plan.items.length === 1 ? 'ruta' : 'rutas'}</button
              >
            </div>
          {:else}
            <p class="hint">No hay nada que borrar sin perder trabajo.</p>
          {/if}
          {#if plan.kept?.length}
            <details>
              <summary>Se conservan {plan.kept.length}</summary>
              <ul class="paths">
                {#each plan.kept as k (k.path)}
                  <li><span class="mono">{k.path}</span> <small>{k.reason}</small></li>
                {/each}
              </ul>
            </details>
          {/if}
        {/if}

        {#if result}
          <p class="result {result.items.some((i) => i.error) ? 'bad' : 'ok'}">
            Liberados {size(result.total_bytes)}.{#each result.items.filter((i) => i.error) as i (i.path)}
              {' '}No se pudo con {i.path}: {i.error}.{/each}
          </p>
        {/if}

        <h4>Aviso de poco disco</h4>
        <form class="row" onsubmit={saveThreshold}>
          <label class="field">
            <span>Menos de (GiB)</span>
            <input class="input" inputmode="decimal" bind:value={thresholdGb} />
          </label>
          <label class="field">
            <span>y del (%) del disco</span>
            <input class="input" inputmode="numeric" bind:value={thresholdPct} />
          </label>
          <button class="btn primary" type="submit" disabled={busy || !store.connected}>Guardar</button>
        </form>
        <p class="hint">Avisa una vez en la bandeja, con este desglose, y el aviso se va solo cuando vuelve a haber sitio. 0 lo apaga.</p>
      {:else if !store.connected}
        <p class="blank" role="status">Sin conexión con omabotd.</p>
      {:else if busy}
        <p class="blank" role="status">Midiendo el disco…</p>
      {:else if error}
        <p class="blank">No hay datos del disco. Pulsa «Volver a medir» para reintentar.</p>
      {/if}
    </article>

    <article class="card block">
      <div class="top">
        <h3>Procesos de los bots</h3>
        <span class="pill {!procsRead ? 'off' : loose ? 'warn' : 'ok'}">{procsRead ? `${procs.length} vivos · ${loose} sueltos` : 'Sin confirmar'}</span>
        <span class="spacer"></span>
        <button class="btn" disabled={busy || !store.connected} onclick={loadProcs}>Actualizar</button>
        <button class="btn danger" disabled={busy || !loose || !store.connected} onclick={() => stop({ leftovers: true })}
          >Parar los sueltos</button
        >
      </div>
      {#if !procs.length}
        <p class="blank">{procsRead ? 'No queda ningún proceso de los bots.' : store.connected ? 'Todavía no se han podido leer los procesos.' : 'Sin conexión con omabotd.'}</p>
      {/if}
      {#each groups as [botId, list] (botId)}
        <div class="group">
          <div class="row">
            <b>{botName(botId || undefined)}</b>
            <span class="spacer"></span>
            <button class="btn" disabled={busy} onclick={() => stop({ botId })}>Parar todos los de este bot</button>
          </div>
          <ul class="paths">
            {#each list as p (p.pid)}
              <li>
                <span class="pill {p.active ? 'ok' : 'warn'}">{p.active ? 'en marcha' : 'suelto'}</span>
                <span class="mono">{p.pid}</span>
                {KIND_LABEL[p.kind] ?? p.kind}
                {#if p.rss_bytes}· {size(p.rss_bytes)}{/if}
                {#if p.started_at_ms}· {ago(p.started_at_ms)}{/if}
                <button class="btn small" disabled={busy} onclick={() => stop({ pids: [p.pid] })}>Parar</button>
                <small class="mono">{p.command}</small>
                {#if p.cwd}<small>en <span class="mono">{p.cwd}</span></small>{/if}
              </li>
            {/each}
          </ul>
        </div>
      {/each}
    </article>

    <ReceiptsPanel />
  </div>
</section>

<style>
  .block {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .top,
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .spacer {
    flex: 1;
  }
  h3 {
    margin: 0;
    font-size: 18px;
    font-weight: 900;
    color: var(--text-strong);
  }
  /* Cada apartado del disco se separa con una línea: medir, limpiar y avisar son cosas distintas. */
  h4 {
    margin: 10px 0 0;
    padding-top: 16px;
    border-top: 1px solid var(--line);
    font-size: 15px;
    font-weight: 800;
    color: var(--text-strong);
  }
  .plain,
  .paths {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .paths li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px;
  }
  .paths small {
    flex-basis: 100%;
    color: var(--muted, inherit);
    overflow-wrap: anywhere;
  }
  .hint {
    margin: 0;
    line-height: 1.5;
  }
  .space {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 8px;
    color: var(--muted);
  }
  .space b {
    color: var(--text-strong);
    font-size: 20px;
  }
  .space .mono {
    margin-left: auto;
  }
  .bar {
    display: block;
    height: 10px;
    border-radius: 5px;
    background: var(--bg-dark);
    overflow: hidden;
    margin-top: 8px;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--blue);
  }
  .bar span.low {
    background: var(--red);
  }
  .usage {
    width: 100%;
    max-width: 520px;
    border-collapse: collapse;
  }
  .usage :is(th, td) {
    padding: 6px 0;
    color: var(--text);
    font-weight: 600;
    text-align: left;
  }
  .usage tr.sub th {
    padding-left: 18px;
    color: var(--muted);
  }
  .usage .num {
    color: var(--text-strong);
    font-variant-numeric: tabular-nums;
    text-align: right;
    white-space: nowrap;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  form.row {
    align-items: flex-end;
  }
  form .field {
    width: 150px;
  }
  .paths li {
    padding: 8px 0;
  }
  .paths li + li {
    border-top: 1px solid var(--line);
  }
  .paths .btn.small {
    margin-left: auto;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 12px;
    border-top: 1px solid var(--line);
  }
  .btn.small {
    min-height: 32px;
    padding: 2px 12px;
    font-size: 13px;
  }
</style>
