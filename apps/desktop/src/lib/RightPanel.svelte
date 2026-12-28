<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Mascot from './Mascot.svelte';
  import PetButton from './PetButton.svelte';
  import PanelRoutines from './PanelRoutines.svelte';
  import { lookFor, nameOf } from './look';
  import { mascotThemeColor, nearestColor } from './mascotPalette';
  import { glide } from './motion';
  import { chatDispatches } from './chat-layout';
  import { composerBusy } from './inbox';
  import { askingKey, botSuggestions, panelDelegations, panelScope, panelUsage, tabFromKey, type PanelDelegation, type PanelTab } from './right-panel';
  import { skinState } from './skin';
  import { store } from './store.svelte';
  import { templateById } from './templates.svelte';
  import { MEMORY_CHANGE_LABELS, type Dispatch } from './types';
  import { fmtTokens, fmtUsd } from './usage';

  let { onClose }: { onClose: () => void | Promise<void> } = $props();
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

  /** Deja una petición escrita en el chat, sin enviarla y sin pisar lo que ya haya. */
  async function askForIdeas() {
    if (!scope) return;
    const { id } = scope.channel;
    const prompt = '¿Qué mejorarías de cómo trabajamos? Propón una o dos ideas.';
    if (!composerBusy(store.draftOf(id), store.drafts[id]?.length ?? 0, store.hasPendingClipboardPaste(id), prompt)) {
      store.setDraft(id, prompt);
    }
    // En estrecho el panel tapa el chat.
    if (document.getElementById('msg')?.closest('[inert]')) await onClose();
    await tick();
    document.getElementById('msg')?.focus();
  }

  function openSuggestion(id: string) {
    selected = `suggestion:${id}`;
    void select('attention', true);
  }
</script>

