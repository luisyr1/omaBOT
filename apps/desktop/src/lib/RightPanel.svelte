<script lang="ts">
  import { onMount, tick } from 'svelte';
  import PetButton from './PetButton.svelte';
  import PanelRoutines from './PanelRoutines.svelte';
  import { nameOf } from './look';
  import { chatDispatches } from './chat-layout';
  import { askingKey, botSuggestions, panelDelegations, panelScope, panelUsage, tabFromKey, type PanelDelegation, type PanelTab } from './right-panel';
  import { store } from './store.svelte';
  import { templateById } from './templates.svelte';
  import { MEMORY_CHANGE_LABELS, type Dispatch } from './types';
  import { fmtTokens, fmtUsd } from './usage';

  let { onClose }: { onClose: () => void } = $props();
  let tab = $state<PanelTab>('bot');
  let selected = $state<string | null>(null);
  let botTab = $state<HTMLButtonElement>();
  let attentionTab = $state<HTMLButtonElement>();
  const scope = $derived(panelScope(true, store.channel, store.activeBot));
  const bot = $derived(scope?.bot);
  const template = $derived(templateById(bot?.template));
  const role = $derived(bot?.is_front ? 'Principal' : template?.short ?? template?.name ?? 'Papel: sin datos');
  const usage = $derived(scope && store.connected
    ? panelUsage(store.lastUsage[`${scope.bot.id}:${scope.channel.id}`], scope.bot.id, scope.channel.id)
    : null);
  const ideas = $derived(bot ? botSuggestions(store.suggestions, bot.id) : []);
  const grants = $derived(store.grants.filter((grant) => grant.bot_id === bot?.id));
  // Los mismos encargos que enseña la tarjeta del chat de este canal, ni uno más: la regla del
  // chat se aplica a lo que enseña y al último intento de cada tarea.
  const ofThisChat = (list: readonly Dispatch[]) =>
    scope ? chatDispatches(list, scope.channel.bot_id, store.front?.id, store.current === 'general') : [];
  const delegations = $derived(scope && store.connected
    ? panelDelegations(
      ofThisChat(store.chatDispatches),
      (id) => store.workDispatchOf(id),
      (id) => store.taskById(id)?.title,
      (id) => store.seenResults.includes(id),
      (d) => ofThisChat([d]).length > 0,
      3,
      (work) => askingKey(store.attention, work, new Set(store.answeredKeys)),
    )
    : []);
  /** ¿Lo que espera el encargo es un permiso (una aprobación) y no una pregunta? */
  const isPermission = (item: PanelDelegation) =>
    store.attention.find((entry) => entry.key === item.attentionKey)?.kind === 'approval';
  function delegationText(item: PanelDelegation) {
    const who = nameOf(store.botById(item.botId));
    if (item.need === 'result') return `${who} entregó «${item.title}»: el informe está por revisar.`;
    if (item.need === 'answer' && isPermission(item)) return `${who} espera tu permiso para seguir con «${item.title}»: lo tienes en «Te necesita».`;
    if (item.need === 'answer') return `${who} espera tu respuesta para seguir con «${item.title}»: la tienes en «Te necesita».`;
    if (item.need === 'decision') return `${who} espera una decisión en «${item.title}»: el principal te la pedirá en el chat.`;
    return `${who} trabaja en «${item.title}».`;
  }
  const expiry = (ms?: number) => ms == null
    ? 'Hasta reiniciar omabotd'
    : `Vence el ${new Date(ms).toLocaleString('es-ES', { dateStyle: 'short', timeStyle: 'short' })}`;

  onMount(() => botTab?.focus());

  $effect(() => {
    if (tab === 'bot' && store.connected && scope) void store.loadLastUsage(scope.bot.id, scope.channel.id);
  });

  async function select(next: PanelTab, focus = false) {
    tab = next;
    if (focus) {
      await tick();
      (next === 'bot' ? botTab : attentionTab)?.focus();
    }
  }

  function navigate(event: KeyboardEvent) {
    const next = tabFromKey(tab, event.key);
    if (!next) return;
    event.preventDefault();
    void select(next, true);
  }

  /**
   * «Responder ahora»: elige en «Te necesita» la petición por la que espera el bot, la lleva a la
   * vista y le pone el foco. Solo la elige: no pulsa ninguna respuesta. La petición se vuelve a
   * comprobar al pulsar (el paso del tiempo no repinta el botón): si la mostrada ha vencido, va a
   * la siguiente vigente; si no queda ninguna, se relee la bandeja y no se elige nada. Solo vale
   * para el intento presentado (`dispatchId`) y si sigue en este chat: reasignado o cambiado, igual.
   */
  async function answerNow(taskId: string, dispatchId: string | undefined) {
    const work = store.workDispatchOf(taskId);
    const same = !!work && work.id === dispatchId && work.state === 'running' && ofThisChat([work]).length > 0;
    const key = same ? askingKey(store.attention, work, new Set(store.answeredKeys)) : undefined;
    if (!key) return void store.loadAttention();
    // Pasar por `null` vuelve a elegirla aunque la persona se haya movido a otra desde entonces.
    selected = null;
    await tick();
    selected = key;
    // Una vuelta para elegirla en la bandeja y otra para pintar sus respuestas antes de medir.
    await tick();
    await tick();
    const card = [...document.querySelectorAll<HTMLElement>('#right-attention li[data-attention-key]')]
      .find((li) => li.dataset.attentionKey === key);
    if (!card) return;
    card.querySelector<HTMLButtonElement>('button.main')?.focus({ preventScroll: true });
    card.scrollIntoView({ block: 'nearest' });
    // Las pestañas del panel son fijas: que no tapen el principio de la pregunta.
    const tabs = card.closest('aside')?.querySelector('.top');
    const hidden = tabs ? tabs.getBoundingClientRect().bottom + 8 - card.getBoundingClientRect().top : 0;
    if (hidden > 0) card.closest('aside')?.scrollBy({ top: -hidden });
  }

  function openSuggestion(id: string) {
    selected = `suggestion:${id}`;
    void select('attention', true);
  }
