<!--
  Buscador local de complementos (#933): por tarea y con filtros, sobre el catálogo incluido en la app.
  Solo lee el estado que ya tiene la app: no conecta cuentas, no llama al daemon ni cambia permisos.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import {
    AVAILABILITIES, CATEGORIES, findComplements, NO_FILTERS, ROUTES, situationOf, COMPLEMENTS,
    type Complement,
  } from './complements';
  import { finder } from './complement-finder.svelte';
  import { nameOf } from './look';
  import { store } from './store.svelte';
  import type { PluginKind } from './types';

  let { pluginsKnown, onForge }: { pluginsKnown: boolean; onForge: (kind: PluginKind) => void } = $props();

  let root = $state<HTMLElement>();
  let search = $state<HTMLInputElement>();
  let demo = $state<string | null>(null);

  const situations = $derived.by(() => {
    const known = {
      plugins: pluginsKnown && store.connected ? store.plugins : undefined,
      gateways: store.gateways,
      gatewaysLoaded: store.connected && store.gatewaysLoaded,
      bots: store.bots,
    };
    return new Map(COMPLEMENTS.map((entry) => [entry.id, situationOf(entry, known, nameOf)]));
  });
  const found = $derived(findComplements(finder.filters, (entry) => situations.get(entry.id)!.availability));
  const filtered = $derived(Object.values(finder.filters).some((value) => value.trim() !== ''));

  onMount(() => {
    if (!finder.returning) return;
    finder.returning = false;
    focusLast();
  });

  /** Vuelve a la ficha consultada o, si ya no está entre los resultados, al buscador. */
  export function focusLast() {
    const card = finder.last && root?.querySelector<HTMLElement>(`[data-complement="${finder.last}"] summary`);
    (card || search)?.focus();
  }

  function clear() {
    Object.assign(finder.filters, NO_FILTERS);
    search?.focus();
  }

  function configure(entry: Complement) {
    finder.last = entry.id;
    if (entry.target.type === 'forge') onForge(entry.target.kind);
    else if (entry.target.type === 'gateway') {
      finder.gateway = entry.target.kind;
      store.view = { kind: 'gateways' };
    }
  }
</script>

<section class="finder" aria-labelledby="complement-finder-title" bind:this={root}>
  <h2 id="complement-finder-title">Buscar por tarea</h2>
  <div role="search" aria-label="Complementos" class="controls">
    <label class="field query">
      <span>¿Qué quieres hacer?</span>
      <input class="input" type="search" bind:this={search} bind:value={finder.filters.query}
        placeholder="Preparar una reunión, campaña, revisar un PR…" />
    </label>
    <label class="field">
      <span>Categoría</span>
      <select class="input" bind:value={finder.filters.category}>
        <option value="">Todas</option>
        {#each Object.entries(CATEGORIES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
    <label class="field">
      <span>Disponibilidad</span>
      <select class="input" bind:value={finder.filters.availability}>
        <option value="">Cualquiera</option>
        {#each Object.entries(AVAILABILITIES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
    <label class="field">
      <span>Vía de acceso</span>
      <select class="input" bind:value={finder.filters.route}>
        <option value="">Cualquiera</option>
        {#each Object.entries(ROUTES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
  </div>

  <div class="summary-row">
    <p class="hint" role="status">
      {found.length === 0 ? 'Ningún complemento coincide con la búsqueda.'
        : found.length === 1 ? '1 complemento' : `${found.length} complementos`}
    </p>
    {#if filtered}<button type="button" class="btn" onclick={clear}>Quitar filtros</button>{/if}
  </div>

  {#if found.length}
  <ul>
    {#each found as entry (entry.id)}
      {@const { availability, connections } = situations.get(entry.id)!}
      {@const usable = connections.some((connection) => connection.usable)}
      <li data-complement={entry.id}>
        <details bind:open={finder.opened[entry.id]}>
          <summary>
            <span class="name">
              <strong>{entry.title}</strong>
              <span class="hint">{entry.blurb}</span>
            </span>
            <span class="pill {availability === 'configured' ? (usable ? 'ok' : 'warn') : 'off'}">{AVAILABILITIES[availability]}</span>
          </summary>
          <div class="sheet">
            <dl>
              <div><dt>Procedencia</dt><dd>
                {entry.target.type === 'pending'
                  ? `Propuesta de omaBOT sin implementar (issue #${entry.target.issue})`
                  : 'Incluido en omaBOT'}
              </dd></div>
              <div><dt>Versión</dt><dd>
                {entry.target.type === 'pending' ? 'Ninguna todavía'
                  : store.status ? `La de omaBOT: ${store.status.daemon_version}` : 'La de omaBOT (sin confirmar)'}
              </dd></div>
              <div><dt>Categoría</dt><dd>{CATEGORIES[entry.category]}</dd></div>
              <div><dt>Vía de acceso</dt><dd>{ROUTES[entry.route]}{entry.target.type === 'pending' ? ' (prevista)' : ''}</dd></div>
              <div><dt>Requisitos</dt><dd>{entry.requirements}</dd></div>
              <div><dt>Cuenta</dt><dd>
                {entry.account}
                {#each connections as connection (connection.id)}
                  <span class="line"><b>{connection.name}</b> · {connection.state}</span>
                {/each}
              </dd></div>
              <div><dt>Acciones disponibles</dt><dd>
                {#each entry.actions as action (action)}<span class="line">{action}</span>{:else}Ninguna todavía.{/each}
              </dd></div>
              <div><dt>Permisos que pide</dt><dd>{entry.requested}</dd></div>
              <div data-effective><dt>Permisos efectivos ahora</dt><dd>
                {#if availability === 'unknown'}Sin confirmar: falta leer el estado de omabotd.
                {:else if !connections.length}Ninguno: no hay nada configurado.
                {:else}
                  {#each connections as connection (connection.id)}
                    {#each connection.effective as line, i (i)}
                      <span class="line">{connections.length > 1 ? `${connection.name} · ` : ''}{line}</span>
                    {/each}
                  {/each}
                  {#if entry.target.type === 'forge'}
                    <span class="line hint">Es lo que permite omaBOT. El alcance real del token lo decide la forja y aquí no se puede leer.</span>
                  {/if}
                {/if}
              </dd></div>
              <div><dt>Datos que salen del equipo</dt><dd>{entry.dataOut}</dd></div>
              <div><dt>Cómo quitar el acceso</dt><dd>{entry.revoke}</dd></div>
            </dl>

            {#if entry.target.type === 'pending'}
              <button type="button" class="btn" onclick={() => (demo = demo === entry.id ? null : entry.id)}>
                {demo === entry.id ? 'Descartar ejemplo' : 'Ver ejemplo ficticio'}
              </button>
              <div role="status">
                {#if demo === entry.id}
                  <div class="demo">
                    <p><b>Ejemplo ficticio, sin red.</b> {entry.title} no está conectado.</p>
                    <p><b>Encargo:</b> {entry.target.demo.request}</p>
                    <ul>{#each entry.target.demo.material as item (item)}<li>{item}</li>{/each}</ul>
                    <p><b>Resultado de muestra:</b> {entry.target.demo.result}</p>
                  </div>
                {/if}
              </div>
            {:else}
              <button type="button" class="btn" onclick={() => configure(entry)}>Ir a la configuración de {entry.title}</button>
            {/if}
          </div>
        </details>
      </li>
    {/each}
  </ul>
  {/if}
</section>

<style>
  .finder { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  h2 { margin: 0; font-size: 20px; color: var(--text-strong); }
  .controls { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 170px), 1fr)); gap: 12px; }
  .query { grid-column: 1 / -1; }
  .summary-row { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; min-height: 44px; }
  .hint { margin: 0; }
  .finder > ul { margin: 0; padding: 0; list-style: none; border: 1px solid var(--line); border-radius: 14px; background: var(--surface); }
  .finder > ul > li + li { border-top: 1px solid var(--line); }
  summary { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding: 12px 14px; border-radius: 14px; cursor: pointer; }
  summary::before {
    content: '';
    flex: none;
    width: 8px;
    height: 8px;
    border: solid var(--muted);
    border-width: 0 2px 2px 0;
    transform: rotate(-45deg);
  }
  details[open] > summary::before { transform: rotate(45deg); }
  summary:hover { background: var(--surface-2); }
  summary:focus-visible { outline: 2px solid var(--blue); outline-offset: -2px; }
  .name { display: flex; flex: 1 1 200px; flex-direction: column; min-width: 0; overflow-wrap: anywhere; }
  .name strong { color: var(--text-strong); }
  .sheet { display: flex; flex-direction: column; align-items: flex-start; gap: 14px; padding: 4px 14px 16px; }
  dl { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap: 12px 20px; width: 100%; margin: 0; }
  dt { color: var(--muted); font-size: 13px; font-weight: 800; }
  dd { margin: 2px 0 0; overflow-wrap: anywhere; line-height: 1.45; }
  .line { display: block; }
  .demo { padding: 12px 14px; border: 1px dashed var(--control-line); border-radius: 12px; overflow-wrap: anywhere; }
  .demo p { margin: 0; }
  .demo ul { margin: 8px 0; padding-inline-start: 20px; }
  .demo p + p { margin-top: 8px; }
</style>
