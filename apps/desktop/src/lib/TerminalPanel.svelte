<script lang="ts">
  import { api } from './api';
  import { language, t } from './i18n';
  import { store } from './store.svelte';

  interface Props {
    target: { kind: 'task' | 'bot'; id: string };
    botId?: string | null;
  }
  let { target, botId }: Props = $props();
  let opening = $state(false);
  let error = $state('');

  async function takeControl() {
    if (!botId || opening || !store.connected) return;
    opening = true;
    error = '';
    try {
      await api.openTerminal(botId, undefined, target.kind === 'task' ? target.id : undefined);
    } catch (e) {
      error = String(e);
    } finally {
      opening = false;
    }
  }
</script>

<div class="terminal" role="region" aria-label={t('terminal.label', {}, $language)}>
  <div class="terminal-bar">
    <strong>{t('terminal.readOnly', {}, $language)}</strong>
    <button class="btn" disabled={!botId || !store.connected || opening} onclick={takeControl}>{t('terminal.takeControl', {}, $language)}</button>
  </div>
  <p>{t('terminal.help', {}, $language)}</p>
  {#if !botId}<p>{t('terminal.unassigned', {}, $language)}</p>{/if}
  {#if error}<p role="alert">{t('terminal.openError', { error }, $language)}</p>{/if}
  {#await import('./ActivityPanel.svelte') then { default: ActivityPanel }}
    <ActivityPanel {target} commandsOnly />
  {:catch}
    <p role="alert">{t('terminal.loadError', {}, $language)}</p>
  {/await}
</div>

<style>
  .terminal { display: flex; flex-direction: column; flex: 1; min-height: 0; gap: 8px; }
  .terminal-bar { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  strong { color: var(--soft); font-size: 13px; }
  p { color: var(--muted); margin: 0; font-size: 13px; }
  p[role='alert'] { color: var(--red); }
</style>
