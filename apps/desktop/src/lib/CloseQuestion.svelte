<!--
  Al cerrar la ventana de escritorio con un borrador que no se ha podido guardar (#1573) o con una revisión de
  contactos sin exportar (#916): pregunta dentro de la aplicación. También al salir de la ficha de un bot con cambios
  sin guardar, o al cerrar la ventana con ella (#1668). Sin nada pendiente, o en la versión web, no hace nada.
-->
<script lang="ts">
  import { flushSync, onMount, tick, untrack } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { closeGuard } from './close-guard';
  import { draftPlace, hasPending, pendingDrafts, savePending, watchPending } from './draft-keeper';
  import { pendingContacts, watchContacts } from './contacts-session';
  import { language, t } from './i18n';
  import { store } from './store.svelte';
  import type { ViewHold } from './store.svelte';
  import { isTauri } from './transport';

  /** Ficha de un bot con cambios: la que se deja al ir a otra pantalla o al cerrar la ventana. */
  let leaving = $state<HTMLDialogElement>();
  let bot = $state('');
  const title = $derived(bot ? t('bot.unsaved.title', { bot }, $language) : t('bot.uncreated.title', {}, $language));
  $effect(() => {
    if (store.pendingView && store.hold) {
      bot = store.hold.name;
      if (!leaving?.open) leaving?.showModal();
    } else leaving?.close();
  });
  function leaveBot(act?: (hold: ViewHold) => void) {
    const { hold, pendingView: next } = store;
    if (hold?.inFlight) return;
    store.pendingView = null;
    if (!hold || !next) return;
    if (act) { act(hold); return; }
    store.hold = null;
    store.view = next;
  }

  let dialog = $state<HTMLDialogElement>();
  /** Cuántos borradores hay en juego; cero, sin pregunta a la vista. */
  let count = $state(0);
  /** Revisiones de contactos con correcciones sin exportar. */
  let contacts = $state(0);
  /** Su chat sigue ahí: se puede volver a ella. Si no, se exporta desde el aviso (`ContactsLeft`). */
  const reachable = () => pendingContacts().find((id) => store.channels.some((channel) => channel.id === id));
  /** Ficha de un bot sin guardar al cerrar la ventana. */
  let closingBot = $state(false);
  let status = $state('');
  /** Sin portapapeles, el texto se enseña para copiarlo a mano. */
  let shown = $state('');
  let guard: ReturnType<typeof closeGuard> | undefined;

  function ask(): boolean {
    flushSync(() => { contacts = pendingContacts().length; bot = store.hold?.name ?? ''; closingBot = !!store.hold; count = pendingDrafts().length || (contacts || store.hold ? 0 : 1); if (!dialog?.open) status = shown = ''; });
    if (!dialog) return false;
    if (!dialog.open) dialog.showModal();
    // Una pregunta que no se ve dejaría la ventana atrapada.
    return dialog.open && dialog.getBoundingClientRect().height > 0;
  }

  onMount(() => {
    if (!isTauri()) return;
    const mine = closeGuard({
      window: getCurrentWindow, pending: () => hasPending() || pendingContacts().length > 0 || !!store.hold, save: savePending, ask,
      stuck: () => { status = 'No se ha podido cerrar desde aquí. Vuelve a cerrar la ventana y se cerrará.'; },
    });
    guard = mine;
    // Sin esto, el efecto del editor que avisa pasaría a depender de cada letra del borrador.
    const stop = watchPending(() => untrack(mine.update));
    const stopContacts = watchContacts(() => untrack(mine.update));
    const stopBot = $effect.root(() => { $effect(() => { void store.hold; untrack(mine.update); }); });
    return () => { stop(); stopContacts(); stopBot(); mine.stop(); };
  });

  async function back() {
    const onlyBot = !count && !contacts;
    dialog?.close();
    if (onlyBot) return;
    const [draft] = pendingDrafts();
    const place = draft && !draft.open ? draftPlace(draft.key) : undefined;
    await tick();
    if (place) await store.openDraft(place.channelId, place.pageId);
    if (draft) return;
    const channel = reachable();
    if (!channel) document.querySelector<HTMLElement>('.contacts-left [data-export]')?.focus();
    if (channel && !(store.view.kind === 'chat' && store.pagesChannel === channel && store.channel?.id === channel)) await store.openDraft(channel, undefined, 'contacts');
  }
  async function copy() {
    const text = pendingDrafts().map((draft) => draft.text()).join('\n\n');
    try {
      await navigator.clipboard.writeText(text);
      status = 'Texto copiado.';
      shown = '';
    } catch {
      status = 'No se pudo copiar. Selecciónalo aquí y pulsa Ctrl+C.';
      shown = text;
    }
  }
</script>

<dialog class="closing" bind:this={dialog} aria-labelledby="closing-title" aria-describedby="closing-text" onclose={() => { count = contacts = 0; closingBot = false; }}>
  {#if count || contacts || closingBot}
  <h2 id="closing-title">{!count && !contacts ? title : !count ? 'Hay una revisión de contactos sin exportar' : count > 1 ? `Hay ${count} borradores sin guardar` : 'Hay un borrador sin guardar'}</h2>
  <p id="closing-text">{count ? 'No se ha podido guardar en este equipo. Si cierras ahora, se pierde lo último que has escrito.' : ''}
    {contacts ? 'Tus correcciones de contactos no se guardan en ningún sitio: si cierras ahora, se pierden.' : ''}
    {closingBot ? (bot ? t('bot.unsaved.closing', { bot }, $language) : t('bot.uncreated.closing', {}, $language)) : ''}</p>
  <p class="status" role="status">{status}</p>
  {#if shown}<textarea readonly rows="5" aria-label="Texto sin guardar" onfocus={(event) => event.currentTarget.select()}>{shown}</textarea>{/if}
  <div class="choices">
    <button class="btn primary" type="button" onclick={() => void back()}>{!count && !contacts ? t('bot.unsaved.stay', {}, $language) : count ? 'Volver al borrador' : reachable() ? 'Volver a la revisión' : 'Volver para exportarla'}</button>
    {#if count}<button class="btn" type="button" onclick={() => void copy()}>Copiar el texto</button>{/if}
    <button class="btn danger" type="button" onclick={() => void guard?.leave()}>Cerrar igualmente</button>
  </div>
  {/if}
</dialog>

<dialog class="closing" bind:this={leaving} aria-labelledby="leaving-title" aria-describedby="leaving-text" onclose={() => (store.pendingView = null)}>
  <h2 id="leaving-title">{title}</h2>
  <p id="leaving-text">{t(bot ? 'bot.unsaved.detail' : 'bot.uncreated.detail', {}, $language)}</p>
  <div class="choices">
    {#if bot}
      <button class="btn primary" type="button" disabled={!store.hold?.canSave}
        onclick={() => { const next = store.pendingView; if (next) leaveBot((hold) => hold.save(next)); }}>{t('bot.unsaved.save', {}, $language)}</button>
    {/if}
    <button class="btn" class:primary={!bot} type="button" onclick={() => (store.pendingView = null)}>{t('bot.unsaved.stay', {}, $language)}</button>
    <button class="btn danger" type="button" disabled={store.hold?.inFlight} onclick={() => leaveBot()}>{t(bot ? 'bot.unsaved.leave' : 'bot.uncreated.leave', {}, $language)}</button>
  </div>
</dialog>

<style>
  .closing {
    width: min(460px, calc(100vw - 32px));
    box-sizing: border-box;
    padding: 22px 24px;
    border: 1px solid var(--line);
    border-radius: var(--r-4);
    background: var(--surface-2);
    box-shadow: var(--lift-3);
    color: var(--text);
  }
  .closing::backdrop { background: rgb(0 0 0 / 0.5); }
  h2 { margin: 0 0 8px; color: var(--text-strong); font-size: 20px; }
  p { margin: 0; font-size: 15px; line-height: 1.5; }
  .status { margin-top: 8px; color: var(--text-strong); font-size: 14px; }
  .status:empty { display: none; }
  textarea {
    width: 100%;
    box-sizing: border-box;
    margin-top: 8px;
    padding: 8px 10px;
    border: 1px solid var(--control-line);
    border-radius: var(--r-2);
    background: var(--bg-dark);
    color: var(--text);
    font: 13px/1.5 var(--mono);
  }
  .choices { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 18px; }
</style>
