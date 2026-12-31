<!-- Lo que la persona tiene que saber del guardado de un borrador. Lo grave queda fijo a la vista. -->
<script lang="ts">
  import { tick } from 'svelte';
  import type { DraftView } from './draft-keeper';
  import type { AsideRead } from './draft-storage';

  let { view, history = true, older, vanished = false, onmine, ontheirs, onsave, onleave, onresume, onnew, ondiscard }: {
    view: DraftView;
    /** Hay historial donde guardar lo que no se elija. */
    history?: boolean;
    /** Borradores de otras versiones de la página, guardados aparte; o el que se está viendo, si es uno de ellos. */
    older?: { page: number; open: boolean; drafts: { key: string; version?: number }[] };
    /** El borrador que se quería abrir ya no está. */
    vanished?: boolean;
    onmine?: () => void;
    ontheirs?: () => void;
    onsave?: () => void;
    /** Cerrar aunque quede algo sin guardar. */
    onleave?: () => void;
    onresume?: (key: string) => void;
    onnew?: () => void;
    ondiscard?: (key: string) => void;
  } = $props();
  let picked = $state('');
  const draft = $derived(older?.drafts.find(({ key }) => key === picked) ?? older?.drafts[0]);
  const which = $derived(draft?.version === undefined ? 'una versión anterior' : draft.version === older?.page ? 'esta misma versión' : `la versión ${draft.version}`);
  const option = (version: number | undefined, at: number) => {
    const twin = older?.drafts.slice(0, at).filter((item) => item.version === version).length ?? 0;
    return `${version === undefined ? 'Versión anterior' : `Versión ${version}`}${twin ? ` (otra copia, ${twin + 1})` : ''}`;
  };
  let sure = $state(false);

  // Lo que no se pudo leer y se apartó: copiarlo tal como está o descartarlo, con confirmación.
  let asideSure = $state('');
  let asideSaid = $state('');
  /** Sin portapapeles, se enseña para copiarlo a mano. */
  let asideShown = $state('');
  let asideBox = $state<HTMLElement>();
  let asideReadAttempt = $state(0);
  const asideRows = $derived.by(() => {
    void asideReadAttempt;
    return view.aside?.items.map((item) => ({ ...item, result: item.read() })) ?? [];
  });
  // Confirmar vale para lo que se estaba viendo: con otro borrador se empieza de nuevo.
  $effect(() => {
    void view.aside;
    asideSure = '';
    asideShown = '';
  });
  async function focusAsideAction(action: 'data-ask' | 'data-keep', id: string) {
    await tick();
    [...(asideBox?.querySelectorAll<HTMLElement>(`[${action}]`) ?? [])]
      .find((button) => button.getAttribute(action) === id)?.focus();
  }
  async function askAsideDiscard(id: string) {
    asideSure = id;
    asideSaid = '';
    asideShown = '';
    await focusAsideAction('data-keep', id);
  }
  async function cancelAsideDiscard(id: string) {
    asideSure = '';
    asideSaid = '';
    await focusAsideAction('data-ask', id);
  }
  function asidePreview(result: AsideRead): string {
    if (result.state === 'unavailable') return 'No se puede leer ahora';
    if (result.state === 'missing') return 'Ya no está disponible';
    return result.text === '' ? '(texto vacío)' : result.text.slice(0, 120);
  }
  function retryAside(item: { read: () => AsideRead }) {
    const result = item.read();
    asideSure = '';
    asideReadAttempt++;
    asideShown = '';
    asideSaid = result.state === 'ok'
      ? 'Ya se puede leer. Revísalo antes de copiarlo o descartarlo.'
      : result.state === 'missing'
        ? 'Este texto apartado no está disponible ahora. Puedes reintentar la lectura.'
        : 'No se pudo leer este texto apartado. Comprueba el almacenamiento e inténtalo de nuevo.';
  }
  async function copyAside(item: { read: () => AsideRead; result: AsideRead }) {
    asideSure = '';
    asideSaid = '';
    asideShown = '';
    const result = item.read();
    if (result.state === 'unavailable') {
      asideSaid = 'No se pudo leer este texto apartado. Comprueba el almacenamiento e inténtalo de nuevo.';
      asideReadAttempt++;
      return;
    }
    if (result.state === 'missing') {
      asideSaid = 'Este texto apartado ya no está disponible. Actualiza el aviso para comprobarlo.';
      asideReadAttempt++;
      return;
    }
    if (item.result.state !== 'ok' || item.result.huella !== result.huella) {
      asideSaid = 'Este texto cambió en otra ventana. Revisa el contenido actualizado antes de copiarlo o descartarlo.';
      asideReadAttempt++;
      return;
    }
    const text = item.result.text;
    try {
      await navigator.clipboard.writeText(text);
      asideSaid = 'Copiado.';
    } catch {
      asideSaid = 'No se pudo copiar. Selecciónalo aquí y pulsa Ctrl+C.';
      asideShown = text;
    }
  }
  async function discardAside() {
    const selected = asideSure;
    asideSure = '';
    asideShown = '';
    const shown = asideRows.find(({ id }) => id === selected);
    const current = shown?.read();
    if (shown?.result.state !== 'ok' || current?.state !== 'ok') {
      asideSaid = current?.state === 'unavailable'
        ? 'No se pudo comprobar el texto. Vuelve a leerlo antes de descartarlo.'
        : current?.state === 'missing'
          ? 'Este texto apartado ya no está disponible. Actualiza el aviso para comprobarlo.'
          : 'No se ha descartado: vuelve a leer el texto antes de confirmarlo.';
      asideReadAttempt++;
    } else if (shown.result.huella !== current.huella) {
      asideSaid = 'Este texto cambió en otra ventana. Revísalo antes de descartarlo.';
      asideReadAttempt++;
    } else {
      asideSaid = view.aside?.items.find(({ id }) => id === selected)?.discard()
        ? 'Descartado.' : 'No se ha descartado: ha cambiado o no se ha podido borrar. Míralo antes de repetirlo.';
    }
    await tick();
    asideBox?.focus();
  }
