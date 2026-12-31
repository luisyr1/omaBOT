<!--
  La lista que ha publicado un bot (#1777). Todo lo que escribe el bot se pinta como texto.
  Pedir un cambio no toca la tarea: queda «Pedido a …» hasta que el bot publica la lista otra vez.
-->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { api } from './api';
  import './work-views.css';
  import { language, t } from './i18n';
  import { availableActions, groupPublishedItems, publishedDate, safePublishedUrl, settledRequests, type PublishedAction, type PublishedInbox, type PublishedItem, type PublishedRequest, type PublishedState } from './published-work';

  let { inbox, botName, connected = true, onAsk, onTalk }: {
    inbox: PublishedInbox;
    botName: string;
    connected?: boolean;
    /** Sin ellas (un omabotd anterior), la lista es de solo lectura. */
    onAsk?: (item: PublishedItem, action: PublishedAction) => Promise<void>;
    onTalk?: (item: PublishedItem) => void;
  } = $props();
  const states: PublishedState[] = ['pending', 'in_progress', 'waiting', 'resolved'];
  let filter = $state<PublishedState>('pending');
  let search = $state('');
  let linkError = $state('');
  /** Peticiones que salen hacia omabotd: la segunda pulsación no hace nada. */
  let sending = $state<Record<string, PublishedAction>>({});
  let problems = $state<Record<string, string>>({});
  let announcement = $state('');
  let page: HTMLElement | undefined = $state();
  const groups = $derived(groupPublishedItems(inbox.items, filter, search));
  const requests = $derived(new Map((inbox.requests ?? []).map((request) => [request.item_id, request])));
  const count = (state: PublishedState) => inbox.items.filter((item) => item.state === state).length;
  const about = (item: PublishedItem) => [
    item.priority === 'high' ? t('workInbox.high', {}, $language) : item.priority === 'low' ? t('workInbox.low', {}, $language) : '',
    item.date ? publishedDate(item.date) : '',
  ].filter(Boolean).join(' · ');

  // Lo que pasa con lo pedido se cuenta aunque la tarea haya cambiado de pestaña.
  let seen: { requests: PublishedRequest[]; items: PublishedItem[] } | undefined;
  $effect(() => {
    const now = { requests: inbox.requests ?? [], items: inbox.items };
    const said = seen ? settledRequests(seen.requests, now.requests).map(({ item_id, failure }) => {
      const title = [...now.items, ...seen!.items].find((item) => item.id === item_id)?.title ?? '';
      return failure
        ? `${title}: ${t(`workInbox.failure.${failure}`, { bot: botName }, untrack(() => $language))}`
        : t('workInbox.confirmed', { bot: botName, title }, untrack(() => $language));
    }) : [];
    seen = now;
    if (said.length) announcement = said.join(' ');
  });

  async function ask(item: PublishedItem, action: PublishedAction) {
    if (!onAsk || !connected || sending[item.id]) return;
    sending[item.id] = action;
    delete problems[item.id];
    try {
      await onAsk(item, action);
      announcement = t(`workInbox.asked.${action}`, { bot: botName }, $language);
    } catch (reason) {
      problems[item.id] = t('workInbox.askFailed', { reason: reason instanceof Error ? reason.message : String(reason) }, $language);
    } finally {
      delete sending[item.id];
    }
    // El botón pulsado ya no está: el foco pasa a lo que lo sustituye, no al principio de la página.
    await tick();
    if (document.activeElement && document.activeElement !== document.body) return;
    [...page?.querySelectorAll<HTMLElement>('[data-state-of]') ?? []].find((el) => el.dataset.stateOf === item.id)?.focus();
  }

  async function openLink(id: string, url: string) {
    linkError = '';
    try { await api.openUrl(url); } catch { linkError = id; }
  }
</script>

<main class="published wv" aria-labelledby="published-title" bind:this={page}>
  <header>
    <h1 id="published-title">{t('workInbox.title', {}, $language)}</h1>
    <p>{t('workInbox.updated', { bot: botName, date: new Date(inbox.updated_at_ms).toLocaleString($language, { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' }) }, $language)}</p>
  </header>
  <p class="sr-only" role="status">{announcement}</p>
  <nav class="states" aria-label={t('workInbox.states', {}, $language)}>
    {#each states as option (option)}
      <button type="button" aria-pressed={filter === option} onclick={() => (filter = option)}>{t(`workInbox.state.${option}`, {}, $language)} <span>{count(option)}</span></button>
    {/each}
  </nav>
  <label class="search">{t('workInbox.search', {}, $language)} <input type="search" bind:value={search} placeholder={t('workInbox.searchHint', {}, $language)} /></label>
  {#if onAsk && !connected}<p class="state">{t('workInbox.offline', {}, $language)}</p>{/if}
  {#each groups as [group, items] (group)}
    {#if group}<h2>{group}</h2>{/if}
    <ul>
      {#each items as item (item.id)}
        {@const link = safePublishedUrl(item.url)}
        {@const request = requests.get(item.id)}
        <li class="task" class:high={item.priority === 'high'}>
          <p class="title">{item.title}</p>
          {#if item.detail}<p class="detail">{item.detail}</p>{/if}
          {#if about(item)}<p class="about">{about(item)}</p>{/if}
          {#if link}<button class="link" type="button" onclick={() => openLink(item.id, link.url)}>{t('workInbox.open', { domain: link.domain }, $language)}</button>{/if}
          {#if linkError === item.id}<p role="alert">{t('workInbox.openFailed', {}, $language)}</p>{/if}
          {#if onAsk && onTalk}
            {#if request && !request.failure}
              <p class="state asked" tabindex="-1" data-state-of={item.id}>{t(`workInbox.asked.${request.action}`, { bot: botName }, $language)}</p>
            {:else if request}
              <p class="state unmet" tabindex="-1" data-state-of={item.id}>{t(`workInbox.wanted.${request.action}`, {}, $language)}: {t(`workInbox.failure.${request.failure}`, { bot: botName }, $language)}</p>
            {/if}
            {#if problems[item.id]}<p class="problem" role="alert">{problems[item.id]}</p>{/if}
            <div class="actions" role="group" aria-label={t('workInbox.actions', { title: item.title }, $language)}>
              {#if !request || request.failure}
                {#each availableActions(item.state) as action (action)}
                  <button class="btn" type="button" disabled={!connected} aria-disabled={!!sending[item.id]} aria-busy={sending[item.id] === action} onclick={() => void ask(item, action)}>{t(`workInbox.ask.${action}`, {}, $language)}</button>
                {/each}
              {/if}
              <button class="btn quiet" type="button" onclick={() => onTalk(item)}>{t('workInbox.talk', { bot: botName }, $language)}</button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="empty">{search.trim() ? t('workInbox.noMatch', {}, $language) : t('workInbox.empty', {}, $language)}</p>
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
  .actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 12px; }
  .actions .btn { max-width: 100%; white-space: normal; overflow-wrap: anywhere; text-align: start; }
  /* Sola, sin caja a la vista: su texto se alinea con el de la tarea. */
  .actions .btn.quiet:first-child { margin-inline-start: -15px; }
  .state { margin-top: 10px; color: var(--soft); font-size: 13.5px; }
  .state.asked { color: var(--text-strong); font-weight: 600; }
  .state.unmet { padding-inline-start: 10px; border-inline-start: 2px solid var(--yellow); }
  .state:focus { outline: none; }
  .problem { margin-top: 8px; color: var(--red); font-size: 13.5px; }
  .sr-only { position: absolute; width: 1px; height: 1px; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .empty { margin-top: 20px; color: var(--muted); }
  @media (max-width: 600px) {
    .published { padding: 18px 12px 32px; }
    .states { overflow-x: auto; }
    .states button { flex: 1 0 auto; }
  }
</style>
