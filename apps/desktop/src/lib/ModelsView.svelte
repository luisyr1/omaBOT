<!--
  Ajustes → Modelos: cada motor como una tarjeta con su estado, versión y modelos. Los de API
  tienen URL base y clave; la clave va al llavero del sistema a través de omabotd y nunca vuelve.
  Las CLI muestran el comando sugerido para instalarlas o actualizarlas (#230), solo para copiar:
  omaBOT no lo ejecuta.
-->
<script lang="ts">
  import { api } from './api';
  import { INSTALL_DISCLAIMER, installLead } from './engineinstall';
  import { engineStatus } from './status';
  import { store } from './store.svelte';
  import type { ConnectionTest, EngineEntry } from './types';

  interface Draft {
    baseUrl: string;
    apiKey: string;
    busy: boolean;
    result: ConnectionTest | null;
    error: string | null;
  }

  let drafts = $state<Record<string, Draft>>({});
  const catalog = $derived(store.engines);
  const cli = $derived(catalog?.engines.filter((e) => e.kind === 'cli') ?? []);
  const apis = $derived(catalog?.engines.filter((e) => e.kind === 'api') ?? []);

  $effect(() => {
    if (!store.engines && !store.enginesLoading) void store.loadEngines(false);
  });

  // Un borrador por motor (lo que se está escribiendo y el resultado de la última prueba).
  $effect(() => {
    for (const e of store.engines?.engines ?? []) {
      if (!drafts[e.id]) drafts[e.id] = { baseUrl: e.base_url ?? '', apiKey: '', busy: false, result: null, error: null };
    }
  });

  function draft(e: EngineEntry): Draft {
    return drafts[e.id];
  }

  function replace(entry: EngineEntry) {
    if (!store.engines) return;
    const i = store.engines.engines.findIndex((x) => x.id === entry.id);
    if (i >= 0) store.engines.engines[i] = entry;
  }

  /** Guarda (si hay cambios) y prueba con lo guardado. */
  async function saveAndTest(e: EngineEntry) {
    const d = draft(e);
    d.busy = true;
    d.error = null;
    d.result = null;
    try {
      const changed = d.apiKey.trim() !== '' || (d.baseUrl.trim() || undefined) !== e.base_url;
      if (changed) {
        replace(await api.setEngineConfig(e.id, d.baseUrl.trim(), d.apiKey.trim()));
        d.apiKey = '';
      }
      d.result = await api.testEngine(e.id);
      await store.loadEngines(false);
    } catch (err) {
      d.error = String(err);
    } finally {
      d.busy = false;
    }
  }

  async function forgetKey(e: EngineEntry) {
    const d = draft(e);
    d.busy = true;
    d.error = null;
    d.result = null;
    try {
      replace(await api.setEngineConfig(e.id, e.base_url, undefined, true));
    } catch (err) {
      d.error = String(err);
    } finally {
      d.busy = false;
    }
  }

  async function testCli(e: EngineEntry) {
    const d = draft(e);
    d.busy = true;
    d.error = null;
    try {
      d.result = await api.testEngine(e.id);
      await store.loadEngines(false);
    } catch (err) {
      d.error = String(err);
    } finally {
      d.busy = false;
    }
  }

  let manualConfirmation = $state<{ id: string; command: string; method: string; action: string } | null>(null);
  const confirmationCurrent = $derived(manualConfirmation && cli.some((e) =>
    e.id === manualConfirmation?.id && e.install?.command === manualConfirmation.command &&
    e.install.method === manualConfirmation.method && e.install.action === manualConfirmation.action
  ));

  $effect(() => {
    if (manualConfirmation && !confirmationCurrent) manualConfirmation = null;
  });

  async function finishManualInstall() {
    if (!manualConfirmation || !confirmationCurrent || store.enginesLoading || !store.connected) return;
    manualConfirmation = null;
    await store.loadEngines(true);
  }

  /** Resultado de la última copia iniciada; las respuestas antiguas no lo cambian. */
  let copyAttempt = $state(0);
  let copyState = $state<{
    id: string;
    attempt: number;
    outcome: 'pending' | 'copied' | 'error';
    message?: string;
  } | null>(null);

  async function copyCommand(id: string, command: string) {
    const attempt = ++copyAttempt;
    copyState = { id, attempt, outcome: 'pending' };
    try {
      await navigator.clipboard.writeText(command);
      if (copyAttempt !== attempt) return;
      copyState = { id, attempt, outcome: 'copied' };
      setTimeout(() => {
        if (copyAttempt === attempt && copyState?.attempt === attempt) copyState = null;
      }, 2000);
    } catch (err) {
      if (copyAttempt === attempt) {
        copyState = { id, attempt, outcome: 'error', message: `No se pudo copiar: ${String(err)}` };
      }
    }
  }

  function ago(ms: number): string {
    const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (s < 60) return 'hace un momento';
    if (s < 3600) return `hace ${Math.round(s / 60)} min`;
    return `hace ${Math.round(s / 3600)} h`;
  }
</script>

{#snippet status(e: EngineEntry)}
  {@const st = engineStatus(e.status, e.personal_session_only)}
  <span class="pill {st.cls}">{st.text}</span>
{/snippet}

{#snippet models(e: EngineEntry)}
  {#if e.models.length}
    <div class="models">
      {#each e.models.slice(0, 12) as m (m.id)}
        <span class="model" title={m.display_name}>{m.id}</span>
      {/each}
      {#if e.models.length > 12}<span class="hint">y {e.models.length - 12} más</span>{/if}
    </div>
  {/if}
{/snippet}

{#snippet outcome(d: Draft | undefined)}
  {#if d?.error}
    <p class="result bad" role="alert">{d.error}</p>
  {:else if d?.result}
    <p class="result" class:ok={d.result.ok} class:bad={!d.result.ok} role="status">{d.result.ok ? '✓' : '✗'} {d.result.detail}</p>
  {/if}
{/snippet}

<section class="page">
  <div class="page-inner">
    <header>
      <div>
        <h1>Modelos</h1>
        <p class="lede">
          Los motores con los que piensan tus agentes. Las CLI se detectan solas; los de API necesitan
          URL y, a veces, una clave, que se guarda en el llavero del sistema y nunca en omaBOT.
        </p>
      </div>
      <button class="btn" onclick={() => store.loadEngines(true)} disabled={store.enginesLoading || !store.connected}>
        {store.enginesLoading ? 'Buscando…' : 'Volver a detectar'}
      </button>
    </header>
    {#if !catalog}
      <p class="blank" role="status">{store.enginesLoading ? 'Buscando motores instalados…' : store.connected && store.enginesError ? store.enginesError : 'Sin conexión con omabotd.'}</p>
    {:else}
      <dl class="facts">
        <div><dt>Motor predeterminado</dt><dd>{catalog.engines.find((e) => e.id === catalog.default_engine)?.display_name ?? catalog.default_engine}</dd></div>
        <div><dt>Listos para usar</dt><dd>{catalog.engines.filter((e) => e.status.state === 'ready').length} de {catalog.engines.length}</dd></div>
        <div><dt>Detectados</dt><dd>{ago(catalog.checked_at_ms)}</dd></div>
      </dl>

      <h2>En este equipo</h2>
      <div class="cards">
        {#each cli as e (e.id)}
          {@const d = drafts[e.id]}
          <article class="card engine" class:default={e.id === catalog.default_engine}>
            <div class="top">
              <h3>{e.display_name}</h3>
              {#if e.id === catalog.default_engine}<span class="tag">Predeterminado</span>{/if}
              {@render status(e)}
            </div>
            {#if e.version || e.status.state === 'not_installed'}
              <p class="meta mono">{e.version ?? `no se encuentra «${e.id}» en el PATH`}</p>
            {/if}
            {#if e.status.state === 'broken' || e.detail}
              <p class="hint">{e.status.state === 'broken' ? e.status.detail : e.detail}</p>
            {/if}
            {#if e.status.state === 'needs_login'}
              <p class="hint">Inicia sesión en la terminal con <code>{e.id} login</code>.</p>
            {/if}
            {#if e.install}
              {@const hint = e.install}
              <div class="install">
                <p class="hint">{installLead(hint)}</p>
                <div class="cmd">
                  <code class="mono">{hint.command}</code>
                  <button class="btn" onclick={() => copyCommand(e.id, hint.command)}>
                    {copyState?.id === e.id && copyState.outcome === 'copied' ? 'Copiado' : 'Copiar'}
                  </button>
                </div>
                {#if copyState?.id === e.id && copyState.outcome === 'error'}
                  <p class="result bad" role="alert">{copyState.message}</p>
                {/if}
                {#if hint.note}<p class="hint">{hint.note}</p>{/if}
                <p class="hint small">{INSTALL_DISCLAIMER}</p>
                <button class="btn" onclick={() => manualConfirmation = { id: e.id, command: hint.command, method: hint.method, action: hint.action }}>
                  Ya he terminado
                </button>
                {#if manualConfirmation?.id === e.id && confirmationCurrent}
                  <div class="confirmation" role="group" aria-label="Confirmar paso manual">
                    <p>Confirma que has terminado el paso manual para volver a detectar el motor.</p>
                    <p>{installLead(hint)}</p>
                    <code class="mono">{manualConfirmation.command}</code>
                    <div class="row">
                      <button class="btn" onclick={() => manualConfirmation = null}>Cancelar</button>
                      <button class="btn primary" onclick={finishManualInstall} disabled={store.enginesLoading || !store.connected}>Confirmar y volver a detectar</button>
                    </div>
                  </div>
                {/if}
              </div>
            {/if}
            {@render models(e)}
            <div class="row">
              <button class="btn" onclick={() => testCli(e)} disabled={d?.busy}>{d?.busy ? 'Probando…' : 'Probar'}</button>
            </div>
            {@render outcome(d)}
          </article>
        {/each}
      </div>

      <h2>Por API</h2>
      <div class="cards">
        {#each apis as e (e.id)}
          {#if drafts[e.id]}
          {@const d = drafts[e.id]}
          <article class="card engine" class:default={e.id === catalog.default_engine}>
            <div class="top">
              <h3>{e.display_name}</h3>
              {#if e.id === catalog.default_engine}<span class="tag">Predeterminado</span>{/if}
              {@render status(e)}
            </div>
            {#if e.detail}<p class="hint">{e.detail}</p>{/if}
            <label class="field">
              <span>URL base</span>
              <input class="input mono" bind:value={drafts[e.id].baseUrl} placeholder={e.default_base_url ?? 'https://servidor/v1'} spellcheck="false" />
            </label>
            {#if e.needs_api_key || e.has_api_key || e.id === 'openai-compat'}
              {#if e.has_api_key}
                <p class="hint">Si cambias la dirección del motor, vuelve a escribir la clave de API.</p>
              {/if}
              <label class="field">
                <span>Clave de API {#if !e.needs_api_key}<small>(si el servidor la pide)</small>{/if}</span>
                <input
                  class="input mono"
                  type="password"
                  autocomplete="off"
                  bind:value={drafts[e.id].apiKey}
                  placeholder={e.has_api_key ? '•••••••• guardada en el llavero' : 'Pega aquí la clave'}
                  spellcheck="false"
                />
              </label>
            {/if}
            {@render models(e)}
            <div class="row">
              <button class="btn primary" onclick={() => saveAndTest(e)} disabled={d.busy || !store.connected}>
                {d.busy ? 'Probando…' : 'Probar conexión'}
              </button>
              {#if e.has_api_key}
                <button class="btn danger" onclick={() => forgetKey(e)} disabled={d.busy}>Olvidar clave</button>
              {/if}
            </div>
            {@render outcome(d)}
          </article>
          {/if}
        {/each}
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
  }
  h2 {
    margin: 10px 0 -8px;
    font-size: 17px;
    color: var(--text-strong);
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr));
    gap: 16px;
  }
  .engine {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
  }
  .top h3 {
    flex: 1 1 auto;
  }
  .default.card {
    border-color: var(--blue);
  }
  .tag {
    color: var(--blue);
    font-size: 12.5px;
    font-weight: 800;
  }
  h3 {
    margin: 0;
    font-size: 18px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .meta {
    margin: -4px 0 0;
    color: var(--soft);
  }
  .hint {
    margin: 0;
  }
  .models {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .model {
    font-family: var(--mono);
    font-size: 12px;
    padding: 2px 8px;
    border-radius: 8px;
    background: var(--bg-dark);
    color: var(--soft);
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row {
    display: flex;
    gap: 10px;
    margin-top: auto;
    padding-top: 4px;
  }
  .result {
    margin: 0;
  }
  .install {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .cmd {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .confirmation {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .confirmation p {
    margin: 0;
  }
  .confirmation code {
    overflow-wrap: anywhere;
  }
  .confirmation .row {
    flex-wrap: wrap;
  }
  .confirmation button {
    max-width: 100%;
    white-space: normal;
  }
  .cmd code {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    padding: 8px 10px;
  }
  .small {
    font-size: 12px;
  }
  code {
    font-family: var(--mono);
    font-size: 12px;
    background: var(--bg-dark);
    padding: 1px 5px;
    border-radius: 6px;
  }
</style>
