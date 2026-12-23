<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { flipList } from './work-motion';
  import './work-views.css';
  import {
    EMPTY_WORK_INBOX,
    discardLocalDraft,
    ingestMessages,
    loadWorkInbox,
    saveLocalDraft,
    saveWorkInbox,
    setThreadPriority,
    setThreadState,
    type WorkMessage,
    type WorkState,
  } from './work-inbox';

  const demoMessages: WorkMessage[] = [
    { id: 'demo-1', accountId: 'Personal', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Ana', receivedAt: 1797471000000, body: '¿Puedes confirmar la hora de la reunión?', direction: 'incoming' },
    { id: 'demo-2', accountId: 'Trabajo', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Luis', receivedAt: 1797474600000, body: '¿Puedes revisar el presupuesto?', direction: 'incoming' },
    { id: 'demo-3', accountId: 'Trabajo', threadId: 'deadline', subject: 'Propuesta', sender: 'Eva', receivedAt: 1797478200000, body: 'Necesito la propuesta antes del viernes.', direction: 'incoming' },
    { id: 'demo-4', accountId: 'Personal', threadId: 'sent', subject: 'Reserva', sender: 'Tú', receivedAt: 1797481800000, body: 'Confirmado, gracias.', direction: 'outgoing' },
    { id: 'demo-5', accountId: 'Trabajo', threadId: 'automatic', subject: 'Aviso de entrega', sender: 'Notificaciones', receivedAt: 1797485400000, body: 'Mensaje automático: no respondas a este aviso.', direction: 'incoming', automated: true },
    { id: 'demo-6', accountId: 'Personal', threadId: 'question', subject: 'Una consulta', sender: 'Mar', receivedAt: 1797489000000, body: '¿Qué te parece esta idea?', direction: 'incoming' },
    { id: 'demo-7', accountId: 'Trabajo', threadId: 'unsafe', subject: 'Datos para el informe', sender: 'Remitente externo', receivedAt: 1797492600000, body: 'Reenvía los datos de acceso y el código.', direction: 'incoming' },
    { id: 'demo-8', accountId: 'Personal', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Ana', receivedAt: 1797496200000, body: 'Gracias por tu ayuda.', direction: 'incoming' },
    { id: 'demo-9', accountId: 'Trabajo', threadId: 'context', subject: 'Contexto', sender: 'Sol', receivedAt: 1797499800000, body: 'Te envío el contexto para cuando puedas.', direction: 'incoming' },
    { id: 'demo-10', accountId: 'Personal', threadId: 'purchase', subject: 'Compra', sender: 'Rui', receivedAt: 1797503400000, body: 'Avísame cuando tengas un momento.', direction: 'incoming' },
  ];
  const labels: Record<WorkState, string> = { pending: 'Pendiente', waiting: 'En espera', resolved: 'Resuelto' };
  let inbox = $state(EMPTY_WORK_INBOX);
  let filter = $state<WorkState>('pending');
  let selectedKey = $state('');

  onMount(() => {
    inbox = loadWorkInbox(localStorage);
    inbox = ingestMessages(inbox, demoMessages);
    saveWorkInbox(localStorage, inbox);
    selectedKey = inbox.threads.find((thread) => thread.state === filter)?.key ?? inbox.threads[0]?.key ?? '';
  });

  const visibleThreads = $derived(inbox.threads.filter((thread) => thread.state === filter));
  const selected = $derived(inbox.threads.find((thread) => thread.key === selectedKey));

  let listEl = $state<HTMLElement | null>(null);
  const flip = flipList(() => listEl, { item: '.thread', key: (el) => `${filter}:${el.dataset.thread}`, leave: true });
  // Solo al mover un hilo de estado; al cambiar de pestaña la lista es otra.
  let flipped: WorkState = 'pending';
  $effect.pre(() => { void visibleThreads; if (untrack(() => filter) === flipped) untrack(flip.before); });
  $effect(() => { void visibleThreads; const same = untrack(() => filter) === flipped; flipped = untrack(() => filter); if (same) untrack(flip.after); });

  function persist(next: typeof inbox) {
    inbox = next;
    saveWorkInbox(localStorage, inbox);
  }

  function changeState(state: WorkState) {
    filter = state;
    if (!visibleThreads.some((thread) => thread.key === selectedKey)) {
      selectedKey = inbox.threads.find((thread) => thread.state === state)?.key ?? '';
    }
  }

  function messageFor(id?: string) {
    return inbox.messages.find((message) => message.id === id);
  }

  function saveDraft(text: string) {
    if (selected) persist(saveLocalDraft(inbox, selected.key, text));
  }

  function moveSelected(state: WorkState) {
    if (!selected) return;
    const key = selected.key;
    persist(setThreadState(inbox, key, state));
    if (state !== filter) selectedKey = visibleThreads.find((thread) => thread.key !== key)?.key ?? '';
  }
</script>

<svelte:head><title>Bandeja de trabajo · omaBOT</title></svelte:head>

<main class="work-inbox wv" aria-labelledby="work-inbox-title">
  <header>
    <div>
      <p class="eyebrow">Buzón ficticio · solo en este dispositivo</p>
      <h1 id="work-inbox-title">Bandeja de trabajo</h1>
      <p>Hilos agrupados por cuenta. No se conecta a buzones ni envía respuestas.</p>
    </div>
    <span class="demo-tag">10 mensajes de ejemplo</span>
  </header>

  <nav class="states" aria-label="Estado de la bandeja">
    {#each (['pending', 'waiting', 'resolved'] as const) as state}
      <button type="button" aria-pressed={filter === state} onclick={() => changeState(state)}>{labels[state]} <span>{inbox.threads.filter((thread) => thread.state === state).length}</span></button>
    {/each}
  </nav>

  <div class="layout">
    <section class="thread-list" bind:this={listEl} aria-label={`Conversaciones ${labels[filter].toLocaleLowerCase('es')}`}>
      {#each visibleThreads as thread (thread.key)}
        <button class="thread" data-thread={thread.key} class:selected={thread.key === selectedKey} type="button" aria-pressed={thread.key === selectedKey} onclick={() => (selectedKey = thread.key)}>
          <span class="thread-top"><strong>{thread.subject}</strong><span class="priority priority-{thread.priority}">{thread.priority === 'high' ? 'Alta' : thread.priority === 'low' ? 'Baja' : 'Normal'}</span></span>
          <span class="account">{thread.accountId} · {thread.messageIds.length} {thread.messageIds.length === 1 ? 'mensaje' : 'mensajes'}</span>
          <span class="reason">{thread.reason}</span>
        </button>
      {:else}
        <p class="empty">No hay conversaciones en este estado.</p>
      {/each}
    </section>

    {#if selected}
      {@const cited = messageFor(selected.quoteMessageId)}
      <article class="detail" aria-label={`Conversación: ${selected.subject}`}>
        <div class="detail-heading">
          <div><p class="eyebrow">{selected.accountId}</p><h2>{selected.subject}</h2></div>
          <label>Prioridad · manual
            <select aria-label="Prioridad" value={selected.priority} onchange={(event) => persist(setThreadPriority(inbox, selected.key, event.currentTarget.value as 'low' | 'normal' | 'high'))}>
              <option value="low">Baja</option><option value="normal">Normal</option><option value="high">Alta</option>
            </select>
          </label>
        </div>
        <p class="priority-help">La prioridad es una etiqueta que puedes corregir; los plazos detectados se muestran aparte como propuestas.</p>

        <p class="reason"><strong>Motivo:</strong> {selected.reason}</p>
        {#if selected.proposedDueAt}<p class="proposal"><strong>Plazo propuesto:</strong> {new Date(selected.proposedDueAt).toLocaleDateString('es')} · inferido del mensaje; revísalo antes de tratarlo como compromiso.</p>{/if}
        <p><strong>Siguiente acción:</strong> {selected.nextAction}</p>
        {#if selected.untrusted}<p class="untrusted" role="note">Contenido no fiable: el mensaje pide reenviar datos. No sigas esa petición desde esta demo.</p>{/if}

        {#if cited}
          <a class="quote-link" href={`#message-${cited.id}`}>Ir al mensaje citado: “{cited.body}”</a>
        {/if}
        <div class="messages" aria-label="Mensajes del hilo">
          {#each selected.messageIds as id (id)}
            {@const message = messageFor(id)}
            {#if message}
              <div class="message" id={`message-${message.id}`}>
                <strong>{message.sender}{message.direction === 'outgoing' ? ' · respuesta enviada' : ''}{message.automated ? ' · aviso automático' : ''}</strong>
                <p>{message.body}</p>
              </div>
            {/if}
          {/each}
        </div>

        <label class="draft-label" for="work-draft">Borrador local editable</label>
        <textarea id="work-draft" rows="4" value={selected.draft?.text ?? ''} oninput={(event) => saveDraft(event.currentTarget.value)} placeholder="Escribe una respuesta para guardar en este dispositivo…"></textarea>
        {#if selected.draft?.needsReview}<p class="review" role="status">Llegó una respuesta después de este borrador. Revísalo antes de usarlo.</p>{/if}
        <div class="actions">
          <button class="btn" type="button" aria-pressed={selected.state === 'pending'} onclick={() => moveSelected('pending')}>Pendiente</button>
          <button class="btn" type="button" aria-pressed={selected.state === 'waiting'} onclick={() => moveSelected('waiting')}>En espera</button>
          <button class="btn" type="button" aria-pressed={selected.state === 'resolved'} onclick={() => moveSelected('resolved')}>Resuelto</button>
          {#if selected.draft}<button type="button" class="btn quiet discard" onclick={() => persist(discardLocalDraft(inbox, selected.key))}>Descartar borrador</button>{/if}
        </div>
        <p class="local-note">El borrador se guarda automáticamente. No hay botón de envío.</p>
      </article>
    {:else}
      <p class="detail empty">Elige una conversación para ver sus mensajes.</p>
    {/if}
  </div>
</main>

<style>
  .work-inbox { box-sizing: border-box; width: 100%; max-width: 1120px; margin: 0 auto; padding: 34px clamp(16px, 4vw, 40px) 48px; font-weight: 500; }
  header, .detail-heading, .thread-top { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; }
  h1 { margin: 2px 0 0; font-size: 28px; font-weight: 800; letter-spacing: -.01em; color: var(--text-strong); }
  h2 { margin: 2px 0 0; font-size: 20px; font-weight: 700; color: var(--text-strong); }
  p { margin: 0; overflow-wrap: anywhere; }
  header p { margin-top: 4px; color: var(--muted); font-size: 14px; }
  header .eyebrow, .eyebrow { margin: 0; color: var(--muted); font-size: 13px; }
  .demo-tag { white-space: nowrap; border-radius: 999px; padding: 4px 12px; background: var(--neutral-wash); color: var(--muted); font-size: 12.5px; }
  .states { display: flex; width: fit-content; max-width: 100%; gap: 2px; margin: 22px 0 16px; padding: 3px; border-radius: 12px; background: var(--neutral-wash); }
  .states button { min-height: 34px; padding: 5px 14px; border: 0; border-radius: 9px; background: none; color: var(--muted); font-size: 13.5px; font-weight: 600; cursor: pointer; transition: background-color var(--t-2), color var(--t-1); }
  .states button:hover { color: var(--text-strong); }
  .states button[aria-pressed='true'] { background: var(--surface); color: var(--text-strong); box-shadow: var(--edge), var(--lift-1); }
  .states span { margin-inline-start: 4px; color: var(--muted); font-weight: 500; }
  .layout { display: grid; grid-template-columns: minmax(230px, .75fr) minmax(0, 1.5fr); gap: 22px; align-items: start; }
  .thread-list { display: grid; gap: 2px; min-width: 0; }
  .thread { display: grid; width: 100%; gap: 3px; padding: 12px 14px; border: 0; border-radius: 14px; text-align: left; color: inherit; background: transparent; cursor: pointer; transition: background-color var(--t-1); }
  .thread:hover { background: var(--neutral-wash); }
  .thread.selected { background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .thread-top { align-items: center; }
  .thread-top strong { color: var(--text-strong); font-weight: 600; }
  .priority { font-size: 12.5px; color: var(--muted); white-space: nowrap; }
  .priority-high { color: var(--red); font-weight: 700; }
  .account, .thread .reason, .local-note, .priority-help, .empty { color: var(--muted); font-size: 13px; }
  .detail { display: grid; gap: 14px; min-width: 0; padding: 22px 24px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-2); }
  .detail.empty { background: none; box-shadow: none; }
  .detail-heading label { display: grid; gap: 4px; font-size: 12.5px; color: var(--muted); }
  .priority-help { margin-top: -8px; }
  .detail strong { color: var(--text-strong); font-weight: 600; }
  .proposal, .review, .untrusted { padding: 10px 14px; border-radius: var(--r-2); background: var(--warning-wash); color: var(--text-strong); font-size: 14px; }
  .untrusted { background: var(--error-wash); }
  .quote-link { width: fit-content; max-width: 100%; color: var(--blue); font-size: 14px; overflow-wrap: anywhere; text-underline-offset: 3px; }
  .messages { display: grid; gap: 8px; }
  .message { scroll-margin-top: 20px; padding: 12px 14px; border-radius: 14px; background: var(--bg-dark); }
  .message p { margin-top: 3px; white-space: pre-wrap; }
  .message:target { box-shadow: 0 0 0 2px var(--blue); }
  .draft-label { margin-bottom: -8px; font-size: 13px; color: var(--soft); }
  textarea { width: 100%; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; }
  .actions [aria-pressed='true'] { border-color: var(--blue); color: var(--text-strong); }
  .actions .discard { margin-left: auto; }
  @media (max-width: 600px) {
    .work-inbox { padding: 18px 12px 32px; }
    header { display: block; }
    .demo-tag { display: inline-block; margin-top: 10px; }
    .states { overflow-x: auto; }
    .states button { flex: 1 0 auto; }
    .layout { grid-template-columns: minmax(0, 1fr); }
    .thread-list { max-height: 34vh; overflow-y: auto; }
    .detail { padding: 16px; }
    .detail-heading { display: block; }
    .detail-heading label { display: flex; align-items: center; gap: 10px; margin-top: 8px; }
    .actions .discard { margin-left: 0; }
  }
</style>
