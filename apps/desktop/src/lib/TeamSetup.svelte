<script module lang="ts">
  import { store } from './store.svelte';
  import { botAvailability, type Availability } from './team-status';

  // La lista anterior sigue visible durante la recarga. stateOf daría «idle» si falta el bot.
  export function teamAvailability(id: string): Availability {
    if (!store.connected) return botAvailability(false, 'sleeping');
    if (store.teamLoad === 'ready' && store.states[id]) {
      return botAvailability(true, store.states[id]);
    }
    return {
      label: 'Estado sin confirmar',
      next: store.teamLoad === 'loading' ? 'Esperando los datos del equipo.' : 'No se pudo confirmar su estado.',
      tone: 'unknown',
    };
  }
</script>

<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import AgentEditor from './AgentEditor.svelte';
  import { seatTeam } from './handoff';
  import Mascot from './Mascot.svelte';
  import { lookFor } from './look';
  import { normalizeShape } from './mascot';
  import type { ConfirmedBot } from './team-guide';
  import { api, onDaemonEvent } from './api';
  import { FIRST_TEAM_TEMPLATE_IDS, OPTIONAL_TEAM_TEMPLATE_IDS, applyBotEvent, canApplyBotSnapshot, canLeaveTeamSetup, effectiveBotEngine, findCreatedBot, firstTeamTemplates, mergeCreatedBot, optionalTeamTemplates, overlayConfirmedBots, proposedTeammate, reconcileConfirmedBots, teamMatches } from './team-guide';
  import { botPermissions, inheritedPermissions } from './team-status';
  import type { Bot, BotSpec, BotTemplate, PermissionMode, PermissionModeStatus } from './types';

  let { onExit, onBack, onForge, fromSettings = false }: {
    onExit: () => void; onBack?: () => void; onForge?: () => void;
    /** Abierta desde Ajustes → Bots y permisos, no desde la bienvenida. */
    fromSettings?: boolean;
  } = $props();
  const frontName = $derived(store.front?.name ?? 'tu asistente');
  let catalog = $state<BotTemplate[]>([]);
  let editing = $state<BotTemplate>();
  let daemonDefaultEngine = $state('');
  let mode = $state<PermissionMode>('auto');
  let ready = $state(false);
  let busy = $state(false);
  let notice = $state('');
  let successNotice = $state('');
  let confirmedBots = $state<ConfirmedBot[]>([]);
  const created = $derived(confirmedBots.map(({ bot }) => bot.id));
  let successBotId = $state<string>();
  let heading = $state<HTMLHeadingElement>();
  /** Bloque «Siguiente paso» junto al último alta confirmada y su botón para ir al chat. */
  let nextAction = $state<HTMLDivElement>();
  let nextButton = $state<HTMLButtonElement>();
  /** Un alta recién confirmada lleva el foco a «Continuar al chat» en cuanto se puede pulsar. */
  let focusNextAction = $state(false);
  /** Control con el foco al pedir el alta: si sigue ahí (o se perdió), se puede mover el foco. */
  let focusOrigin: Element | null | undefined;
  /** «Continuar al chat» del pie, que sustituye al de la ficha sin conexión o sin datos confirmados. */
  let footerExit = $state<HTMLButtonElement>();
  /** La salida al chat tenía el foco cuando se sustituyó por la otra: se le pasa al sustituto. */
  let exitFocusPending = $state(false);
  let active = true;
  let refreshGeneration = 0;
  let permissionGeneration = 0;
  let refreshQueued = $state(false);
  let interruptedTemplate: BotTemplate | undefined;
  let previousConnected = store.connected;
  let connectionGeneration = 0;
  let botListRevision = 0;
  // El evento de alta puede resolver pendingAddition antes de que llegue el acuse.
  let changesDuringCreate: Map<string, Bot | null> | undefined;
  let pendingAddition: { entryId: string; spec: BotSpec; beforeIds: ReadonlySet<string> } | undefined;
  // Lista propia de la guía: parte de sus lecturas estables y sigue los eventos. `store.bots` no
  // vale: la recarga global al reconectar asigna la lista que leyó al empezar y repondría una
  // baja, desharía un cambio de IA u ocultaría un alta llegados mientras tanto (#780).
  let teamBots = $state<Bot[]>([...store.bots]);
  const visibleBots = $derived(overlayConfirmedBots(teamBots, confirmedBots.map(({ bot }) => bot)));
  const engine = $derived(effectiveBotEngine(
    visibleBots.find((bot) => bot.is_front)?.engine || 'default', daemonDefaultEngine,
  ));
  /** Permisos efectivos de cada bot existente: `null` si no se pudieron leer. */
  let botModes = $state<Record<string, PermissionModeStatus | null>>({});
  const requestedModes = new Set<string>();

  // Lee el modo efectivo de cada bot que aparece en una tarjeta (también el principal, si
  // coincide por nombre o plantilla); una excepción propia no se confunde con lo que heredan
  // las propuestas nuevas.
  $effect(() => {
    const connected = store.connected;
    if (connected !== previousConnected) {
      previousConnected = connected;
      connectionGeneration += 1;
      if (connected) {
        void refresh();
      } else {
        permissionGeneration += 1;
        ready = false;
      }
    }
  });

  $effect(() => {
    if (!ready || !store.connected) return;
    const shown = catalog.flatMap((entry) => teamMatches(entry, visibleBots).map(({ bot }) => bot));
    const generation = permissionGeneration;
    for (const bot of shown) {
      if (requestedModes.has(bot.id)) continue;
      requestedModes.add(bot.id);
      void api.permissionMode(bot.id)
        .then((status) => {
          if (active && store.connected && generation === permissionGeneration) botModes = { ...botModes, [bot.id]: status };
        })
        .catch(() => {
          if (active && store.connected && generation === permissionGeneration) botModes = { ...botModes, [bot.id]: null };
        });
    }
  });
  const allowedTemplateIds: readonly string[] = [...FIRST_TEAM_TEMPLATE_IDS, ...OPTIONAL_TEAM_TEMPLATE_IDS];
  const groups = $derived([
    { title: 'Propuestas para empezar', entries: firstTeamTemplates(catalog) },
    { title: 'Programación (opcional)', entries: optionalTeamTemplates(catalog) },
  ].filter((group) => group.entries.length));
  /** Primera ficha que muestra el alta recién confirmada: allí va la acción principal. */
  const successEntryId = $derived(successBotId === undefined ? undefined : groups.flatMap((group) => group.entries)
    .find((entry) => teamMatches(entry, visibleBots).some(({ bot }) => bot.id === successBotId))?.id);
  // La salida se queda junto a la ficha también sin conexión o sin datos confirmados: si cambiara al
  // pie, la vista saltaría al cortarse la conexión (#128). Solo espera a `busy`, como la del pie.
  const nextActionInCard = $derived(!!successEntryId);
  /** Las propuestas necesitan conexión y datos confirmados; salir al chat, no. */
  const proposalsLocked = $derived(busy || !ready || !store.connected);
  const canAddMore = $derived(groups.some((group) => group.entries.some((entry) => !teamMatches(entry, visibleBots).length)));

  function describeCapabilities(capabilities: readonly string[] = []) {
    const descriptions: string[] = [];
    if (capabilities.includes('memory')) descriptions.push('recordar información útil entre conversaciones');
    if (capabilities.includes('dev')) descriptions.push('trabajar en el código y proponer cambios para revisión');
    if (capabilities.includes('coordination')) descriptions.push('repartir y seguir el trabajo del equipo');
    if (capabilities.includes('review')) descriptions.push('publicar revisiones de cambios propuestos');
    return descriptions.join(', ');
  }

  function engineLabel(id: string) {
    return store.engines?.engines.find((entry) => entry.id === id)?.display_name ?? 'No disponible en el catálogo';
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    void onDaemonEvent((event) => {
      if (event.type === 'bot_created' || event.type === 'bot_updated' || event.type === 'bot_deleted') {
        teamBots = applyBotEvent(teamBots, event);
      }
      if (event.type === 'bot_created') {
        botListRevision += 1;
        if (active) applyPendingRecovery([event.bot]);
      } else if (event.type === 'bot_updated') {
        changesDuringCreate?.set(event.bot.id, event.bot);
        botListRevision += 1;
        if (confirmedBots.some(({ bot }) => bot.id === event.bot.id)) {
          confirmedBots = confirmedBots.map((entry) => entry.bot.id === event.bot.id
            ? { bot: event.bot, revision: botListRevision } : entry);
        }
      } else if (event.type === 'bot_deleted') {
        changesDuringCreate?.set(event.bot_id, null);
        botListRevision += 1;
        confirmedBots = confirmedBots.filter(({ bot }) => bot.id !== event.bot_id);
        if (successBotId === event.bot_id) clearSuccessNotice();
      }
    }).then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    });
    void tick().then(() => { if (active) heading?.focus(); });
    void refresh();
    return () => {
      active = false;
      unlisten?.();
    };
  });

  async function refresh() {
    if (!active || !store.connected) return;
    if (busy) {
      refreshQueued = true;
      return;
    }
    busy = true;
    ready = false;
    requestedModes.clear();
    permissionGeneration += 1;
    const generation = ++refreshGeneration;
    const connectionAtStart = connectionGeneration;
    botModes = {};
    try {
      const snapshot = await Promise.all([api.listTemplates(), api.status(), api.permissionMode()]);
      if (!active || generation !== refreshGeneration || connectionAtStart !== connectionGeneration) return;
      const bots = await readBotsSafely();
      if (!active || generation !== refreshGeneration) return;
      if (!bots) {
        notice = 'La lista del equipo cambió mientras se comprobaba. Vuelve a comprobarlo.';
        return;
      }
      if (connectionAtStart !== connectionGeneration) return;
      catalog = snapshot[0].templates.filter(({ id }) => allowedTemplateIds.includes(id));
      daemonDefaultEngine = snapshot[1].default_engine;
      mode = snapshot[2].global;
      ready = true;
      if (!applyPendingRecovery(bots)) notice = pendingAddition
        ? 'No se pudo confirmar el alta. Revisa las fichas antes de volver a intentarlo.' : successNotice;
      if (interruptedTemplate) {
        const { id, name } = interruptedTemplate;
        interruptedTemplate = undefined;
        const selected = catalog.find(entry => entry.id === id);
        if (selected) {
          notice = teamMatches(selected, bots).length
            ? `${selected.name} ya aparece en tu equipo. Revisa su ficha.`
            : `Se interrumpió la comprobación. Revisa la propuesta y pulsa «Añadir ${selected.name} al equipo».`;
        } else {
          notice = `La plantilla de ${name} ya no está disponible. Revisa las propuestas restantes o vuelve a comprobar el equipo.`;
          void tick().then(() => {
            if (!active || busy || !store.connected || document.activeElement !== document.body) return;
            const proposal = heading?.closest('main')?.querySelector<HTMLButtonElement>('fieldset .primary:enabled');
            (proposal ?? heading)?.focus();
          });
        }
      }
    } catch {
      if (active && generation === refreshGeneration) {
        notice = 'No se pudo comprobar el equipo. Vuelve a comprobarlo o continúa al chat.';
      }
    } finally {
      finishBusy();
    }
  }

  async function readBotsSafely(): Promise<Bot[] | undefined> {
    for (let attempt = 0; attempt < 3; attempt += 1) {
      if (!active) return undefined;
      const current = store.bots;
      const currentConnection = connectionGeneration;
      const currentRevision = botListRevision;
      const snapshot = await api.listBots();
      if (!active) return undefined;
      if (!canApplyBotSnapshot(current, store.bots, currentConnection, connectionGeneration, active)
        || currentRevision !== botListRevision) continue;
      store.bots = snapshot;
      teamBots = snapshot;
      const reconciliation = reconcileConfirmedBots(snapshot, confirmedBots, currentRevision);
      confirmedBots = reconciliation.confirmed;
      if (successBotId && reconciliation.removedIds.includes(successBotId)) clearSuccessNotice();
      return visibleBots;
    }
    return undefined;
  }

  function applyPendingRecovery(bots: readonly Bot[]) {
    if (!pendingAddition) return false;
    const recovered = findCreatedBot(pendingAddition.beforeIds, bots, pendingAddition.spec);
    if (!recovered) return false;
    rememberConfirmedBot(recovered);
    // Durante createBot el evento confirma la ficha, pero el acuse aún puede llegar.
    if (!changesDuringCreate) showLostReply(pendingAddition.spec.name);
    pendingAddition = undefined;
    return true;
  }

  function showLostReply(name: string) {
    successNotice = `La respuesta se perdió, pero ${name} ya está en tu equipo. Puedes continuar al chat.`;
    notice = successNotice;
  }

  function rememberConfirmedBot(bot: Bot) {
    const firstConfirmation = !created.includes(bot.id);
    botListRevision += 1;
    confirmedBots = [...confirmedBots.filter(({ bot: current }) => current.id !== bot.id), { bot, revision: botListRevision }];
    if (firstConfirmation) void readInitialState(bot.id);
    if (successBotId !== bot.id) focusNextAction = true;
    successBotId = bot.id;
  }

  // Tras el alta, el botón que lo pulsó desaparece y el foco se perdería; el siguiente paso
  // puede quedar por debajo de la pantalla (#760). Se muestra entero y se enfoca sin desplazar más,
  // salvo que la persona ya haya llevado el foco a otro control mientras llegaba el acuse.
  $effect(() => {
    if (!focusNextAction || !nextAction || !nextButton || busy || !ready || !store.connected) return;
    focusNextAction = false;
    const origin = focusOrigin;
    focusOrigin = undefined;
    const current = document.activeElement;
    if (current && current !== document.body && current.isConnected && current !== origin) return;
    nextAction.scrollIntoView({ block: 'nearest' });
    const options: FocusOptions & { focusVisible?: boolean } = { preventScroll: true, focusVisible: true };
    nextButton.focus(options);
  });

  // La salida al chat cambia de nodo entre la ficha y el pie si el alta deja de mostrarse (una baja,
  // por ejemplo). Antes de quitar el nodo se anota si tenía el foco (o si ya lo había perdido al
  // deshabilitarse); así no queda en `body` y se puede seguir con Intro.
  let exitInCard: boolean | undefined;
  $effect.pre(() => {
    const inCard = nextActionInCard;
    const previous = exitInCard;
    exitInCard = inCard;
    if (previous === undefined || inCard === previous) return;
    untrack(() => {
      const leaving = inCard ? footerExit : nextButton;
      const current = document.activeElement;
      exitFocusPending = !!leaving && (current === leaving || (exitFocusPending && (!current || current === document.body)));
    });
  });

  // Al reconectar, la comprobación deshabilita un momento la salida y el navegador le quita el foco:
  // se anota antes de aplicar el cambio para devolvérselo al terminar.
  $effect.pre(() => {
    if (!busy) return;
    untrack(() => {
      if (nextButton && document.activeElement === nextButton) exitFocusPending = true;
    });
  });

  // Cortar o recuperar la conexión cambia textos de las fichas (permisos, disponibilidad) que pueden
  // quedar por encima de la salida. Si estaba a la vista, se compensa el desplazamiento antes de
  // pintar, como el anclaje del navegador, para que no se mueva bajo el puntero ni el foco (#128).
  $effect(() => {
    const button = nextButton;
    const group = button?.closest('fieldset');
    if (!button || !group || typeof ResizeObserver === 'undefined') return;
    const scroller = scrollParent(button);
    // El documento avisa de su desplazamiento en `window`, no en su elemento raíz.
    const scrollEvents = scroller === document.scrollingElement ? window : scroller;
    // `top`: posición en la vista que se conserva; `at`: posición dentro del contenido desplazable.
    const place = () => {
      const top = button.getBoundingClientRect().top;
      return { top, at: top + scroller.scrollTop };
    };
    let { top, at } = place();
    const remember = () => ({ top, at } = place());
    // Un desplazamiento de la persona no mueve el botón dentro del contenido. Si se movió, el
    // navegador ha recortado el desplazamiento al encoger la página: lo corrige el observador.
    const onScroll = () => {
      const now = place();
      if (Math.abs(now.at - at) < 1) top = now.top;
      at = now.at;
    };
    const observer = new ResizeObserver(() => {
      const visible = top >= 0 && top < innerHeight;
      const delta = button.getBoundingClientRect().top - top;
      if (visible && Math.abs(delta) >= 1) scroller.scrollBy({ top: delta, behavior: 'instant' });
      remember();
    });
    observer.observe(group);
    scrollEvents.addEventListener('scroll', onScroll, { passive: true });
    addEventListener('resize', remember);
    return () => {
      observer.disconnect();
      scrollEvents.removeEventListener('scroll', onScroll);
      removeEventListener('resize', remember);
    };
  });

  function scrollParent(node: Element): Element {
    for (let element = node.parentElement; element; element = element.parentElement) {
      const { overflowY } = getComputedStyle(element);
      if ((overflowY === 'auto' || overflowY === 'scroll') && element.scrollHeight > element.clientHeight) return element;
    }
    return document.scrollingElement ?? document.documentElement;
  }

  // El sustituto recibe el foco cuando se puede pulsar, salvo que la persona lo haya llevado a otro sitio.
  $effect(() => {
    if (!exitFocusPending) return;
    const target = nextActionInCard ? nextButton : footerExit;
    const current = document.activeElement;
    if (current && current !== document.body && current !== target) {
      exitFocusPending = false;
      return;
    }
    if (!target || !canLeaveTeamSetup(busy)) return;
    exitFocusPending = false;
    const options: FocusOptions & { focusVisible?: boolean } = { focusVisible: true };
    if (current !== target) target.focus(options);
  });

  async function readInitialState(id: string) {
    if (!store.connected || store.teamLoad !== 'ready' || store.states[id]) return;
    const generation = connectionGeneration;
    const states = store.states;
    try {
      const entries = await api.botStates();
      // Una reconexión, otra lista o un evento de estado tienen prioridad sobre esta lectura.
      if (!active || !store.connected || generation !== connectionGeneration || store.teamLoad !== 'ready'
        || states !== store.states || states[id] || !created.includes(id)) return;
      const entry = entries.find(entry => entry.bot_id === id);
      if (entry) states[id] = entry.state;
    } catch {
      // El alta sigue confirmada aunque falte el estado.
    }
  }

  function clearSuccessNotice() {
    const previousNotice = successNotice;
    successNotice = '';
    successBotId = undefined;
    if (notice === previousNotice) notice = '';
  }

  function finishBusy() {
    if (!active) return;
    busy = false;
    const shouldRefresh = refreshQueued;
    refreshQueued = false;
    if (shouldRefresh && store.connected) void refresh();
  }

  function openEditor(entry: BotTemplate) {
    if (!ready || busy || !store.connected || teamMatches(entry, visibleBots).length) return;
    editing = entry;
  }

  async function addSuggested(entry: BotTemplate) {
    if (busy || !ready || !store.connected || teamMatches(entry, visibleBots).length) return;
    busy = true;
    focusOrigin = document.activeElement;
    notice = '';
    clearSuccessNotice();
    interruptedTemplate = undefined;
    const connectionAtStart = connectionGeneration;
    const spec = proposedTeammate(entry, engine);
    try {
      let before: Bot[];
      try {
        const snapshot = await readBotsSafely();
        if (!store.connected || connectionAtStart !== connectionGeneration) {
          interruptedTemplate = entry;
          return;
        }
        if (!snapshot) {
          if (active) notice = 'La lista del equipo cambió durante la comprobación. Vuelve a intentarlo.';
          return;
        }
        before = snapshot;
      } catch {
        if (!store.connected || connectionAtStart !== connectionGeneration) interruptedTemplate = entry;
        if (active) notice = 'No se pudo comprobar el equipo. Vuelve a comprobar antes de añadir.';
        return;
      }
      if (!active) return;
      const existing = teamMatches(entry, before);
      if (existing.length) {
        if (pendingAddition?.entryId === entry.id && applyPendingRecovery(before)) return;
        notice = `${entry.name} ya aparece en tu equipo. Revisa las fichas antes de volver a intentarlo.`;
        return;
      }

      if (spec.engine !== engine) {
        notice = `La IA de ${frontName} ha cambiado. Revisa la IA sugerida antes de añadir a ${entry.name}.`;
        return;
      }

      const beforeIds = new Set(before.map(({ id }) => id));
      pendingAddition = { entryId: entry.id, spec, beforeIds };
      changesDuringCreate = new Map();
      let bot: Bot;
      try {
        bot = await api.createBot(spec);
      } catch {
        let latest = visibleBots;
        try { latest = await readBotsSafely() ?? visibleBots; } catch { /* El evento del daemon aún puede estar en la lista compartida. */ }
        if (!active) return;
        if (pendingAddition ? applyPendingRecovery(latest) : successBotId) {
          showLostReply(entry.name);
        } else {
          notice = 'No se pudo añadir al equipo. Vuelve a comprobar; si aparece una ficha coincidente, revísala antes de reintentar.';
        }
        return;
      }
      if (!active) return;
      pendingAddition = undefined;
      const change = changesDuringCreate.get(bot.id);
      if (change === null) return;
      if (change) bot = change;
      store.bots = mergeCreatedBot(store.bots, bot, 'reply');
      teamBots = mergeCreatedBot(teamBots, bot, 'reply');
      rememberConfirmedBot(bot);
      successNotice = `${entry.name} ya forma parte del equipo. Puedes cambiar su nombre, motor y permisos después.`;
      notice = successNotice;
    } finally {
      changesDuringCreate = undefined;
      finishBusy();
    }
  }

  /** La mesa: desde la bienvenida, sus personajes viajan hasta el chat al salir. */
  let table = $state<HTMLElement>();
  function leave() {
    if (!fromSettings) seatTeam(table);
    onExit();
  }

  async function returnToTeam() {
    editing = undefined;
    // El editor puede guardar sin que llegue bot_created. Recupera la lista estable del daemon.
    if (store.connected) void refresh();
    await tick();
    heading?.focus();
  }
