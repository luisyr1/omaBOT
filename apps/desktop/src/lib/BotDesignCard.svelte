<!-- El agente que otro propone en el chat (#1771). Se puede abrir las veces que haga falta y solo lo crea la persona. -->
<script lang="ts">
  import { outsideText } from './bot-design';
  import { draftLook, visibleNeeds } from './bot-draft';
  import { designDraft } from './bot-draft-session.svelte';
  import { nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import { store } from './store.svelte';
  import type { BotDesign } from './types';

  let { design }: { design: BotDesign } = $props();
  const created = $derived(store.botById(design.created_bot_id));
  const permissions = $derived(visibleNeeds(design.draft, store.plugins).length);

  function review() {
    designDraft.open(design);
    // Mientras se crea otra, `open` no la cambia: se enseña la que se está creando.
    store.view = { kind: 'agent', botId: null, design: designDraft.design?.id ?? design.id };
  }
</script>

<article class="design" aria-label={`Propuesta de agente: ${design.draft.name}`}>
  <Mascot {...draftLook(design.draft)} state="idle" still size={64} pad={4} />
  <div class="words">
    <strong>{created ? nameOf(created) : design.draft.name}</strong>
    {#if design.created_bot_id}
      <p>{created ? 'Ya lo has creado con esta propuesta.' : 'Lo creaste con esta propuesta y ya no está en tu equipo.'}</p>
    {:else}
      <p>Aún no existe. {permissions ? `Te sugiere ${permissions} ${permissions === 1 ? 'permiso' : 'permisos'}, sin conceder.` : 'No necesita permisos.'}</p>
      {#if design.outside?.length}<p class="warn">Antes de proponerlo había leído {outsideText(design.outside)}.</p>{/if}
    {/if}
  </div>
  {#if created}
    <button type="button" class="btn" onclick={() => void store.openBot(created)}>Abrir su chat</button>
  {:else if !design.created_bot_id}
    <button type="button" class="btn primary" onclick={review}>Revisar y crear</button>
  {/if}
</article>

<style>
  .design { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 10px 14px; max-width: 620px; padding: 12px 16px 12px 10px; border: 1px solid var(--line); border-radius: var(--r-3); background: var(--surface); }
  .words { display: grid; gap: 2px; min-width: 0; }
  strong { color: var(--text-strong); font-size: 16px; overflow-wrap: anywhere; }
  p { margin: 0; color: var(--muted); font-size: 13.5px; line-height: 1.5; }
  .warn { color: var(--yellow); }
  @media (max-width: 560px) {
    .design { grid-template-columns: auto minmax(0, 1fr); }
    .design .btn { grid-column: 1 / -1; }
  }
</style>
