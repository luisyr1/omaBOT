<!--
  Pestaña «Secretos» del editor de agentes (#340): los secretos que le has dado con la tarjeta
  de `secret_request`, por nombre de variable y para qué. El valor vive solo en el llavero del
  sistema y nunca llega a la app. «Revocar» lo borra del llavero al momento (con confirmación
  aquí mismo) y sus turnos siguientes ya no lo reciben. Se recarga con `bot_secrets_changed`.

  Vive dentro del <form> del editor: ningún botón es de envío.
-->
<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import type { BotSecret } from './types';

  interface Props {
    botId: string;
    botName: string;
    /** ¿Tiene la capacidad `secrets` (en el formulario, aunque no esté guardada)? */
    canAsk: boolean;
    /** Activa la capacidad en el formulario (hay que guardar el agente después). */
    onEnable: () => void;
  }
  let { botId, botName, canAsk, onEnable }: Props = $props();

  let secrets = $state<BotSecret[] | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** Secreto pendiente de confirmar la revocación. */
  let confirming = $state<string | null>(null);

  $effect(() => {
    void store.secretsVersion[botId];
    void load();
  });

  async function load() {
    try {
      secrets = await api.listBotSecrets(botId);
      error = null;
      if (confirming && !secrets.some((s) => s.name === confirming)) confirming = null;
    } catch (err) {
      error = `No se pudieron leer sus secretos: ${err}`;
    }
  }

  async function revoke(name: string) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      secrets = await api.revokeBotSecret(botId, name);
      confirming = null;
    } catch (err) {
      error = String(err);
      void load();
    } finally {
      busy = false;
    }
  }

  function date(ms: number): string {
    return new Date(ms).toLocaleDateString('es-ES', { day: 'numeric', month: 'short', year: 'numeric' });
  }
</script>

<section class="card">
  <div class="head">
    <span class="label">Secretos de {botName}</span>
    <p class="hint">
      Claves que le has dado con su tarjeta. Viven en el llavero del sistema: aquí solo ves el nombre. Las recibe como
      variables de entorno en las órdenes de sus turnos y, si las repite, salen tapadas.
    </p>
  </div>

  {#if !canAsk}
    <p class="hint notice">
      {botName} no puede pedirte secretos.
      <button type="button" class="link" onclick={onEnable}>Darle «Pedir secretos»</button>
      (y guarda el agente).
    </p>
  {/if}

  {#if error}<p class="error">{error}</p>{/if}

  {#if secrets === null}
    <p class="hint">Cargando…</p>
  {:else if secrets.length === 0}
    <p class="hint">No tiene ninguno.</p>
  {:else}
    <ul class="list">
      {#each secrets as s (s.name)}
        <li>
          <div class="what">
            <code>${s.name}</code>
            {#if s.purpose}<span>{s.purpose}</span>{/if}
            {#if s.scope}<span class="scope">({s.scope})</span>{/if}
            <small>
              Desde el {date(s.created_at_ms)}{s.updated_at_ms !== s.created_at_ms
                ? ` · cambiado el ${date(s.updated_at_ms)}`
                : ''}
            </small>
          </div>
          {#if confirming === s.name}
            <span class="confirm">
              ¿Borrarlo del llavero?
              <button type="button" class="btn danger" disabled={busy} onclick={() => revoke(s.name)}>Revocar</button>
              <button type="button" class="btn" disabled={busy} onclick={() => (confirming = null)}>No</button>
            </span>
          {:else}
            <button type="button" class="btn" disabled={busy || !store.connected} onclick={() => (confirming = s.name)}>
              Revocar
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .head {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .list {
    list-style: none;
    margin: 12px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: var(--r-2);
    background: var(--bg-dark);
  }
  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px;
    overflow-wrap: anywhere;
  }
  .what small {
    flex-basis: 100%;
    color: var(--muted);
    font-size: 12px;
  }
  code {
    font-family: var(--mono);
    font-weight: 700;
  }
  .scope {
    color: var(--muted);
  }
  .confirm {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 14px;
  }
  .error {
    color: var(--red);
  }
  .notice .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--blue);
    font-weight: 800;
    cursor: pointer;
  }
</style>
