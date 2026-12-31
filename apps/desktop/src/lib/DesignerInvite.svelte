<!--
  «Diséñalo con …» en «Nuevo agente» (#1771): lleva al chat del agente que diseña agentes. Si no está en el
  equipo, o está sin permiso para proponer, se dice qué va a poder hacer y se espera a que la persona lo
  confirme. Nada se envía: el chat se abre con la primera frase escrita.
-->
<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './api';
  import { allowDesign, canDesign, designerBot, designNote, designerSpec, designerTemplate, firstWords, managesTeam } from './bot-design';
  import { decisionGuard } from './decision-guard';
  import { lookFor, nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import { normalizeShape } from './mascot';
  import { store } from './store.svelte';
  import { mergeCreatedBot } from './team-guide';
  import { templates } from './templates.svelte';
  import type { Bot } from './types';

  let { phrase }: { phrase: string } = $props();

  const template = $derived(designerTemplate(templates.list));
  const bot = $derived(designerBot(store.bots));
  const name = $derived(bot ? nameOf(bot) : template?.name ?? '');
  const look = $derived(bot ? lookFor(bot) : template && { ...normalizeShape(template.mascot), color: template.mascot.color });
  let asking = $state(false);
  let busy = $state(false);
  let error = $state('');
  let trigger = $state<HTMLButtonElement>();
  let confirm = $state<HTMLButtonElement>();

  async function start() {
    if (busy) return;
    if (bot && canDesign(bot)) return void (await enter(() => bot));
    asking = true;
    await tick();
    confirm?.focus();
  }

  async function back() {
    asking = false;
    error = '';
    await tick();
    trigger?.focus();
  }

  /** Lo confirmado: añadirlo, o dejar que proponga. */
  async function ready(): Promise<Bot> {
    // Se mira lo que hay ahora: tras un corte puede estar ya en el equipo aunque aquí no se vea.
    const told = managesTeam(bot);
    const bots = await api.listBots();
    const found = designerBot(bots);
    if (found) store.bots = mergeCreatedBot(store.bots, found, 'reply');
    if (found && canDesign(found)) return found;
    if (found && managesTeam(found) !== told) throw 'ha cambiado lo que puede hacer. Léelo y confírmalo otra vez.';
    if (found) return store.saveAgent(found.id, allowDesign(found), found);
    if (!template) throw 'omaBOT no tiene su plantilla.';
    return store.saveAgent(null, designerSpec(template, bots));
  }

  async function enter(get: () => Bot | Promise<Bot>) {
    if (busy) return;
    busy = true;
    error = '';
    // El segundo golpe de un doble Intro caería en el cuadro de escribir y enviaría la frase.
    decisionGuard.decidedByKey();
    try {
      const target = await get();
      const chat = target.is_front ? store.channels.find((channel) => channel.name === 'general')?.id : target.channel_id;
      // Antes de abrirlo: el cuadro de escribir recoge el borrador al aparecer. Lo que hubiera escrito se queda.
      const written = !!chat && !store.draftOf(chat)?.text.trim();
      if (chat && written) store.setDraft(chat, firstWords(phrase));
      if (!await store.openBot(target)) {
        if (chat && written) store.setDraft(chat, '');
        error = `No se pudo abrir el chat de ${nameOf(target)}. Vuelve a intentarlo.`;
        return;
      }
      await tick();
      const box = document.querySelector<HTMLTextAreaElement>('#msg');
      box?.focus();
      box?.setSelectionRange(box.value.length, box.value.length);
    } catch (err) {
      error = `No ha salido: ${err}`;
    } finally {
      busy = false;
    }
  }
</script>

{#if look && name}
  <section class="invite" aria-label={`Diseñarlo con ${name}`}>
    <span class="pet" aria-hidden="true"><Mascot {...look} state={busy ? 'thinking' : asking ? 'listening' : 'idle'} size={64} pad={4} /></span>
    <div class="words">
      {#if asking}
        <strong>{bot ? `¿Dejas que ${name} te proponga agentes?` : `¿Añado a ${name} a tu equipo?`}</strong>
        <p>{designNote(bot)}</p>
      {:else}
        <strong>¿Prefieres que te pregunten?</strong>
        <p>{name} te hace unas preguntas, una cada vez, y te prepara la ficha para que la revises.</p>
      {/if}
      {#if error}<p class="warn" role="alert">{error}</p>{/if}
    </div>
    <div class="acts">
      {#if asking}
        <button type="button" class="btn quiet" disabled={busy} onclick={back}>Ahora no</button>
        <button type="button" class="btn primary" bind:this={confirm} aria-disabled={busy || !store.connected} aria-busy={busy}
          onkeydown={(event) => { if (event.repeat) event.preventDefault(); }}
          onclick={() => { if (store.connected) void enter(ready); }}>{bot ? 'Permitir y abrir su chat' : 'Añadir y abrir su chat'}</button>
      {:else}
        <button type="button" class="btn" bind:this={trigger} disabled={!store.connected} onclick={start}>Diséñalo con {name}</button>
      {/if}
    </div>
  </section>
{/if}

<style>
  .invite { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 10px 16px; margin-top: 10px; padding: 12px 18px 12px 12px; border-radius: var(--r-3); background: var(--surface); }
  .words { display: grid; gap: 2px; min-width: 0; }
  strong { color: var(--text-strong); font-size: 15.5px; overflow-wrap: anywhere; }
  p { margin: 0; color: var(--muted); font-size: 13.5px; line-height: 1.5; overflow-wrap: anywhere; }
  .warn { color: var(--yellow); }
  .acts { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
  @media (max-width: 720px) {
    .invite { grid-template-columns: auto minmax(0, 1fr); padding-inline-end: 12px; }
    .acts { grid-column: 1 / -1; }
  }
</style>
