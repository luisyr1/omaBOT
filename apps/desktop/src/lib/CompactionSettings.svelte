<script lang="ts">
  import { api } from './api';
  import Mascot from './Mascot.svelte';
  import { lookFor, nameOf } from './look';
  import { store } from './store.svelte';

  let selected = $state('');
  const botId = $derived(store.botById(selected)?.id ?? store.activeBot?.id ?? store.botOrder[0]?.id ?? '');
  let threshold = $state<number | undefined>();
  let loadedBot = $state('');
  let busy = $state(false);
  let message = $state('');

  $effect(() => {
    const id = botId;
    threshold = undefined;
    loadedBot = '';
    message = '';
    if (!id || !store.connected) return;
    let current = true;
    void api.compactionThreshold(id).then((value) => {
      if (!current) return;
      threshold = value;
      loadedBot = id;
    }).catch(() => {
      if (current) message = 'No se pudo consultar el umbral de este agente.';
    });
    return () => { current = false; };
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const id = botId;
    if (!id || loadedBot !== id || threshold == null || busy || !store.connected) return;
    busy = true;
    message = '';
    try {
      const saved = await api.setCompactionThreshold(id, threshold);
      if (botId === id) {
        threshold = saved;
        message = 'Umbral guardado.';
      }
    } catch (err) {
      if (botId === id) message = `No se pudo guardar el umbral: ${err}`;
    } finally {
      busy = false;
    }
  }
</script>

<section class="page">
  <div class="page-inner">
    <header>
      <h1>Compactación de contexto</h1>
      <p class="lede">Cuando una conversación llena este porcentaje de lo que su motor puede leer, omaBOT la resume para que el bot siga sin perder el hilo. Cada bot tiene el suyo.</p>
    </header>
    {#if !store.connected || !botId}
      <p class="blank" role="status">{!store.connected ? 'Sin conexión con omabotd.' : 'No hay agentes.'}</p>
    {:else}
    <form class="card" onsubmit={save}>
      <label class="setting">
        <span class="what"><span>Agente</span></span>
        <span class="who">
          <span aria-hidden="true"><Mascot {...lookFor(store.botById(botId))} state="idle" size={38} pad={2} /></span>
          <select class="select" value={botId} disabled={busy || !store.botOrder.length}
            onchange={(event) => (selected = event.currentTarget.value)}>
            {#each store.botOrder as bot (bot.id)}
              <option value={bot.id}>{nameOf(bot)}</option>
            {/each}
          </select>
        </span>
      </label>
      <label class="setting">
        <span class="what">
          <span>Umbral automático (%)</span>
          <small>0 desactiva la compactación automática de este bot.</small>
        </span>
        <input class="input" type="number" min="0" max="100" step="1" required bind:value={threshold}
          disabled={!botId || loadedBot !== botId || busy || !store.connected} />
      </label>
      <div class="end">
        {#if message}<span class="note" class:failed={message.startsWith('No se pudo')} role="status">{message}</span>{/if}
        <button class="btn primary" disabled={!botId || loadedBot !== botId || busy || !store.connected}>{busy ? 'Guardando…' : 'Guardar'}</button>
      </div>
    </form>
    {/if}
  </div>
</section>

<style>
  .page-inner { max-width: 860px; }
  .who { display: flex; align-items: center; gap: 8px; }
  .note { color: var(--green); overflow-wrap: anywhere; }
  .note.failed { color: var(--error-text); }
  .end { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 12px; margin-top: 16px; }
</style>
