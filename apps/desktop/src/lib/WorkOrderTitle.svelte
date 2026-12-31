<!--
  Título de la tarea de un encargo de la bandeja (#1777). El mensaje que recibe el bot lleva solo el
  identificador, para no meter en él texto ajeno. Esto se pinta fuera del mensaje y no se puede
  seleccionar: copiarlo, citarlo o responderle nunca lleva el título de vuelta al bot.
-->
<script lang="ts">
  import { api } from './api';
  import { language, t } from './i18n';
  import { store } from './store.svelte';

  let { botId, itemId }: { botId: string; itemId: string } = $props();
  let title = $state('');
  $effect(() => {
    if (!store.connected) return;
    const [bot, item] = [botId, itemId];
    let current = true;
    // Sin la bandeja o sin la tarea, basta el identificador que ya se lee en el mensaje.
    api.getPublishedWork(bot).then((inbox) => {
      const found = inbox?.items.find((entry) => entry.id === item)?.title;
      if (current && found) title = found;
    }).catch(() => {});
    return () => { current = false; };
  });
</script>

{#if title}<p class="order-title">{t('workInbox.orderTitle', { title }, $language)}</p>{/if}

<style>
  .order-title { align-self: flex-end; max-width: 80%; margin: 0 4px 4px; color: var(--muted); font-size: 13px; text-align: end; overflow-wrap: anywhere; user-select: none; -webkit-user-select: none; }
</style>
