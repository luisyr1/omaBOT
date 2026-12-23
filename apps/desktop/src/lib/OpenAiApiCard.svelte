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

<section class="card api-card" aria-labelledby="local-api-heading">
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
        <input class="input" type="number" min="0" max="65535" step="1" bind:value={port} disabled={busy || !!status.base_url} />
      </label>
      {#if !status.base_url}
        <button class="btn" onclick={() => configure(true)} disabled={busy || port === undefined || !Number.isInteger(port) || port < 0 || port > 65535}>
          {status.enabled ? 'Reintentar' : 'Activar'}
        </button>
      {/if}
      {#if status.enabled}
        <button class="btn" onclick={() => configure(false)} disabled={busy}>Desactivar</button>
      {/if}
      {#if status.base_url}
        <button class="btn" onclick={toggleToken} disabled={busy}>{token ? 'Ocultar token' : 'Mostrar token'}</button>
      {/if}
    </div>
    {#if token}
      <label class="token">
        Token para el cliente
        <input class="input" type="text" value={token} readonly spellcheck="false" autocomplete="off" />
      </label>
    {/if}
  {/if}
  {#if error}<p class="api-error" role="alert">{error}</p>{/if}
</section>

<style>
  .api-card { max-width: 760px; border-color: transparent; box-shadow: var(--lift-1), var(--edge); }
  h2 { margin: 0; color: var(--text-strong); font-size: 18px; }
  p { margin: 8px 0; line-height: 1.5; }
  code { font-family: var(--mono); overflow-wrap: anywhere; }
  .controls { display: flex; flex-wrap: wrap; align-items: end; gap: 12px; margin-top: 14px; }
  label { display: grid; gap: 6px; color: var(--soft); font-size: 13px; font-weight: 800; }
  input[type='number'] { width: 8rem; }
  .token { margin-top: 14px; max-width: 32rem; }
  .token input { font-family: var(--mono); }
  .api-error { color: var(--red); }
</style>
