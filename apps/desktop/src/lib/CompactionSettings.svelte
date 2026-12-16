<script lang="ts">
  import { api } from './api';
  import { nameOf } from './look';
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
    <h1>Compactación de contexto</h1>
    <form class="card" onsubmit={save}>
      <label class="field">
        <span>Agente</span>
        <select class="select" value={botId} disabled={busy || !store.botOrder.length}
          onchange={(event) => (selected = event.currentTarget.value)}>
          {#each store.botOrder as bot (bot.id)}
            <option value={bot.id}>{nameOf(bot)}</option>
          {/each}
        </select>
      </label>
      <label class="field">
        <span>Umbral automático (%)</span>
        <input class="input" type="number" min="0" max="100" step="1" required bind:value={threshold}
          disabled={!botId || loadedBot !== botId || busy || !store.connected} />
        <small>0 desactiva la compactación automática de este bot.</small>
      </label>
      <button class="btn primary" disabled={!botId || loadedBot !== botId || busy || !store.connected}>Guardar</button>
      {#if !store.connected || !botId || message}
        <span role="status">{!store.connected ? 'Sin conexión con omabotd.' : !botId ? 'No hay agentes.' : message}</span>
      {/if}
    </form>
  </div>
</section>

<style>
  form { display: grid; justify-items: start; gap: 12px; }
</style>
