<!--
  Revisiones de contactos con correcciones cuyo chat se ha quitado (#916): ya no se puede volver a ellas, así
  que aquí se exportan o se descartan. Sin ninguna, no hay nada a la vista.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { contactsLeft, contactsSession, exportContacts, keepContacts, unexported, watchContacts, type ContactsSession } from './contacts-session';
  import { plural } from './contacts-review';
  import { guardDecisions } from './decision-guard';
  import { store } from './store.svelte';

  let channels = $state.raw<string[]>([]);
  onMount(() => watchContacts(() => (channels = contactsLeft())));
  const gone = $derived(channels.filter((id) => !store.channels.some((channel) => channel.id === id)));
  /** Exportadas desde aquí: se quedan hasta que la persona lo da por bueno. */
  let saved = $state<Record<string, string>>({});
  let sure = $state<string | null>(null);
  let box: HTMLElement | undefined = $state();
  const left = $derived(gone.flatMap((id): { id: string; session: ContactsSession }[] => {
    const session = contactsSession(id);
    return session && (saved[id] || unexported(session)) ? [{ id, session }] : [];
  }));
  // Lo que ya estaba exportado cuando se quitó el chat no se retiene.
  $effect(() => {
    for (const id of gone) if (!left.some((item) => item.id === id)) keepContacts(id);
  });

  async function focus(selector: string) {
    await tick();
    (box?.querySelector<HTMLElement>(selector) ?? document.getElementById('msg'))?.focus();
  }
  function save(id: string) {
    const name = exportContacts(id);
    if (name) saved[id] = name;
    void focus('button');
  }
  function forget(id: string) {
    sure = null;
    delete saved[id];
    keepContacts(id);
    void focus('button');
  }
  function ask(id: string | null) {
    sure = id;
    void focus(id ? '[data-keep]' : 'button');
  }
</script>

{#if left.length}
  <aside class="contacts-left" aria-label="Revisiones de contactos sin chat" bind:this={box}>
    {#each left as { id, session } (id)}
      <div class="item" use:guardDecisions data-decision="contacts-left:{id}">
        {#if saved[id]}
          <p role="status">Descarga preparada: {saved[id]}. Comprueba que la tienes antes de quitar esta copia.</p>
          <button class="btn" type="button" onclick={() => save(id)}>Exportar otra vez</button>
          <button class="btn" type="button" onclick={() => forget(id)}>Quitar</button>
        {:else if sure === id}
          <p role="alert">¿Descartar la revisión? Se {session.corrections.size === 1 ? 'pierde' : 'pierden'} {plural(session.corrections.size, 'corrección', 'correcciones')}.</p>
          <button class="btn" type="button" data-keep onclick={() => ask(null)}>No, conservarla</button>
          <button class="btn danger" type="button" onclick={() => forget(id)}>Descartar todo</button>
        {:else}
          <p role="alert"><strong>El chat ya no está, pero su revisión de contactos sí.</strong>
            {session.source ? `Es la de ${session.source}, con` : 'Tiene'} {plural(session.corrections.size, 'corrección', 'correcciones')} sin exportar.</p>
          <button class="btn" type="button" data-export onclick={() => save(id)}>Exportar la revisión completa</button>
          <button class="btn" type="button" onclick={() => ask(id)}>Descartar</button>
        {/if}
      </div>
    {/each}
  </aside>
{/if}

<style>
  .contacts-left { display: grid; gap: 8px; padding: 10px 20px; background: var(--warning-wash); color: var(--text-strong); font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .item { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; }
  p { flex: 1 1 260px; margin: 0; }
</style>
