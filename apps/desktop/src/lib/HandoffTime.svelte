<!-- Hasta cuándo hay tiempo en una cesión del navegador (#1607). Fuera de la región viva: el lector
     de pantalla no lo repite cada minuto. -->
<script lang="ts">
  import { HANDOFF_SOON_MS, handoffPhase, handoffTimeLeft, type HandoffQuestion } from './browser-handoff';

  let { question }: { question: HandoffQuestion } = $props();
  const phase = $derived(handoffPhase(question));
  let now = $state(Date.now());
  const expiry = $derived(phase === 'asking' || phase === 'control' || phase === 'retry' ? question.expires_at_ms : undefined);
  $effect(() => {
    if (expiry === undefined) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(timer);
  });
  const until = $derived(expiry && new Date(expiry).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' }));
  const soon = $derived(expiry !== undefined && expiry - now <= HANDOFF_SOON_MS);
</script>

{#if until}
  <p class="time" class:soon>
    {phase === 'control' ? 'La ventana se cierra a las' : 'Te espera hasta las'} {until} · {handoffTimeLeft(expiry!, now)}
  </p>
{/if}

<style>
  .time {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }
  .time.soon {
    color: var(--yellow);
    font-weight: 700;
  }
</style>
