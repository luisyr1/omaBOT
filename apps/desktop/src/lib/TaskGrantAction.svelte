<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import {
    answerTaskGrantAfterRevalidation,
    finishTaskGrantBusyToken,
    supportsTaskGrants,
    TaskGrantOfferRequests,
    taskGrantActionDisabled,
    taskGrantClickContextMatches,
    taskGrantExpiryNotice,
    taskGrantOfferAvailable,
    taskGrantOfferMatches,
  } from './task-grant';
  import type { TaskGrantOffer } from './types';

  let {
    questionId,
    answer,
    channelId,
    botName,
  }: { questionId: string; answer: string; channelId: string | null; botName?: string } = $props();
  const requests = new TaskGrantOfferRequests();
  let lifecycleToken = $state(0);
  let offer = $state<TaskGrantOffer | null>(null);
  let busyToken = $state<number | null>(null);
  let busy = $derived(busyToken === lifecycleToken);
  let message = $state('');
  let lifecycleChannelId: string | null = null;

  $effect(() => {
    const id = questionId;
    const channel = channelId;
    lifecycleChannelId = store.channel?.id ?? null;
    const enabled = store.connected && supportsTaskGrants(store.connection.capabilities);
    const token = requests.start(id);
    lifecycleToken = token;
    busyToken = null;
    offer = null;
    message = '';
    if (!enabled) return () => requests.invalidate();

    let active = true;
    void api.getTaskGrantOffer(id).then((result) => {
      if (active) {
        offer = requests.resolve(token, id, result);
      }
    }).catch(() => {
      if (active) offer = requests.resolve(token, id, null);
    });
    return () => {
      active = false;
      requests.invalidate();
    };
  });

  function isCurrent(
    token: number,
    id: string,
    channel: string | null,
    connection: typeof store.connection,
  ): boolean {
    const question = store.questions.find((entry) => entry.id === id && entry.state === 'pending');
    const questionChannelId = question?.channel_id ?? store.botById(question?.bot_id ?? '')?.channel_id ?? channel;
    const questionPending = !!question && questionChannelId === channel;
    return requests.isCurrent(token, id) && channel === channelId &&
      lifecycleChannelId === (store.channel?.id ?? null) &&
      taskGrantClickContextMatches(
        { questionId: id, channelId: channel, connection },
        { questionId, channelId: channelId, connection: store.connection, questionPending },
      ) && store.connected && supportsTaskGrants(store.connection.capabilities);
  }

  async function allowForTask() {
    const shown = offer;
    const id = questionId;
    const channel = channelId;
    const token = lifecycleToken;
    const connection = store.connection;
    const text = answer.trim();
    if (busy || !shown || !text || !isCurrent(token, id, channel, connection)) return;
    busyToken = token;
    message = '';
    try {
      const result = await answerTaskGrantAfterRevalidation({
        revalidate: () => api.getTaskGrantOffer(id),
        matches: (current) => taskGrantOfferMatches(shown, current),
        isCurrent: () => isCurrent(token, id, channel, connection),
        answer: () => api.answerQuestionForTask(id, text),
      });
      if (result === 'stale') return;
      if (result === 'unavailable') {
        offer = null;
        message = 'La oferta ya no está disponible. La pregunta sigue pendiente.';
        return;
      }
      if (!isCurrent(token, id, channel, connection)) return;
      store.questions = store.questions.filter((q) => q.id !== id);
      void store.loadAttention();
    } catch {
      if (!isCurrent(token, id, channel, connection)) return;
      const currentQuestions = await api.listQuestions().catch(() => null);
      if (!isCurrent(token, id, channel, connection)) return;
      if (currentQuestions) store.questions = currentQuestions;
      offer = null;
      message = currentQuestions?.some((q) => q.id === id)
        ? 'No se pudo permitir para esta tarea. La pregunta sigue pendiente.'
        : 'No se pudo permitir para esta tarea. No envié otra respuesta; comprueba el estado de la pregunta.';
    } finally {
      busyToken = finishTaskGrantBusyToken(busyToken, token);
    }
  }
</script>

{#if taskGrantOfferAvailable(offer)}
  <div class="task-grant">
    <p id={`task-grant-details-${questionId}`}>
      La oferta permite <strong>{offer.approval.action}</strong>; alcance: {offer.approval.scope || 'no indicado'}.
      Solo vale para {botName ?? 'este bot'} y la tarea {store.taskById(offer.task_id)?.title ?? offer.task_id} mientras esta pregunta siga pendiente en su turno.
      {taskGrantExpiryNotice()}
      «Para esta sesión» es más amplio: vale aunque el bot cambie de tarea, hasta reiniciar omaBOT.
    </p>
    <button
      class="btn"
      type="button"
      aria-describedby={`task-grant-details-${questionId}`}
      disabled={taskGrantActionDisabled(store.connected, busy)}
      onclick={allowForTask}
    >
      {busy ? 'Comprobando oferta…' : 'Permitir para esta tarea'}
    </button>
  </div>
{/if}
{#if message}
  <p class="task-grant-message" role="status" aria-live="polite">{message}</p>
{/if}

<style>
  .task-grant { display: grid; flex-basis: 100%; gap: 10px; justify-items: start; padding: 12px 14px; border-radius: var(--r-2); background: var(--bg-dark); }
  .task-grant button { min-height: 40px; }
  .task-grant p, .task-grant-message { margin: 0; font-size: 13px; line-height: 1.5; color: var(--soft); }
  .task-grant-message { color: var(--red); }
</style>
