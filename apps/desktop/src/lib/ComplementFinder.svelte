<!--
  Buscador local de complementos (#933): por tarea y con filtros, sobre el catálogo incluido en la app.
  Solo lee el estado que ya tiene la app: no conecta cuentas, no llama al daemon ni cambia permisos.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import {
    AVAILABILITIES, CATEGORIES, findComplements, NO_FILTERS, ROUTES, situationOf, COMPLEMENTS,
    type Complement, type Known,
  } from './complements';
  import { finder } from './complement-finder.svelte';
  import { nameOf } from './look';
  import { store } from './store.svelte';
  import type { PluginKind } from './types';

  let { pluginsKnown, google, onForge, onGoogle, onAbandonPackage }: {
    pluginsKnown: boolean; google?: Known['google']; onForge: (kind: PluginKind) => void;
    onGoogle: (packId: string | null) => void; onAbandonPackage: () => void;
  } = $props();

  let root = $state<HTMLElement>();
  let search = $state<HTMLInputElement>();
  let demo = $state<string | null>(null);

  const situations = $derived.by(() => {
    const known = {
      plugins: pluginsKnown && store.connected ? store.plugins : undefined,
      gateways: store.gateways,
      gatewaysLoaded: store.connected && store.gatewaysLoaded,
      bots: store.bots,
      google: store.connected ? google : undefined,
    };
    return new Map(COMPLEMENTS.map((entry) => [entry.id, situationOf(entry, known, nameOf)]));
  });
  const matching = $derived(findComplements(finder.filters, (entry) => situations.get(entry.id)!.availability));
  const found = $derived.by(() => {
    const packageEntry = finder.packageEntry && COMPLEMENTS.find((entry) => entry.id === finder.packageEntry);
    return packageEntry && !matching.some((entry) => entry.id === packageEntry.id)
      ? [...matching, packageEntry] : matching;
  });
  const packageOverride = $derived(!!finder.packageEntry && !matching.some((entry) => entry.id === finder.packageEntry));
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
    const packageId = finder.packageContext?.complementId === entry.id ? finder.packageContext.packId : null;
    finder.packageContext = null;
    finder.packageEntry = null;
    if (entry.target.type === 'forge') onForge(entry.target.kind);
    else if (entry.target.type === 'gateway') {
      finder.gateway = entry.target.kind;
      store.view = { kind: 'gateways' };
    } else if (entry.target.type === 'google') onGoogle(packageId);
  }

  function toggled(entryId: string, open: boolean) {
    if (!open && finder.packageContext?.complementId === entryId) {
      finder.packageContext = null;
      finder.packageEntry = null;
      onAbandonPackage();
    }
  }

  const ICONS: Record<keyof typeof CATEGORIES, string> = {
    code: 'M8 7l-5 5 5 5M16 7l5 5-5 5M14 4l-4 16',
    messaging: 'M4 5h16v11H9l-5 4zM8 9h8m-8 3h6',
    office: 'M4 6h16v13H4zM4 7l8 6 8-6',
    marketing: 'M4 10v4h3l9 5V5L7 10zM19 9v6',
  };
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
      {packageOverride ? 'Ficha del paquete mostrada; los filtros se conservan.'
        : found.length === 0 ? 'Ningún complemento coincide con la búsqueda.'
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
        <details bind:open={finder.opened[entry.id]} ontoggle={(event) => toggled(entry.id, event.currentTarget.open)}>
          <summary>
            <span class="logo" class:pending={entry.target.type === 'pending'} aria-hidden="true">
              <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d={ICONS[entry.category]} /></svg>
            </span>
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
                    <span class="line hint">Es lo que permite omaBOT. El alcance real del token lo decide el servicio de proyectos y aquí no se puede leer.</span>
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
  /* Un catálogo: tarjetas parejas, y la que se abre ocupa el ancho para leerla entera. */
  .finder > ul { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 290px), 1fr)); gap: 12px; margin: 0; padding: 0; list-style: none; }
  .finder > ul > li { min-width: 0; border: 1px solid transparent; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--lift-1), var(--edge); transition: border-color var(--t-1), transform var(--t-2) var(--ease-out); }
  .finder > ul > li:hover { border-color: var(--control-line); }
  .finder > ul > li:not(:has(details[open])):hover { transform: translateY(-2px); }
  .finder > ul > li:has(details[open]) { grid-column: 1 / -1; }
  summary { display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: start; gap: 10px 14px; padding: 16px; border-radius: var(--r-3); cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  summary .pill { grid-column: 2; justify-self: start; background: var(--bg-dark); }
  .logo { display: grid; place-items: center; width: 44px; height: 44px; border-radius: var(--r-2); background: color-mix(in srgb, var(--blue) 14%, var(--bg)); color: var(--blue); }
  /* Lo que aún no existe se ve hueco, además de decirlo su etiqueta. */
  .logo.pending { border: 1.5px dashed var(--control-line); background: transparent; color: var(--muted); }
  .sheet { animation: open var(--t-2) var(--ease-out) backwards; }
  @keyframes open { from { opacity: 0; transform: translateY(-6px); } }
  @media (prefers-reduced-motion: reduce) {
    .sheet { animation: none; }
    .finder > ul > li:not(:has(details[open])):hover { transform: none; }
  }
  summary:focus-visible { outline: 2px solid var(--blue); outline-offset: -2px; }
  .name { display: flex; flex-direction: column; gap: 3px; min-width: 0; overflow-wrap: anywhere; }
  .name strong { color: var(--text-strong); }
  .sheet { display: flex; flex-direction: column; align-items: flex-start; gap: 14px; padding: 4px 18px 18px; }
  dl { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap: 12px 20px; width: 100%; margin: 0; }
  dt { color: var(--muted); font-size: 13px; font-weight: 800; }
  dd { margin: 2px 0 0; overflow-wrap: anywhere; line-height: 1.45; }
  .line { display: block; }
  .demo { padding: 12px 14px; border: 1px dashed var(--control-line); border-radius: 12px; overflow-wrap: anywhere; }
  .demo p { margin: 0; }
  .demo ul { margin: 8px 0; padding-inline-start: 20px; }
  .demo p + p { margin-top: 8px; }
</style>
