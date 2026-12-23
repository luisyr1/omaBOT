<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './api';
  import { store } from './store.svelte';
  import type { ActionReceipt, ReceiptHead, ReceiptVerification } from './types';

  let receipts = $state<ActionReceipt[]>([]);
  let head = $state<ReceiptHead | null>(null);
  let verification = $state<ReceiptVerification | null>(null);
  let pending = $state('');
  let requestId = 0;
  let moreButton = $state<HTMLButtonElement>();
  let error = $state('');
  // Mantén el foco durante la espera. run impide activar dos veces la acción.
  const unavailable = $derived(!!pending || !store.connected);
  const cursor = $derived(receipts.at(-1)?.content.seq);
  const actions: Record<string, string> = {
    aprobacion: 'Aprobación', herramienta: 'Herramienta', herramienta_motor: 'Herramienta del motor',
    envio_pasarela: 'Envío por pasarela', fusion: 'Fusión', pr: 'PR', boveda: 'Bóveda',
    restauracion: 'Restauración',
  };

  $effect(() => {
    if (!store.connected) {
      requestId++;
      pending = '';
      error = '';
      verification = null;
      head = null;
      receipts = [];
    }
  });

  async function run(action: 'load' | 'verify', before?: number) {
    if (unavailable) return;
    const id = ++requestId;
    pending = action === 'verify' ? 'Verificando la cadena…' : 'Consultando recibos…';
    error = '';
    verification = null;
    if (action === 'load' && before === undefined) {
      head = null;
      receipts = [];
    }
    try {
      if (action === 'verify') {
        const result = await api.verifyReceipts();
        if (id === requestId) verification = result;
      } else {
        const page = await api.listReceipts(before);
        if (id !== requestId) return;
        if (before === undefined) head = page.head;
        const firstNew = receipts.length;
        const panel = moreButton?.parentElement;
        receipts = [...receipts, ...page.receipts];
        // Al agotar las páginas desaparece el botón que tenía el foco.
        if (panel && document.activeElement === moreButton && cursor === 1) {
          await tick();
          if (id === requestId && document.activeElement === document.body) {
            panel.querySelectorAll('summary')[firstNew]?.focus();
          }
        }
      }
    } catch {
      if (id !== requestId) return;
      error = action === 'verify' ? 'No se pudo verificar la cadena. Vuelve a pulsar «Verificar cadena».'
        : before === undefined ? 'No se pudieron consultar los recibos. Vuelve a pulsar «Cargar recibos».'
        : 'No se pudieron consultar los recibos anteriores. Vuelve a pulsar «Cargar anteriores».';
    } finally {
      if (id === requestId) pending = '';
    }
  }
</script>

<section class="card receipts" aria-labelledby="receipts-heading">
  <h2 id="receipts-heading">Recibos de acciones</h2>
  <p class="hint">Auditoría encadenada con SHA-256. No incluye textos, argumentos, destinos ni credenciales.</p>
  <div class="buttons">
    <button type="button" class="btn" disabled={!store.connected} aria-disabled={unavailable} aria-busy={pending.startsWith('Consultando')} onclick={() => run('load')}>
      {head === null ? 'Cargar recibos' : 'Actualizar'}
    </button>
    <button type="button" class="btn" class:done={!!verification && !verification.problem} disabled={!store.connected} aria-disabled={unavailable} aria-busy={pending.startsWith('Verificando')} onclick={() => run('verify')}>Verificar cadena</button>
  </div>
  {#if !store.connected}
    <p role="status">Sin conexión. Cuando se restablezca, pulsa «Cargar recibos».</p>
  {:else if pending}
    <p role="status">{pending}</p>
  {:else if error}
    <p role="alert">{error}</p>
  {:else if !head}
    <p role="status">Pulsa «Cargar recibos» para consultar las acciones más recientes.</p>
  {:else if receipts.length === 0}
    <p role="status">No hay recibos. Pulsa «Actualizar» para volver a consultar.</p>
  {/if}
  {#if verification}
    <p role="status">
      {#if verification.problem}
        La cadena no es íntegra. {verification.problem}
      {:else if head && (verification.head.seq !== head.seq || verification.head.hash !== head.hash)}
        La cadena ha cambiado desde la consulta. Pulsa «Actualizar» y vuelve a verificarla.
      {:else}
        Cadena íntegra hasta #{verification.checked}.
      {/if}
    </p>
  {/if}
  {#each receipts as receipt (receipt.content.seq)}
    {@const r = receipt.content}
    <details>
      <summary>
        #{r.seq} · {actions[r.action] ?? r.action} · {r.outcome.replaceAll('_', ' ')} ·
        {new Date(r.at_ms).toLocaleString()}
      </summary>
      <dl>
        {#if r.operation}<dt>Operación</dt><dd>{r.operation}</dd>{/if}
        {#if r.bot_id}<dt>Bot</dt><dd>{r.bot_id}</dd>{/if}
        {#if r.task_id}<dt>Tarea</dt><dd>{r.task_id}</dd>{/if}
        {#if r.reference}<dt>Referencia</dt><dd>{r.reference}</dd>{/if}
        {#if r.pr_number}<dt>PR</dt><dd>#{r.pr_number}</dd>{/if}
        <dt>SHA-256</dt><dd><code>{receipt.hash}</code></dd>
        <dt>Enlace anterior</dt><dd><code>{receipt.previous_hash}</code></dd>
      </dl>
    </details>
  {/each}
  {#if cursor !== undefined && cursor > 1}
    <button type="button" class="btn" bind:this={moreButton} disabled={!store.connected} aria-disabled={unavailable} onclick={() => run('load', cursor)}>Cargar anteriores</button>
  {/if}
  <p class="hint">Exportación en la terminal con <code>omabot recibos exportar</code>.</p>
</section>

<style>
  .receipts { min-width: 0; }
  h2 { margin: 0; color: var(--text-strong); font-size: 18px; }
  p { margin: 10px 0; line-height: 1.45; }
  .buttons { display: flex; flex-wrap: wrap; gap: 8px; margin-block: 12px; }
  .btn[aria-disabled='true'] { opacity: 0.6; }
  details { border-top: 1px solid var(--line); }
  summary { min-height: 40px; padding-block: 9px; color: var(--text); cursor: pointer; overflow-wrap: anywhere; }
  summary:hover { color: var(--text-strong); }
  dl { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: 4px 14px; margin: 0 0 12px; font-size: 13.5px; }
  dt { color: var(--muted); }
  dd { margin: 0; overflow-wrap: anywhere; }
  code { font-family: var(--mono); font-size: 12.5px; }
</style>