<aside id="right-panel" aria-label="Panel derecho">
  <div class="top">
    <div role="tablist" aria-label="Panel derecho">
      <span class="glide" role="presentation" use:glide={'[aria-selected="true"]'}></span>
      <button bind:this={botTab} type="button" role="tab" id="right-tab-bot" aria-controls="right-bot"
        aria-selected={tab === 'bot'} tabindex={tab === 'bot' ? 0 : -1}
        onkeydown={navigate} onclick={() => select('bot')}>El bot</button>
      <button bind:this={attentionTab} type="button" role="tab" id="right-tab-attention" aria-controls="right-attention"
        aria-selected={tab === 'attention'} data-count={store.attention.length || undefined} tabindex={tab === 'attention' ? 0 : -1}
        onkeydown={navigate} onclick={() => select('attention')}>Te necesita</button>
    </div>
    <button class="close" type="button" aria-label="Plegar panel derecho" onclick={onClose}><svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l6 6-6 6 M13 6l6 6-6 6" /></svg></button>
  </div>
  <section id="right-bot" role="tabpanel" aria-labelledby="right-tab-bot" tabindex="0" hidden={tab !== 'bot'}>
    {#if tab === 'bot'}
      {#if bot && scope}
        {#key scope.key}
          <div class="hero" style:--bot={mascotThemeColor(nearestColor(lookFor(bot).color), $skinState.mascotTheme?.tokens)}>
            <PetButton {bot} state={store.connected ? store.stateOf(bot.id) : 'sleeping'} size={148} pad={12} />
            <h2>{nameOf(bot)}</h2>
            <p>{role} · {store.connected ? store.nowFor(bot.id) : 'Sin conexión'}</p>
          </div>
          {@const engine = (bot.engine === 'default' ? store.status?.default_engine : bot.engine) || ''}
          <dl>
            <div><dt>Motor</dt><dd class:none={!engine}>{engine || 'Sin datos'}</dd></div>
            <div><dt>Último uso en este canal</dt>
              <dd class:none={!usage}>{usage ? `${fmtTokens(usage.input_tokens)} entrada · ${fmtTokens(usage.output_tokens)} salida` : 'Sin datos'}</dd></div>
            <div><dt>Coste informado</dt><dd class:none={usage?.cost_micros == null}>{usage?.cost_micros == null ? 'Sin datos' : fmtUsd(usage.cost_micros)}</dd></div>
          </dl>
          <PanelRoutines botId={bot.id} />
          <h3>Sugerencias</h3>
          {#each ideas as idea (idea.id)}
            <details>
              <summary><span>{idea.title}</span><svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6-6 6" /></svg></summary>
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
            {#if store.connected}
              <div class="blank">
                <p>No hay sugerencias pendientes.</p>
                <p class="soft">Si {nameOf(bot)} ve algo que mejorar, lo propondrá aquí para que decidas.</p>
                <button type="button" onclick={() => void askForIdeas()}>Pedirle ideas</button>
              </div>
            {:else}
              <p class="soft">Sin datos de sugerencias.</p>
            {/if}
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
        <div class="team">
          {#each store.bots as member (member.id)}
            <button type="button" class="member" onclick={() => store.openTasks({ botId: member.id })}>
              <Mascot {...lookFor(member)} state={store.connected ? store.stateOf(member.id) : 'sleeping'} size={30} pad={0} still />
              <span class="member-text"><span class="sr-only">{'Ver actividad de '}</span><strong>{nameOf(member)}</strong><span class="sr-only">{' · '}</span>
                <span class="soft">{store.connected ? store.nowFor(member.id) : 'Sin conexión'}</span></span>
              <svg class="go" viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6-6 6" /></svg>
            </button>
          {/each}
        </div>
      {/if}
    {/if}
  </section>
</aside>

<style>
  aside { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg-dark); border-inline-start: 1px solid var(--line); color: var(--text); font-size: 14px; line-height: 1.45; overflow: hidden auto; }
  .top { position: sticky; top: 0; z-index: 2; display: flex; align-items: center; gap: 8px; background: var(--bg-dark); padding: 12px; }
  [role="tablist"] { position: relative; flex: 1; display: grid; grid-template-columns: minmax(0, 0.8fr) minmax(0, 1fr); padding: 3px; border-radius: 13px; background: var(--bg); box-shadow: inset 0 0 0 1px var(--line); }
  [role="tab"] { position: relative; display: flex; align-items: center; justify-content: center; gap: 7px; white-space: nowrap; min-height: 38px; padding: 4px 8px; border: 0; border-radius: 10px; background: transparent; color: var(--muted); font-size: 13.5px; font-weight: 800; cursor: pointer; transition: color var(--t-1); }
  [role="tab"]:hover { color: var(--text-strong); }
  [role="tab"][aria-selected="true"] { background: var(--surface); color: var(--text-strong); }
  :global(.gliding) [role="tab"][aria-selected="true"] { background: transparent; }
  .glide { border-radius: 10px; background: var(--surface); box-shadow: var(--lift-1), var(--edge); }
  [role="tab"][data-count]::after { content: attr(data-count); min-width: 18px; padding: 0 5px; border-radius: 999px; background: var(--blue); color: var(--on-accent); font-size: 11px; font-weight: 900; line-height: 18px; font-variant-numeric: tabular-nums; }
  .close { flex: none; display: grid; place-items: center; width: 40px; height: 40px; padding: 0; border: 0; border-radius: 12px; background: transparent; color: var(--muted); cursor: pointer; transition: background-color var(--t-1), color var(--t-1); }
  .close svg { transition: transform var(--t-2) var(--ease-spring); }
  .close:hover { background: var(--neutral-wash); color: var(--text-strong); }
  .close:hover svg { transform: translateX(2px); }
  :is(button, section, summary):focus-visible { outline: 2px solid var(--text-strong); outline-offset: -2px; }
  section:not([hidden]) { display: flex; flex-direction: column; gap: 10px; padding: 4px 14px 24px; }
  /* Cada pestaña entra desde su lado. */
  #right-bot:not([hidden]) { --from: -14px; animation: tab-in var(--t-2) var(--ease-out) backwards; }
  #right-attention:not([hidden]) { --from: 14px; animation: tab-in var(--t-2) var(--ease-out) backwards; }
  @keyframes tab-in { from { opacity: 0; transform: translateX(var(--from)); } }

  h2, h3, p, dl, dd { margin: 0; overflow-wrap: anywhere; }
  h3 { margin-block-start: 14px; font-family: var(--sans); font-size: 13px; font-weight: 800; color: var(--soft); }
  .soft { color: var(--muted); }
  .hero { display: flex; flex-direction: column; align-items: center; margin: 0 -14px; padding: 18px 14px 8px; text-align: center; background: radial-gradient(closest-side at 50% 42%, color-mix(in srgb, var(--bot) 15%, transparent), transparent); }
  .hero h2 { font-size: 21px; font-weight: 900; line-height: 1.25; color: var(--text-strong); }
  .hero p { color: var(--muted); }

  dl, details, .delegations li, .blank { background: var(--surface); border-radius: var(--r-2); box-shadow: var(--lift-1), var(--edge); }
  dl { display: grid; padding: 4px 14px; }
  dl div { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 0 14px; padding: 9px 0; }
  dl div + div { border-block-start: 1px solid var(--line); }
  dt { color: var(--muted); }
  dd { color: var(--text-strong); font-weight: 700; text-align: end; }
  dd.none { color: var(--muted); font-weight: 600; }

  /* Botones del cuerpo del panel. */
  details button, .entry button, .delegations button, .blank button { min-height: 36px; border: 1px solid var(--line); border-radius: 10px; color: var(--text-strong); background: var(--bg-dark); padding: 4px 14px; font-size: 13.5px; font-weight: 800; cursor: pointer; transition: transform var(--t-2) var(--ease-spring), border-color var(--t-1); }
  :is(details, .entry, .delegations, .blank) button:hover:not(:disabled) { border-color: var(--control-line); }
  :is(details, .entry, .delegations, .blank) button:active:not(:disabled) { transform: scale(0.96); }
  button:disabled { opacity: 0.55; cursor: default; }

  .entry { display: flex; align-items: center; justify-content: space-between; gap: 10px; text-align: start; overflow-wrap: anywhere; }
  .entry div { min-width: 0; }
  details { padding: 0 14px; overflow-wrap: anywhere; }
  details[open] { padding-block-end: 14px; }
  details > :not(summary) { margin-block-end: 10px; }
  details > button:last-child { margin-block-end: 0; }
  summary { display: flex; align-items: center; justify-content: space-between; gap: 10px; min-height: 46px; padding: 8px 0; border-radius: 8px; color: var(--text-strong); font-weight: 700; list-style: none; cursor: pointer; }
  summary::-webkit-details-marker { display: none; }
  summary svg { flex: none; color: var(--muted); transition: transform var(--t-2) var(--ease-out); }
  summary:hover svg { color: var(--text-strong); }
  details[open] summary svg { transform: rotate(90deg); }
  .detail { white-space: pre-line; }
  .blank { display: grid; justify-items: start; gap: 4px; padding: 14px; }
  .blank p:first-child { color: var(--text-strong); font-weight: 700; }
  .blank button { margin-block-start: 8px; }
  .delegations { display: grid; gap: 8px; margin: 0; padding: 0; list-style: none; }
  .delegations li { display: grid; justify-items: start; gap: 10px; padding: 12px 14px; }

  .team { display: grid; gap: 2px; margin-inline: -8px; }
  .member { display: flex; align-items: center; gap: 12px; width: 100%; min-height: 48px; padding: 4px 8px; border: 0; border-radius: 12px; background: transparent; text-align: start; cursor: pointer; transition: background-color var(--t-1); }
  .member:hover { background: var(--neutral-wash); }
  .member-text { flex: 1; min-width: 0; line-height: 1.3; }
  .member-text strong { display: block; color: var(--text-strong); font-weight: 800; }
  .member-text .soft { display: block; font-size: 12.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .go { flex: none; color: var(--muted); opacity: 0; transform: translateX(-4px); transition: transform var(--t-2) var(--ease-out), opacity var(--t-1); }
  .member:is(:hover, :focus-visible) .go { opacity: 1; transform: none; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
