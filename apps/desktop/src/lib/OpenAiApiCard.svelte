<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import type { OpenAiApiStatus } from './types';

  let status = $state<OpenAiApiStatus | null>(null);
  let port = $state<number | undefined>(8749);
  let busy = $state(false);
  let error = $state('');
  let token = $state('');

  $effect(() => {
    if (!store.connected) {
      status = null;
      token = '';
      return;
    }
    let current = true;
    api.openAiApiStatus().then((result) => {
      if (!current) return;
      status = result;
      port = result.port;
      error = '';
    }).catch((err) => {
      if (current) error = String(err);
    });
    return () => { current = false; };
  });

  async function run(action: () => Promise<void>) {
    busy = true;
    error = '';
    try {
      await action();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  function configure(enabled: boolean) {
    token = '';
    void run(async () => {
      status = await api.configureOpenAiApi(enabled, port);
      port = status.port;
    });
  }

  function toggleToken() {
    if (token) token = '';
    else void run(async () => { token = await api.openAiApiToken(); });
  }
</script>

<section class="api-card" aria-labelledby="local-api-heading">
  <h2 id="local-api-heading">API local compatible con OpenAI</h2>
  <p>Conecta un cliente de esta máquina a tus bots. El token da acceso al equipo a través de la API. Compártelo solo con clientes de confianza.</p>
  {#if status}
    <p role="status">
      {#if status.base_url}
        Activa en <code>{status.base_url}</code>
      {:else if status.enabled}
        Activada, pero no está escuchando.
      {:else}
        Desactivada
      {/if}
    </p>
    <div class="controls">
      <label>
        Puerto
        <input type="number" min="0" max="65535" step="1" bind:value={port} disabled={busy || !!status.base_url} />
      </label>
      {#if !status.base_url}
        <button onclick={() => configure(true)} disabled={busy || port === undefined || !Number.isInteger(port) || port < 0 || port > 65535}>
          {status.enabled ? 'Reintentar' : 'Activar'}
        </button>
      {/if}
      {#if status.enabled}
        <button onclick={() => configure(false)} disabled={busy}>Desactivar</button>
      {/if}
      {#if status.base_url}
        <button onclick={toggleToken} disabled={busy}>{token ? 'Ocultar token' : 'Mostrar token'}</button>
      {/if}
    </div>
    {#if token}
      <label class="token">
        Token para el cliente
        <input type="text" value={token} readonly spellcheck="false" autocomplete="off" />
      </label>
    {/if}
  {/if}
  {#if error}<p class="api-error" role="alert">{error}</p>{/if}
</section>

<style>
  .api-card { border: 1px solid var(--line); border-radius: 0.75rem; padding: 1rem; margin-bottom: 1.25rem; }
  h2 { font-size: 1.05rem; margin: 0; }
  p { margin: 0.5rem 0; }
  .controls { display: flex; flex-wrap: wrap; align-items: center; gap: 0.65rem; }
  button, input { background: var(--surface); color: var(--text); border: 1px solid var(--line); border-radius: 0.4rem; padding: 0.35rem 0.55rem; }
  button:disabled { opacity: 0.5; }
  input[type='number'] { width: 6rem; }
  .token { display: grid; gap: 0.3rem; margin-top: 0.6rem; max-width: 32rem; }
  .api-error { color: var(--red); }
</style>
