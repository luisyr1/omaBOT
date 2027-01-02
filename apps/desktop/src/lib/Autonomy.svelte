<!--
  Modo Autónomo de un bot (#1765): en la ficha, qué es, encenderlo y apagarlo; en el chat (`strip`), una
  franja mientras está encendido, para que se note y se pueda apagar de un toque. Encender abre la
  ventana de contraseña del sistema. Si este omaBOT no lo ofrece, no se pinta nada. El estado es el
  mismo para todas las vistas (`autonomy.svelte.ts`).
-->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { HOURS, untilLabel } from './autonomy';
  import { change, disconnected, knownOf, look } from './autonomy.svelte';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';

  let { botId, botName, able = true, asks = false, strip = false, changes }: {
    botId: string;
    botName: string;
    /** Es un bot programador con Claude Code. */
    able?: boolean;
    /** Está en «Preguntar». */
    asks?: boolean;
    strip?: boolean;
    /** Al cambiar, se vuelve a mirar: tocar los permisos lo apaga. */
    changes?: unknown;
  } = $props();

  let now = $state(Date.now());
  let said = $state<HTMLElement>();
  let stripButton = $state<HTMLElement>();

  $effect(() => {
    const id = botId;
    if (!store.connected) { untrack(disconnected); return; }
    const refresh = () => { now = Date.now(); void look(id); };
    untrack(refresh);
    // Caduca solo y lo pueden apagar desde otro sitio.
    const timer = setInterval(refresh, 30_000);
    const off = store.onTimeline((entry) => {
      if (entry.bot_id === id && entry.kind === 'error' && entry.message.startsWith('Modo Autónomo')) refresh();
    });
    window.addEventListener('focus', refresh);
    return () => { clearInterval(timer); off(); window.removeEventListener('focus', refresh); };
  });
  $effect(() => { void changes; untrack(() => void look(botId)); });

  const known = $derived(knownOf(botId));
  const on = $derived(known.seen?.state === 'on' && known.seen.until_ms > now ? known.seen : null);
  /** No se puede descartar que esté encendido: se dice también en el chat. Con un «apagado» de antes, solo
      si hay conexión: sin ella no se puede apagar y la aplicación ya avisa del corte. */
  const doubt = $derived(known.asked && !known.sure && (!known.seen || (known.seen.state === 'off' && store.connected)));
  const strips = $derived(!!on || doubt);
  /** «Encender» solo si se sabe que está apagado; ante la duda, «Apagar». */
  const offers = $derived(known.sure && !on);
  const until = $derived(on ? untilLabel(on.until_ms, now) : '');
  const label = $derived(!known.sure ? 'Sin confirmar' : on ? `Encendido ${until}` : 'Apagado');
  /** Lo que se anuncia: siempre en el mismo sitio, para que un lector de pantalla lo diga. */
  const news = $derived(
    known.doing === 'on' ? 'Esperando tu contraseña. Escríbela en la ventana que abre tu sistema.'
      : known.doing === 'off' ? `Apagando el modo Autónomo de ${botName}.`
        : !known.sure ? (on ? `No se sabe si ${botName} sigue en modo Autónomo. Estaba encendido ${until}.` : `No se sabe si ${botName} está en modo Autónomo.`)
          : on ? `Modo Autónomo de ${botName} encendido ${until}.` : `Modo Autónomo de ${botName} apagado.`,
  );
  const idle = $derived(!known.doing && store.connected);

  function press(next: boolean) {
    if (idle) void change(botId, next);
  }

  // La franja se va con su botón: si el foco sigue ahí justo antes, pasa a lo que dice qué ha ocurrido.
  $effect.pre(() => {
    if (strips) return;
    untrack(() => {
      if (stripButton && document.activeElement === stripButton) void tick().then(() => said?.focus());
    });
  });
</script>

{#if strip}
  <p class="sr-only" role="status" tabindex="-1" bind:this={said}>{known.asked && known.seen?.state !== 'missing' ? news : ''}</p>
  {#if strips}
    <div class="strip">
      <span aria-hidden="true">
        {#if known.sure}<strong>Autónomo {until}.</strong> {botName} puede trabajar en la carpeta de su tarea sin pedirte cada permiso.
        {:else if on}<strong>Sin confirmar.</strong> {botName} estaba en modo Autónomo {until} y no se sabe si sigue.
        {:else}<strong>Sin confirmar.</strong> No se sabe si {botName} está en modo Autónomo.{/if}
      </span>
      <button type="button" class="btn" bind:this={stripButton} aria-disabled={!idle} onclick={() => press(false)}>{known.doing === 'off' ? 'Apagando…' : 'Apagar'}<span class="sr-only"> el modo Autónomo de {botName}</span></button>
      {#if known.problem}<span role="alert">{known.problem}</span>{/if}
    </div>
  {/if}
{:else if known.asked && known.seen?.state !== 'missing'}
  <section class="card" data-autonomy>
    <SectionHead title="Modo Autónomo"><span class="pill" class:on>{label}</span></SectionHead>
    <p class="hint">
      Mientras está encendido, {botName} puede ejecutar órdenes en la carpeta de su tarea sin pedirte permiso cada vez.
      Las que hace así van encerradas: sin internet y sin tus otros archivos.
    </p>
    <ul class="hint">
      <li>Solo cuando le escribes tú y tiene una tarea abierta. Si lee algo de fuera, como una web, vuelve a preguntarte.</li>
      <li>Te pregunta antes de publicar cada entrega. También si va a borrar archivos, tocar sus instrucciones o hacer algo que omaBOT no entiende. Lo que permitas en una tarjeta se hace sin encierro.</li>
      <li>Antes hace falta una copia de la carpeta a la que volver. Si no se puede guardar, te pregunta como siempre.</li>
      <li>Se apaga solo a las {HOURS} horas, al reiniciar el ordenador, al pararlo o al cambiar sus permisos.</li>
    </ul>
    {#if offers && !able}
      <p class="hint">De momento solo funciona con bots programadores que usan Claude Code.</p>
    {:else if offers && asks}
      <p class="hint">Este bot está en «Preguntar». Ponlo arriba en «Automático» para poder encenderlo.</p>
    {:else}
      <!-- Un solo botón que cambia de texto: así no se pierde el foco. -->
      <button type="button" class="btn" class:primary={offers} aria-disabled={!idle} onclick={() => press(offers)}>
        {known.doing === 'on' ? 'Esperando tu contraseña…' : known.doing === 'off' ? 'Apagando…' : offers ? `Encender ${HOURS} horas` : 'Apagar ahora'}
      </button>
    {/if}
    <p class="hint" role="status">{offers && !known.doing && able && !asks ? 'Al encenderlo, tu sistema te pedirá la contraseña del ordenador.' : news}</p>
    {#if known.problem}<p role="alert">{known.problem}</p>{/if}
  </section>
{/if}

<style>
  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.6rem 1rem;
    overflow-wrap: anywhere;
    border-bottom: 1px solid var(--line);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  ul { display: grid; gap: 0.35rem; margin: 0.5rem 0 0.9rem; padding-left: 1.2rem; }
  .pill.on { font-weight: 600; }
  .btn[aria-disabled='true'] { opacity: 0.6; cursor: default; }
</style>