</script>

<aside id="right-panel" aria-label="Panel derecho">
  <div class="top">
    <div role="tablist" aria-label="Panel derecho">
      <button bind:this={botTab} type="button" role="tab" id="right-tab-bot" aria-controls="right-bot"
        aria-selected={tab === 'bot'} tabindex={tab === 'bot' ? 0 : -1}
        onkeydown={navigate} onclick={() => select('bot')}>El bot</button>
      <button bind:this={attentionTab} type="button" role="tab" id="right-tab-attention" aria-controls="right-attention"
        aria-selected={tab === 'attention'} tabindex={tab === 'attention' ? 0 : -1}
        onkeydown={navigate} onclick={() => select('attention')}>Te necesita</button>
    </div>
    <button class="close" type="button" aria-label="Plegar panel derecho" onclick={onClose}>×</button>
  </div>
  <section id="right-bot" role="tabpanel" aria-labelledby="right-tab-bot" tabindex="0" hidden={tab !== 'bot'}>
    {#if tab === 'bot'}
      {#if bot && scope}
        {#key scope.key}
          <div class="hero">
            <PetButton {bot} state={store.connected ? store.stateOf(bot.id) : 'sleeping'} size={148} pad={12} still />
            <h2>{nameOf(bot)}</h2>
            <p>{role} · {store.connected ? store.nowFor(bot.id) : 'Sin conexión'}</p>
          </div>
          <dl>
            <dt>Motor</dt><dd>{(bot.engine === 'default' ? store.status?.default_engine : bot.engine) || 'Sin datos'}</dd>
            <dt>Último uso en este canal</dt>
            <dd>{usage ? `${fmtTokens(usage.input_tokens)} entrada · ${fmtTokens(usage.output_tokens)} salida` : 'Sin datos'}</dd>
            <dt>Coste informado</dt><dd>{usage?.cost_micros == null ? 'Sin datos' : fmtUsd(usage.cost_micros)}</dd>
          </dl>
          <PanelRoutines botId={bot.id} />
          <h3>Sugerencias</h3>
          {#each ideas as idea (idea.id)}
            <details>
              <summary>{idea.title}</summary>
              {#if idea.detail}<p class="detail">{idea.detail}</p>{/if}
              {#if idea.memory}
                <p>{idea.memory.summary}</p>
                <p>De {idea.memory.entries_before} a {idea.memory.entries_after} entradas. Lo que sale va al archivo y se puede recuperar.</p>
                {#if idea.memory.dropped?.length}
                  <p>Cambios descartados por omaBOT: {idea.memory.dropped.length}.</p>
                {/if}
                <ul>
                  {#each idea.memory.changes as change, index (index)}
                    <li>
                      <strong>{MEMORY_CHANGE_LABELS[change.kind]}</strong>
                      {#if change.note}<p>{change.note}</p>{/if}
                      {#each change.before as line, i (i)}<p><del>{line}</del></p>{/each}
                      {#if change.after}<p><ins>{change.after}</ins></p>{/if}
                    </li>
                  {/each}
                </ul>
              {/if}
              <button type="button" onclick={() => openSuggestion(idea.id)}>Revisar sugerencia</button>
            </details>
          {:else}
            <p>{store.connected ? 'No hay sugerencias pendientes.' : 'Sin datos de sugerencias.'}</p>
          {/each}
          {#if grants.length}
            <h3>Permitido en esta sesión</h3>
            {#each grants as grant (grant.id)}
              <div class="entry">
                <div>
                  <p>{grant.approval.action}{grant.approval.scope ? ` · ${grant.approval.scope}` : ''}</p>
                  <p>Respuesta recordada «{grant.answer}» · {grant.uses === 1 ? '1 uso' : `${grant.uses} usos`}</p>
                  <p>{expiry(grant.expires_at_ms)}</p>
                </div>
                <button type="button" disabled={!store.connected} onclick={() => store.revokeGrant(grant)}>Revocar</button>
              </div>
            {/each}
          {/if}
        {/key}
      {:else}
        <p>Sin datos del bot en este canal.</p>
      {/if}
    {/if}
  </section>
  <section id="right-attention" role="tabpanel" aria-labelledby="right-tab-attention" tabindex="0" hidden={tab !== 'attention'}>
    {#if tab === 'attention'}
      {#await import('./InboxView.svelte') then { default: InboxView }}
        <InboxView compact selectedKey={selected} />
      {:catch}
        <p role="alert">No se pudo cargar «Te necesita».</p>
      {/await}
      <h3>Ahora mismo</h3>
      {#if store.connection.state === 'connecting'}
        <p role="status">Conectando con omabotd…</p>
      {:else if !store.connected}
        <p role="status">Sin conexión con omabotd: la actividad vuelve al reconectar.</p>
      {:else if scope}
        {#if delegations.length}
          <ul class="delegations" aria-label="Encargos de este chat">
            {#each delegations as item (item.taskId)}
              <li>
                <p>{delegationText(item)}</p>
                {#if item.need === 'answer' && item.attentionKey}
                  {@const taskId = item.taskId}
                  {@const dispatchId = item.dispatchId}
                  <button type="button"
                    aria-label="Responder ahora a {nameOf(store.botById(item.botId))}: ir a su {isPermission(item) ? 'petición de permiso' : 'pregunta'} en «Te necesita»"
                    onclick={() => answerNow(taskId, dispatchId)}>Responder ahora</button>
                {:else}
                  <button type="button"
                    onclick={() => store.openTasks({ taskId: item.taskId, focus: item.need === 'result' ? 'result' : null })}>
                    {item.need === 'result' ? 'Ver el informe en Tareas' : 'Seguir en Tareas'}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#key scope.key}
          {#await import('./ActivityPanel.svelte') then { default: ActivityPanel }}
            <ActivityPanel target={{ kind: 'bot', id: scope.bot.id }} compactChannel={scope.channel.id} />
          {:catch}
            <p role="alert">No se pudo abrir la actividad. Vuelve a abrir el panel para reintentarlo.</p>
          {/await}
        {/key}
      {:else}
        <p>Este canal no tiene un bot cuya actividad mostrar.</p>
      {/if}
      {#if store.bots.length}
        <h3>Actividad del equipo</h3>
        {#each store.bots as member (member.id)}
          <button type="button" onclick={() => store.openTasks({ botId: member.id })}>
            Ver actividad de {nameOf(member)} · {store.connected ? store.nowFor(member.id) : 'Sin conexión'}
          </button>
        {/each}
      {/if}
    {/if}
  </section>
</aside>

<style>
  aside { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg-dark); border-inline-start: 1px solid var(--line); color: var(--text); overflow: auto; }
  .top { position: sticky; top: 0; z-index: 1; display: flex; gap: 4px; background: var(--bg-dark); padding: 6px; border-bottom: 1px solid var(--line); }
  [role="tablist"] { flex: 1; display: flex; flex-wrap: wrap; gap: 4px; }
  button { min-height: 44px; min-width: 44px; border: 1px solid var(--line); border-radius: 8px; color: var(--text-strong); background: var(--surface); padding: 4px 8px; }
  [aria-selected="true"] { border-color: var(--blue); text-decoration: underline; }
  :is(button, section, summary):focus-visible { outline: 2px solid var(--text-strong); outline-offset: -2px; }
  section:not([hidden]) { display: flex; flex-direction: column; gap: 10px; padding: 12px; }
  .hero { display: flex; flex-direction: column; align-items: center; text-align: center; }
  h2, h3, p, dl, dd { margin: 0; overflow-wrap: anywhere; }
  dl { display: grid; gap: 4px; padding: 10px; background: var(--surface); border-radius: 8px; }
  dt { color: var(--muted); }
  dd { color: var(--text-strong); }
  .entry { display: flex; align-items: center; justify-content: space-between; gap: 8px; text-align: start; overflow-wrap: anywhere; }
  .entry div { min-width: 0; }
  details { background: var(--surface); padding: 8px; border-radius: 8px; overflow-wrap: anywhere; }
  summary { min-height: 44px; cursor: pointer; }
  .detail { white-space: pre-line; }
  .delegations { display: grid; gap: 8px; margin: 0; padding: 0; list-style: none; }
  .delegations li { display: grid; gap: 6px; padding: 8px; background: var(--surface); border-radius: 8px; }
</style>