</script>

{#if editing}
  <main class="page">
    <AgentEditor botId={null} initialTemplate={editing} initialEngine={engine} onReturn={returnToTeam} />
  </main>
{:else}
<main class="page" aria-labelledby="team-guide-title">
  <div class="page-inner">
    <header class="intro">
      <p class="muted">{fromSettings ? 'Ajustes · Bots y permisos' : 'Primer arranque · Opcional'}</p>
      <h1 id="team-guide-title" tabindex="-1" bind:this={heading}>Prepara tu equipo</h1>
      <p>Empieza con una propuesta preparada. Añádela con un clic; después puedes cambiarla en cualquier momento.</p>
      <p class="muted">Puedes ir directamente al chat sin configurar un repositorio ni un servicio de proyectos. Si quieres trabajar con ficheros locales, personaliza una propuesta y escribe una carpeta existente en «Directorio de trabajo».</p>
    </header>
    <!-- La mesa: quién está ya en el equipo. Decorativa, las fichas y los avisos lo dicen con texto. -->
    <div class="table" aria-hidden="true" bind:this={table}>
      {#each visibleBots.slice(0, 7) as bot (bot.id)}
        <span class="seat" class:new={created.includes(bot.id)}>
          <Mascot {...lookFor(bot)} state={bot.id === successBotId ? 'celebrating' : teamAvailability(bot.id).tone === 'unknown' ? 'sleeping' : store.stateOf(bot.id)} size={56} pad={4} />
          <span class="seat-name">{bot.name}</span>
        </span>
      {/each}
      {#if visibleBots.length > 7}<span class="more">+{visibleBots.length - 7}</span>
      {:else if canAddMore && visibleBots.length < 5}<span class="seat empty"><span class="hole"></span><span class="seat-name">Libre</span></span>{/if}
    </div>
    <!-- Con la salida en una ficha, el grupo solo se bloquea durante una comprobación: sin conexión
         la salida sigue operable y cada propuesta se deshabilita por su cuenta. -->
    <fieldset disabled={busy || (proposalsLocked && !nextActionInCard)}>
      <!-- La leyenda nombra el grupo para el lector de pantalla; el encabezado visible es el de cada grupo. -->
      <legend class="sr-only">Elige una propuesta</legend>
      {#each groups as group (group.title)}
        <h2>{group.title}</h2>
        <div class="people">
        {#each group.entries as entry (entry.id)}
          {@const existing = teamMatches(entry, visibleBots)}
          {@const abilities = describeCapabilities(entry.capabilities)}
          {@const mate = existing[0]?.bot}
          <div class="card" class:joined={!!mate} style:--c={mate ? lookFor(mate).color : entry.mascot?.color}>
            <div class="who">
              <span class="portrait" aria-hidden="true">
                {#if mate}<Mascot {...lookFor(mate)} state={mate.id === successBotId ? 'celebrating' : 'idle'} size={84} pad={8} />
                {:else}<Mascot {...normalizeShape(entry.mascot ?? {})} color={entry.mascot?.color} state="idle" seed={entry.id.length * 701} size={84} pad={8} />{/if}
              </span>
              <div>
                <h3>{entry.name}</h3>
                <p>{entry.blurb}</p>
              </div>
            </div>
            {#if !existing.length}
              <!-- Solo para una alta nueva: lo que heredaría. Un bot existente muestra su modo efectivo. -->
              {#if abilities}<p class="can">Puede {abilities}.</p>{/if}
              <p class="meta">IA sugerida: {engineLabel(engine)}</p>
              <p class="permissions" data-proposal={entry.id}>{store.connected && ready ? inheritedPermissions(mode) : 'Permisos sin confirmar.'}</p>
            {/if}
            {#each existing as { bot, sameTemplate, sameName } (bot.id)}
              {@const justCreated = created.includes(bot.id)}
              {@const availability = teamAvailability(bot.id)}
              <p class="member"><strong>{bot.name}</strong> · {justCreated ? 'Ya está en tu equipo' : `Ya existe (${sameTemplate ? 'misma plantilla' : 'mismo nombre, otra plantilla'}${sameTemplate && !sameName ? ', otro nombre' : ''})`}</p>
              <p class="availability" data-tone={availability.tone}><strong>{availability.label}</strong> · {availability.next}</p>
              <p class="meta">IA actual: {engineLabel(effectiveBotEngine(bot.engine, daemonDefaultEngine))}</p>
              <p class="permissions" data-bot={bot.id}>
                {(store.connected && ready) || botModes[bot.id] === null ? botPermissions(botModes[bot.id]) : 'Permisos sin confirmar.'}
              </p>
              {#if describeCapabilities(bot.capabilities)}<p class="can">Capacidades: puede {describeCapabilities(bot.capabilities)}.</p>{/if}
              {#if nextActionInCard && bot.id === successBotId && entry.id === successEntryId}
                <div class="next-action" bind:this={nextAction}>
                  <p id="team-next-step" class="next-step"><strong>Siguiente paso:</strong> pulsa «Continuar al chat» y pide un encargo a {frontName}; lo repartirá entre el equipo.</p>
                  <button type="button" class="btn primary" bind:this={nextButton} aria-describedby="team-next-hint"
                    disabled={!canLeaveTeamSetup(busy)} onclick={leave}>Continuar al chat</button>
                  <p id="team-next-hint" class="muted">Abre el chat con {frontName}.{canAddMore ? ' Si quieres, antes puedes añadir otros bots de las propuestas.' : ''}</p>
                </div>
              {/if}
            {:else}
              <div class="choose">
                <button type="button" class="btn primary" disabled={proposalsLocked} onclick={() => void addSuggested(entry)}>
                  Añadir {entry.name} al equipo
                </button>
                <button type="button" class="btn change" aria-label="Cambiar la propuesta de {entry.name}" disabled={proposalsLocked} onclick={() => openEditor(entry)}>Cambiar la propuesta</button>
              </div>
            {/each}
          </div>
        {/each}
        </div>
      {/each}
    </fieldset>
    {#if !store.connected}
      <p role="status">Sin conexión. Volveremos a comprobar el equipo al reconectar.</p>
    {:else if busy && (!ready || refreshQueued)}
      <p role="status">Cargando las plantillas y comprobando el equipo…</p>
    {:else if ready && !groups.length}
      <p role="status">No hay plantillas de equipo disponibles. Pulsa «Volver a comprobar» o «Continuar al chat».</p>
    {:else if notice}
      <p role="status">{notice}</p>
    {/if}
    {#if created.length}
      <p>El equipo queda guardado al momento y seguirá aquí si cierras omaBOT.</p>
      {#if !nextActionInCard}
        <p class="next-step"><strong>Siguiente paso:</strong> pulsa «Continuar al chat» y pide un encargo a {frontName}; lo repartirá entre el equipo.</p>
      {/if}
    {/if}
    <footer>
      {#if onBack}<button type="button" class="btn" disabled={!canLeaveTeamSetup(busy)} onclick={onBack}>{fromSettings ? 'Volver a Ajustes' : 'Atrás'}</button>{/if}
      {#if onForge}<button type="button" class="btn" disabled={!canLeaveTeamSetup(busy)} onclick={onForge}>Conectar un servicio de proyectos (opcional)</button>{/if}
      <!-- Con un alta recién confirmada y operable, la acción principal está junto a su ficha: aquí no se repite. -->
      {#if !nextActionInCard}<button type="button" class="btn" bind:this={footerExit} disabled={!canLeaveTeamSetup(busy)} onclick={leave}>Continuar al chat</button>{/if}
      <button type="button" class="btn" disabled={busy || !store.connected} onclick={refresh}>Volver a comprobar</button>
    </footer>
  </div>
</main>
{/if}

<style>
  .page > :global(form.page), .page > :global(div.page) { overflow: visible; }
  .page-inner { max-width: 980px; }
  .page-inner p { margin: 0; line-height: 1.5; }
  .muted { color: var(--muted); }
  .intro { display: grid; gap: 8px; max-width: 720px; }
  .intro .muted { font-size: 14px; }
  .table { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 6px 18px; min-height: 96px; padding: 8px 4px 0; border-bottom: 3px solid var(--surface); }
  .seat { display: grid; justify-items: center; gap: 2px; width: 84px; padding-bottom: 10px; }
  /* Quien se incorpora cae en su sitio con un rebote corto. */
  .seat.new { animation: sit var(--t-4) var(--ease-spring) backwards; }
  .seat-name { max-width: 100%; overflow: hidden; color: var(--soft); font-size: 13px; text-overflow: ellipsis; white-space: nowrap; }
  .hole { width: 40px; height: 40px; margin: 12px; border: 2px dashed var(--line); border-radius: 50%; }
  .empty .seat-name { color: var(--muted); }
  .more { align-self: center; color: var(--muted); }
  @keyframes sit { from { opacity: 0; transform: translateY(-34px) scale(0.8, 1.1); } }
  fieldset { display: grid; gap: 14px; min-width: 0; margin: 0; padding: 0; border: 0; }
  fieldset h2 { margin: 12px 0 0; color: var(--text-strong); font-size: 18px; }
  .people { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr)); gap: 16px; min-width: 0; }
  .card {
    display: flex; flex-direction: column; gap: 10px; min-width: 0; padding: 16px 18px 18px; border-color: transparent;
    overflow-wrap: anywhere; box-shadow: var(--lift-1), var(--edge); transition: border-color var(--t-1), box-shadow var(--t-2);
  }
  .card:not(.joined):hover { border-color: var(--control-line); box-shadow: var(--lift-2), var(--edge); }
  .card.joined { border-color: color-mix(in srgb, var(--green) 40%, transparent); }
  .who { display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: 8px; }
  .who h3 { margin: 0 0 4px; color: var(--text-strong); font-size: 20px; }
  .who p { color: var(--soft); }
  .portrait { margin: -4px 0 -4px -8px; border-radius: 50%; background: radial-gradient(closest-side, color-mix(in srgb, var(--c, var(--blue)) 18%, transparent), transparent); }
  .portrait > :global(*) { transition: transform var(--t-2) var(--ease-spring); }
  .card:not(.joined):hover .portrait > :global(*) { transform: translateY(-3px); }
  .can { color: var(--text); }
  .meta, .permissions { color: var(--muted); font-size: 13.5px; }
  /* Alturas enteras: la salida al chat no se mueve al cambiar estos textos (#128). */
  .page-inner :is(.meta, .permissions) { line-height: 20px; }
  .choose { display: flex; flex-wrap: wrap; gap: 8px; margin-top: auto; padding-top: 6px; }
  .choose .btn { flex: 0 1 auto; white-space: normal; }
  .change { border-color: transparent; background: transparent; color: var(--soft); }
  /* El título recibe el foco por programa (tabindex="-1") para anunciar la página (#770);
     no es un control, así que no lleva contorno. */
  h1:focus { outline: none; }
  .sr-only {
    position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; border: 0;
    overflow: hidden; clip-path: inset(50%); white-space: nowrap;
  }
  .availability strong { color: var(--text-strong); }
  .availability[data-tone='free'] strong { color: var(--green); }
  .availability[data-tone='busy'] strong { color: var(--purple); }
  .availability[data-tone='waiting'] strong { color: var(--yellow); }
  .availability[data-tone='problem'] strong { color: var(--red); }
  .next-action { display: grid; justify-items: start; gap: 8px; margin-top: 12px; padding-top: 12px; border-top: 1px solid var(--line); }
  .next-action p { margin: 0; }
  /* El foco llega por programa tras un clic: el contorno se ve aunque no sea :focus-visible. */
  .next-action .btn:focus { outline: 2px solid var(--cyan); outline-offset: 2px; }
  footer { display: flex; flex-wrap: wrap; gap: 8px; padding-top: 14px; border-top: 1px solid var(--line); }
  footer .btn { white-space: normal; }
  button { min-height: 44px; }
  @media (prefers-reduced-motion: reduce) {
    .seat.new { animation: none; }
    .card:not(.joined):hover .portrait > :global(*) { transform: none; }
  }
</style>
