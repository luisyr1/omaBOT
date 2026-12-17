<script lang="ts">
  import type { createUpdateNotice } from './update';

  // El propietario conserva el controlador durante el reinicio del daemon.
  let { notice }: { notice: ReturnType<typeof createUpdateNotice> } = $props();
  const messages = {
    preparing: 'Preparando la actualización…',
    waiting: 'Esperando a que terminen los encargos…',
    installing: 'Instalando la actualización…',
    restarting: 'Comprobando el reinicio de omaBOT. La desconexión es temporal.',
  };
  const reasons = {
    profile_error: 'Solo se puede actualizar la instalación predeterminada de omaBOT.',
    build_error: 'No se pudo preparar la actualización.',
    unsupported_daemon: 'El servicio de omaBOT instalado no admite la espera segura. Deja terminar los encargos y actualiza manualmente una vez.',
  };
  // La confirmación vale solo para la oferta mostrada: otra comprobación la retira.
  let confirming = $state.raw<object>();

  $effect(() => { void notice.check(); });
</script>

{#if $notice}
  <aside aria-label="Actualización de omaBOT" aria-live="polite">
    {#if $notice.state === 'progress'}
      <span>{messages[$notice.step]}</span>
      {#if $notice.step === 'waiting' && notice.cancel}
        {#if $notice.cancellation === 'pending'}
          <span>Cancelación solicitada…</span>
        {:else}
          {#if $notice.cancellation === 'failed'}<span>No se pudo solicitar la cancelación.</span>{/if}
          <button onclick={notice.cancel}>Cancelar espera</button>
        {/if}
      {/if}
    {:else if $notice.state === 'checked'}
      {@const offer = $notice.offer}
      <div>
        <strong>Hay una actualización</strong>
        {#if offer.can_install === true}
          <div>{offer.origin.channel} · {offer.origin.url} · {offer.origin.branch}</div>
          <code>{offer.installed.sha} → {offer.candidate.sha}</code>
          {#if confirming === offer}
            <p>¿Instalar esta revisión de ese origen y rama? omaBOT esperará a que terminen los encargos y se reiniciará.</p>
          {/if}
        {/if}
      </div>
      {#if offer.can_install === true}
        {#if confirming === offer}
          <span class="actions">
            <button onclick={notice.install}>Confirmar e instalar</button>
            <button class="secondary" onclick={() => { confirming = undefined; }}>Ahora no</button>
          </span>
        {:else}
          <button onclick={() => { confirming = offer; }}>Actualizar</button>
        {/if}
      {/if}
    {:else if $notice.state === 'updated'}
      <span>omaBOT se ha actualizado.{#if $notice.reopen} Vuelve a abrir la aplicación para usar la nueva versión.{/if}</span>
    {:else}
      {#if $notice.state === 'cancelled'}
        <span>Actualización cancelada.</span>
      {:else if $notice.state === 'busy'}
        <span>Hay una actualización en curso en este perfil.</span>
      {:else}
        <span>No se pudo completar la actualización.{#if $notice.state === 'failed' && $notice.reason} {reasons[$notice.reason]}{/if}</span>
      {/if}
      <button onclick={notice.check}>Volver a comprobar</button>
    {/if}
  </aside>
{/if}

<style>
  aside {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 16px;
    background: var(--surface);
    border-bottom: 1px solid var(--line);
    color: var(--text);
    overflow-wrap: anywhere;
  }
  strong { color: var(--text-strong); }
  code { color: var(--muted); }
  p { margin: 6px 0 0; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; }
  button.secondary { background: var(--surface-2); color: var(--text); border: 1px solid var(--line); }
  button {
    padding: 8px 14px;
    border: 0;
    border-radius: 8px;
    background: var(--blue);
    color: var(--on-accent);
    cursor: pointer;
  }
</style>
