<!-- La lista que ha publicado un bot (#1777). Todo lo que escribe el bot se pinta como texto. -->
<script lang="ts">
  import { api } from './api';
  import './work-views.css';
  import { groupPublishedItems, publishedDate, safePublishedUrl, type PublishedInbox, type PublishedItem, type PublishedState } from './published-work';

  let { inbox, botName }: { inbox: PublishedInbox; botName: string } = $props();
  const labels: Record<PublishedState, string> = { pending: 'Pendiente', in_progress: 'En curso', waiting: 'En espera', resolved: 'Resuelto' };
  const states = Object.keys(labels) as PublishedState[];
  let filter = $state<PublishedState>('pending');
  let search = $state('');
  let linkError = $state('');
  const groups = $derived(groupPublishedItems(inbox.items, filter, search));
  const count = (state: PublishedState) => inbox.items.filter((item) => item.state === state).length;
  const about = (item: PublishedItem) => [
    item.priority === 'high' ? 'Prioridad alta' : item.priority === 'low' ? 'Prioridad baja' : '',
    item.date ? publishedDate(item.date) : '',
  ].filter(Boolean).join(' · ');

  async function openLink(id: string, url: string) {
    linkError = '';
    try { await api.openUrl(url); } catch { linkError = id; }
  }
</script>

<main class="published wv" aria-labelledby="published-title">
  <header>
    <h1 id="published-title">Bandeja de trabajo</h1>
    <p>Lista de {botName} · actualizada el {new Date(inbox.updated_at_ms).toLocaleString('es', { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' })}</p>
  </header>
  <nav class="states" aria-label="Estado de las tareas">
    {#each states as option (option)}
      <button type="button" aria-pressed={filter === option} onclick={() => (filter = option)}>{labels[option]} <span>{count(option)}</span></button>
    {/each}
  </nav>
  <label class="search">Buscar <input type="search" bind:value={search} placeholder="Buscar tareas" /></label>
  {#each groups as [group, items] (group)}
    {#if group}<h2>{group}</h2>{/if}
    <ul>
      {#each items as item (item.id)}
        {@const link = safePublishedUrl(item.url)}
        <li class="task" class:high={item.priority === 'high'}>
          <p class="title">{item.title}</p>
          {#if item.detail}<p class="detail">{item.detail}</p>{/if}
          {#if about(item)}<p class="about">{about(item)}</p>{/if}
          {#if link}<button class="link" type="button" onclick={() => openLink(item.id, link.url)}>Abrir en {link.domain}</button>{/if}
          {#if linkError === item.id}<p role="alert">No se pudo abrir el enlace.</p>{/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="empty">{search.trim() ? 'Nada coincide con la búsqueda en este estado.' : 'No hay tareas en este estado.'}</p>
  {/each}
</main>

<style>
  .published { box-sizing: border-box; width: 100%; max-width: 1120px; margin: 0 auto; padding: 22px clamp(16px, 4vw, 40px) 48px; font-weight: 500; }
  h1 { margin: 2px 0 0; font-size: 28px; font-weight: 800; letter-spacing: -.01em; color: var(--text-strong); }
  h2 { margin: 20px 0 0; font-size: 16px; color: var(--text-strong); overflow-wrap: anywhere; }
  p { margin: 0; overflow-wrap: anywhere; }
  header p, .about { margin-top: 4px; color: var(--muted); font-size: 13.5px; }
  .states { display: flex; width: fit-content; max-width: 100%; gap: 2px; margin: 22px 0 16px; padding: 3px; border-radius: 12px; background: var(--neutral-wash); }
  .states button { min-height: 34px; padding: 5px 14px; border: 0; border-radius: 9px; background: none; color: var(--muted); font-size: 13.5px; font-weight: 600; cursor: pointer; }
  .states button:hover { color: var(--text-strong); }
  .states button[aria-pressed='true'] { background: var(--surface); color: var(--text-strong); box-shadow: var(--edge), var(--lift-1); }
  .states span { margin-inline-start: 4px; color: var(--muted); font-weight: 500; }
  .search { display: grid; gap: 4px; max-width: 320px; }
  ul { margin: 0; padding: 0; list-style: none; }
  .task { margin-top: 10px; padding: 14px 18px; border-radius: var(--r-2); background: var(--surface); box-shadow: var(--edge); }
  .task.high { box-shadow: var(--edge), inset 3px 0 0 var(--orange, var(--blue)); }
  .title { color: var(--text-strong); }
  .detail { margin-top: 4px; font-size: 14px; white-space: pre-wrap; }
  .link { margin-top: 8px; padding: 0; border: 0; background: none; color: var(--blue); font: inherit; font-size: 13.5px; text-decoration: underline; cursor: pointer; overflow-wrap: anywhere; text-align: start; }
  .empty { margin-top: 20px; color: var(--muted); }
  @media (max-width: 600px) {
    .published { padding: 18px 12px 32px; }
    .states { overflow-x: auto; }
    .states button { flex: 1 0 auto; }
  }
</style>