</script>

{#if view.state === 'conflict'}
  <div class="draft-notice bad older" role="alert">
    <p>{#if view.split}<strong>Hay dos copias distintas de este borrador.</strong> Una se escribió con otra versión de la aplicación.{:else}<strong>Este borrador ha cambiado en otra ventana.</strong>{/if}
      Lo que escribas aquí no se guarda hasta que elijas con cuál te quedas{history ? '; el otro queda en el historial' : '. El otro se pierde'}.</p>
    <button class="btn" type="button" onclick={ontheirs}>{view.split ? 'Usar la otra copia' : 'Usar el de la otra ventana'}</button>
    <button class="btn" type="button" onclick={onmine}>Quedarme con este</button>
  </div>
{:else if view.state === 'failed'}
  <p class="draft-notice bad" role="alert">
    <strong>Este borrador no se está guardando.</strong> No queda espacio en el almacenamiento de este equipo o no está
    disponible. Copia el texto o envíalo al chat antes de cerrar.
  </p>
{:else if view.state === 'partial'}
  <p class="draft-notice bad" role="alert">
    <strong>El texto está guardado, pero el historial no.</strong> No queda espacio en el almacenamiento de este equipo: las
    versiones nuevas se perderán al cerrar o al cambiar de borrador.
  </p>
{:else if view.gone}
  <div class="draft-notice bad older" role="alert">
    <p><strong>Este borrador se ha borrado desde otra ventana.</strong> Aquí sigue a la vista, pero ya no está guardado.</p>
    <button class="btn" type="button" onclick={onsave}>Volver a guardarlo</button>
  </div>
{:else if view.dropped}
  <p class="draft-notice" role="status">
    El almacenamiento de este equipo está casi lleno: para poder guardar {view.dropped === 1 ? 'se ha quitado 1 versión antigua' : `se han quitado ${view.dropped} versiones antiguas`} del historial.
  </p>
{/if}
{#if view.blocked}
  <div class="draft-notice bad older" role="alert">
    <p><strong>{view.blocked === 'close' ? 'No se ha cerrado' : 'No se ha cambiado de borrador'}: lo último que has escrito aquí no está guardado.</strong>
      {view.state === 'conflict' ? 'Elige antes con cuál de los dos te quedas.' : 'Haz sitio en este equipo, o copia el texto.'}
      {#if view.blocked === 'close'}Si cierras ahora, solo se conserva mientras la aplicación siga abierta.{/if}</p>
    {#if view.blocked === 'close'}<button class="btn" type="button" onclick={onleave}>Cerrar igualmente</button>{/if}
  </div>
{/if}
{#if view.damaged}
  <p class="draft-notice" role="status">
    Había algo guardado de este borrador que no se puede leer. No se borra: al escribir se aparta en el almacenamiento de este equipo.
  </p>
{/if}

{#if view.aside || asideSaid === 'Descartado.'}
  <div class="draft-notice older" role="group" aria-label="Texto apartado" tabindex="-1" bind:this={asideBox}>
    {#if view.aside}
      <p><strong>Hay algo de este borrador que no se pudo leer y está apartado.</strong>
        Puedes copiar cada texto tal como se guardó o descartarlo por separado. Lo que ves aquí no cambia.</p>
      {#each asideRows as item (item.id)}
        {@const preview = asidePreview(item.result)}
        <div class="aside-item" data-aside-row={item.id} aria-label={`Texto apartado: ${preview}`}>
          {#if asideSure === item.id && item.result.state === 'ok'}
            <span>¿Descartar «{preview}»? Se borra de este equipo y no se puede recuperar.</span>
            <details open>
              <summary>Texto completo que vas a descartar</summary>
              <pre>{item.result.text}</pre>
            </details>
            <button class="btn" type="button" data-keep={item.id} onclick={() => void cancelAsideDiscard(item.id)}>Conservar</button>
            <button class="btn danger" type="button" onclick={() => void discardAside()}>Sí, descartar</button>
          {:else}
            <span class="aside-preview">{preview}</span>
            {#if item.result.state === 'ok'}
              <details open={asideSure === item.id}>
                <summary>Ver texto completo</summary>
                <pre>{item.result.text}</pre>
              </details>
            {/if}
            {#if item.result.state === 'ok'}
              <button class="btn" type="button" onclick={() => void copyAside(item)}>Copiar el texto</button>
              <button class="btn" type="button" data-ask={item.id} onclick={() => void askAsideDiscard(item.id)}>Descartar</button>
            {:else}
              <button class="btn" type="button" onclick={() => retryAside(item)}>Reintentar lectura</button>
            {/if}
          {/if}
        </div>
      {/each}
    {/if}
    <span role="status">{asideSaid}</span>
    {#if asideShown}<textarea class="aside-text" readonly rows="4" aria-label="Texto apartado" onfocus={(event) => event.currentTarget.select()}>{asideShown}</textarea>{/if}
  </div>
{/if}
{#if view.synced && view.state !== 'conflict'}
  <p class="draft-notice" role="status">Se ha puesto al día con lo que has guardado en otra ventana.</p>
{/if}
{#if vanished}
  <p class="draft-notice" role="status">Ese borrador ya no está: se ha borrado desde otra ventana.</p>
{/if}
{#if older && draft}
  <div class="draft-notice older" role="region" aria-label="Borrador de otra versión">
    {#if older.open}
      <p>Estás con tu borrador sobre {which}. La página va por la versión {older.page}.</p>
      <button class="btn" type="button" onclick={onnew}>Ver la versión nueva</button>
    {:else}
      <p><strong>{older.drafts.length > 1 ? `Tienes ${older.drafts.length} borradores más de esta página.` : `Tienes un borrador sobre ${which}.`}</strong>
        La página va por la versión {older.page}, que es la que ves ahora.</p>
      {#if older.drafts.length > 1}
        <select aria-label="Borrador que quieres abrir o descartar" value={draft.key} onchange={(event) => { picked = event.currentTarget.value; sure = false; }}>
          {#each older.drafts as item, at (item.key)}<option value={item.key}>{option(item.version, at)}</option>{/each}
        </select>
      {/if}
      <button class="btn primary" type="button" onclick={() => { sure = false; onresume?.(draft.key); }}>Seguir con mi borrador</button>
      <button class="btn" type="button" onclick={onnew}>Ver la versión nueva</button>
      {#if sure}
        <button class="btn danger" type="button" onclick={() => { sure = false; ondiscard?.(draft.key); }}>Sí, descartarlo del todo</button>
      {:else}
        <button class="btn" type="button" onclick={() => (sure = true)}>Descartar mi borrador</button>
      {/if}
    {/if}
  </div>
{/if}

<style>
  .draft-notice { margin: 0; padding: 10px 14px; border-radius: 12px; background: var(--warning-wash); color: var(--text-strong); font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .draft-notice.bad { position: sticky; top: 0; z-index: 6; background: var(--error-bg); color: var(--error-text); }
  .older { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
  .older > span:empty { display: none; }
  .aside-text { flex: 1 1 100%; box-sizing: border-box; min-width: 0; padding: 8px 10px; border: 1px solid var(--control-line); border-radius: var(--r-2); background: var(--bg-dark); color: var(--text); font: 13px/1.5 var(--mono); }
  .aside-item { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; width: 100%; }
  .aside-preview { flex: 1 1 100%; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.5 var(--mono); }
  .aside-item details { flex: 1 1 100%; min-width: 0; }
  .aside-item details pre { max-height: 240px; overflow: auto; margin: 4px 0; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.5 var(--mono); }
  .older p { flex: 1 1 260px; margin: 0; }
</style>
