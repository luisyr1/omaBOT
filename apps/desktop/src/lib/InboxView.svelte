<!--
  Bandeja «Te necesita» (#83): lo pendiente de todos los bots y canales, en el orden del daemon
  (aprobaciones, preguntas, errores, tareas fallidas, PR listos, propuestas). Se pone al día con
  `attention_changed`. Atajos: ↑/↓ o j/k para moverse, a aprobar, d denegar, s permitir para la
  sesión, 1–9 elegir opción, r responder otra cosa, Intro abrir el chat o la tarea. Los avisos de
  escritorio (#93) se encienden y se apagan por tipo desde aquí. Las aprobaciones iguales (misma
  acción y alcance) van juntas con «Aprobar las N» (#345) y las de permisos del motor llevan su
  explicación (#341). Los borradores de lo que un bot publicaría en tu nombre (#346) se editan y
  se envían o descartan aquí.
-->
<script module lang="ts">
  let nextInboxInstanceId = 0;
</script>

<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api } from './api';
  import ApprovalExplain from './ApprovalExplain.svelte';
  import DecisionFailure from './DecisionFailure.svelte';
  import {
    approvalLead,
    captureApprovalGroup,
    clearableCount,
    composerBusy,
    type FailedTaskRead,
    KIND_LABEL,
    NOTIFY_KINDS,
    approveAnswer,
    attentionSummary,
    denyAnswer,
    detailIsProse,
    failedTaskGuide,
    failedTaskTitle,
    isStalledTask,
    groupApprovals,
    hasSessionDetail,
    isAnswerable,
    isBrowserHandoff,
    isFormQuestion,
    isInformative,
    isSecretRequest,
    isUnsupportedRequest,
    mustSeeOrder,
    partialApprovalNotice,
    permissionDecision,
    permissionGuide,
    lastsOnce,
    citeName,
    permissionOutcome,
    respondToApprovalSelection,
    UNSUPPORTED_CLEAR,
    UNSUPPORTED_DISMISS,
    UNSUPPORTED_RESTORE,
    withoutAnswered,
  } from './inbox';
  import { decisionGuard, decisionIgnored, guardDecisions } from './decision-guard';
  import { lookFor, nameOf } from './look';
  import { language, t } from './i18n';
  import { renderMarkdown } from './markdown';
  import { handoffSite } from './browser-handoff';
  import HandoffText from './HandoffText.svelte';
  import HandoffTime from './HandoffTime.svelte';
  import Mascot from './Mascot.svelte';
  import { headMoved } from './merge';
  import { ago, compactChips, forHead, keepFocus, verifiedFiles, withPostponedLast } from './pr-card';
  import PrReadyCard from './PrReadyCard.svelte';
  import QuestionFormFields from './QuestionFormFields.svelte';
  import SecretField from './SecretField.svelte';
  import SkillProposal from './SkillProposal.svelte';
  import TaskGrantAction from './TaskGrantAction.svelte';
  import { store } from './store.svelte';
  import { flipList } from './work-motion';
  import './work-views.css';
  import { TURN_ORIGIN_LABELS, type AttentionItem, type Draft, type MergeReadiness, type TaskDiff } from './types';

  let { selectedKey = null, compact = false, scopedKeys = null }: {
    selectedKey?: string | null; compact?: boolean; scopedKeys?: string[] | null;
  } = $props();
  const keyboardHelpId = `inbox-keyboard-help-${++nextInboxInstanceId}`;

  let cursor = $state(0);
  /** Lo que se lee al moverse con las teclas: el foco se queda en la lista. */
  let announced = $state('');
  let busy = $state(false);
  let actionError = $state('');
  /** Petición a la que se refiere el error. `null`: a ninguna, o ya no está. */
  let errorKey = $state<string | null>(null);
  /** Resultado de la última decisión de permiso (#760): qué se decidió, para quién y hasta cuándo. */
  let outcome = $state('');
  /**
   * «Otra respuesta…» de cada petición, por su clave: lo escrito para una nunca se envía a otra,
   * aunque cambie la elegida o la bandeja se reordene al reconectar.
   */
  let replies = $state<Record<string, string>>({});
  let replyInput = $state<HTMLInputElement | null>(null);
  let list = $state<HTMLElement | null>(null);
  let summary = $state<HTMLParagraphElement | null>(null);
  let heading = $state<HTMLElement | null>(null);
  let showSettings = $state(false);
  /** Claves que «Limpiar avisos» acaba de quitar: «Deshacer» las devuelve (`restore_attention`). */
  let cleared = $state<string[]>([]);

  const question = (item: AttentionItem | undefined) =>
    item?.ref_id ? store.questions.find((q) => q.id === item.ref_id) : undefined;

  // Lo respondido que la bandeja aún no ha quitado no se ofrece otra vez. Vive en el store: sigue
  // valiendo al cambiar de pestaña o volver a abrir el panel.
  const visible = $derived(withoutAnswered(store.attention, new Set(store.answeredKeys))
    .filter((item) => scopedKeys === null || scopedKeys.includes(item.key)));
  /** Aprobaciones iguales juntas (#345): se enseña la primera y se responden todas a la vez. */
  const groups = $derived(groupApprovals(visible, question));
  /** «Posponer» (#537): al final de la bandeja mientras dure esta ventana; sigue pendiente. */
  let postponed = $state<string[]>([]);
  const items = $derived(withPostponedLast(groups.map((g) => g.lead), new Set(postponed)));
  const restOf = $derived(new Map(groups.map((g) => [g.lead.key, g.rest])));
  const current = $derived(items[cursor] as AttentionItem | undefined);
  /** En su tarjeta, salvo que allí taparía «Recargar el detalle», que está justo encima de las acciones. */
  const errorOnCard = $derived(!!current && errorKey === current.key
    && !(current.grantable && isAnswerable(current) && !hasSessionDetail(current, question(current))));
  const closeError = () => (actionError = '');
  function fail(text: string, key = current?.key ?? null) {
    actionError = text;
    errorKey = key;
  }
  /** N de «Limpiar avisos (N)»: solo los informativos visibles (no PR listos, preguntas ni aprobaciones). */
  const clearable = $derived(clearableCount(items));

  /** Borradores abiertos (#346): el texto entero, que en la bandeja va recortado. */
  let drafts = $state<Draft[]>([]);
  let draftTitle = $state('');
  let draftBody = $state('');
  let draftFor = $state<string | null>(null);
  const draftOf = (item: AttentionItem | undefined) =>
    item?.kind === 'draft' && item.ref_id ? drafts.find((d) => d.id === item.ref_id) : undefined;

  $effect(() => {
    if (!store.attention.some((i) => i.kind === 'draft')) return;
    void api
      .listDrafts()
      .then((d) => (drafts = d))
      .catch(() => {});
  });
  // Al elegir otro borrador, el editor se llena con su texto.
  $effect(() => {
    const d = draftOf(current);
    if (!d || draftFor === d.id) return;
    draftFor = d.id;
    draftTitle = d.title ?? '';
    draftBody = d.body;
  });

  /** Estado del PR de cada «PR listo» (#537), por tarea: `undefined` mientras se pide, `null`
   * si no se pudo. Se pide al aparecer, con cada cabecera nueva y con `merge_changed`; nunca
   * en bucle. Mientras se vuelve a pedir queda la de antes: `forHead` descarta la que no es de la
   * cabecera del aviso. */
  let readiness = $state<Record<string, MergeReadiness | null>>({});
  const readinessFor: Record<string, string> = {};
  $effect(() => {
    for (const item of items) {
      if (item.kind !== 'pr_ready' || !item.task_id) continue;
      const task = item.task_id;
      const want = `${item.key}#${store.mergeVersion[task] ?? 0}`;
      if (readinessFor[task] === want) continue;
      readinessFor[task] = want;
      void api
        .mergeReadiness(task)
        .then((r) => readinessFor[task] === want && (readiness[task] = r))
        .catch(() => readinessFor[task] === want && (readiness[task] = null));
    }
  });

  /** Diff del worktree del PR destacado, por tarea. Es del worktree, no del PR: solo se enseña
   * si `verifiedFiles` comprueba que es el de la cabecera que se ve. */
  let diffs = $state<Record<string, TaskDiff | null>>({});
  const diffFor: Record<string, string> = {};
  $effect(() => {
    const item = current;
    if (item?.kind !== 'pr_ready' || !item.task_id) return;
    const task = item.task_id;
    if (!store.taskById(task)?.worktree_path) {
      diffs[task] = null;
      return;
    }
    const want = item.key;
    if (diffFor[task] === want) return;
    diffFor[task] = want;
    void api
      .taskDiff(task)
      .then((d) => diffFor[task] === want && (diffs[task] = d))
      .catch(() => diffFor[task] === want && (diffs[task] = null));
  });

  /**
   * Tarea fallida elegida (#760): su último intento trae el motivo. Se lee al elegirla y otra vez
   * al reconectar; solo cuenta lo leído en esta conexión (lo de antes del corte puede ser de otro
   * intento u otro bot). Sin entrada para una tarea, aún no se ha pedido: «Leyendo…».
   */
  let workRead = $state<Record<string, FailedTaskRead>>({});
  /** Tarea cuyo intento ya se pidió en esta conexión: cada lectura de la bandeja no lo repite. */
  let workReadFor = '';
  /** Conexión de cada lectura: una que termina tras otro corte no marca nada. */
  let connection = 0;
  $effect(() => {
    const item = current;
    if (!store.connected) {
      workReadFor = '';
      connection += 1;
      workRead = {};
      return;
    }
    // Por tarea y bot: si se reasigna, el intento del bot nuevo se vuelve a leer.
    const want = `${item?.task_id}:${item?.bot_id}`;
    if (item?.kind !== 'task_failed' || !item.task_id || workReadFor === want) return;
    const task = item.task_id;
    const mine = connection;
    workReadFor = want;
    workRead[task] = 'reading';
    void store.loadTaskDispatches(task).then((ok) => {
      if (mine === connection && workReadFor === want) workRead[task] = ok ? 'ok' : 'error';
    });
  });

  /**
   * «Pedírselo a …»: deja preparado en el chat del principal el mensaje para reintentar la misma
   * tarea y lo abre. No envía nada, ni cambia la tarea: lo manda la persona. Si ese chat ya tiene
   * trabajo (texto, una respuesta aunque sea sin texto, adjuntos o un pegado pendiente), no se toca
   * nada y se le deja elegir; por eso una segunda pulsación tampoco lo duplica.
   */
  async function askCoordinator(prompt: string) {
    const boss = store.front;
    if (!boss) return;
    const channel = store.channels.find((c) => c.name === 'general')?.id ?? boss.channel_id;
    if (!channel) return;
    const draft = store.draftOf(channel);
    const name = nameOf(boss);
    const busy = composerBusy(draft, store.drafts[channel]?.length ?? 0, store.hasPendingClipboardPaste(channel), prompt);
    if (!busy && !draft?.text.trim()) store.setDraft(channel, prompt);
    actionError = '';
    outcome = busy
      ? `En el chat de ${name} ya tienes algo a medias (texto, una respuesta o adjuntos): no lo he tocado. Envíalo o descártalo y vuelve a pulsar, o pídele allí que reintente la misma tarea.`
      : `Mensaje preparado en el chat de ${name}: revísalo y envíalo cuando quieras. No se ha enviado nada.`;
    await store.openBot(boss);
  }

  function postpone(item: AttentionItem) {
    const at = items.indexOf(item);
    postponed = [...postponed.filter((k) => k !== item.key), item.key];
    // Se queda el cursor en el sitio: ahí está ya el siguiente.
    previous = [];
    cursor = Math.min(at, items.length - 1);
    list?.focus();
  }

  onMount(() => {
    void store.loadAttention();
    if (!compact) list?.focus();
  });

  // Conserva la tarjeta al entrar o salir otras delante. Si desaparece, ocupa su
  // lugar la siguiente (o la última). Posponer ya elige la siguiente por posición.
  let previous: AttentionItem[] = [];
  let pendingKey = $derived(selectedKey);
  /** PR que se miraba y cuya cabecera dejó de estar en la bandeja sin que la persona hiciera nada. */
  let moved = $state<{ taskId: string; from: string } | null>(null);
  const movedItem = $derived(moved ? items.find((i) => i.kind === 'pr_ready' && i.task_id === moved?.taskId) : undefined);
  const movedNotice = $derived.by(() => {
    if (!moved) return '';
    const task = store.taskById(moved.taskId);
    const head = movedItem?.head_sha ?? task?.head_sha;
    if (!head || head === moved.from) return '';
    if (movedItem) return headMoved(moved.from, head);
    if (!task || ['merged', 'cancelled', 'failed'].includes(task.state)) return '';
    return `${task.title}: ${headMoved(moved.from, head)} Volverá aquí cuando la versión nueva esté lista.`;
  });
  $effect.pre(() => {
    const requested = pendingKey ? items.findIndex(item => item.key === pendingKey) : -1;
    if (items === previous && requested < 0) return;
    if (requested >= 0) pendingKey = null;
    const last = previous[cursor] as AttentionItem | undefined;
    const kept = items.findIndex(item => item.key === last?.key);
    if (last && kept < 0) decisionGuard.replaced();
    // Un commit nuevo es otra clave del mismo PR: se sigue con él, esté donde esté, y se dice.
    let follow = kept;
    if (kept < 0 && last?.kind === 'pr_ready' && last.task_id) {
      follow = items.findIndex(item => item.kind === 'pr_ready' && item.task_id === last.task_id);
      // Durante una acción propia ya lo explica su resultado.
      if (last.head_sha && !untrack(() => busy)) moved = { taskId: last.task_id, from: last.head_sha };
    }
    const next = requested >= 0 ? requested : follow;
    cursor = next >= 0 ? next : Math.max(0, Math.min(cursor, items.length - 1));
    if (kept !== cursor || previous.length !== items.length) announced = '';
    previous = items;
    const active = document.activeElement;
    if (!list?.contains(active)) return;
    const focusedKey = active?.closest<HTMLElement>('[data-attention-key]')?.dataset.attentionKey;
    if (!items.length) {
      if (scopedKeys !== null) section?.closest('details')?.querySelector('summary')?.focus();
      else summary?.focus();
    }
    else if (focusedKey && !items.some(item => item.key === focusedKey)) {
      list.focus();
      if (kept < 0 && follow >= 0) void tick().then(() => {
        if (document.activeElement === list) list?.querySelector<HTMLElement>(`[data-index="${cursor}"] [data-card]`)?.focus();
      });
    }
  });

  // El resumen conserva el foco mientras no hay lista, también al desaparecer
  // «Reintentar». Si ya se ha salido de la bandeja, no se mueve el foco.
  $effect(() => {
    if (store.attentionLoad.kind === 'ready' && list && document.activeElement === summary) list.focus();
  });

  // Resolver una la saca con un gesto y las demás ocupan su sitio (FLIP): mismos datos que la lista.
  let section = $state<HTMLElement | null>(null);
  const flip = flipList(() => section, {
    item: '.list > .item', key: (el) => el.dataset.flip, leave: true, steady: true, still: () => compact,
  });
  $effect.pre(() => {
    void items;
    void cursor;
    untrack(flip.before);
  });
  $effect(() => {
    void items;
    void cursor;
    untrack(flip.after);
  });

  /** ¿Se ha vaciado aquí mismo? El reposo lo dice distinto que una bandeja que ya estaba vacía. */
  let hadItems = $state(false);
  $effect(() => {
    if (items.length) hadItems = true;
  });
  const empty = $derived(!items.length && store.connected && store.attentionLoad.kind === 'ready');
  const waiting = $derived(!items.length && store.connected && store.attentionLoad.kind === 'loading');

  /** De un vistazo: cuántas esperan una respuesta, cuántas son para revisar y cuántas solo avisan. */
  type Tone = 'ask' | 'review' | 'warn';
  const toneOf = (item: AttentionItem): Tone =>
    isAnswerable(item) || isSecretRequest(item) || isFormQuestion(item) || item.kind === 'blocked' ? 'ask' : isInformative(item) ? 'warn' : 'review';
  const tally = $derived.by(() => {
    const count = { ask: 0, review: 0, warn: 0 };
    for (const item of items) count[toneOf(item)] += 1;
    return ([
      ['ask', count.ask, count.ask === 1 ? 'espera tu respuesta' : 'esperan tu respuesta'],
      ['review', count.review, 'para revisar'],
      ['warn', count.warn, count.warn === 1 ? 'aviso' : 'avisos'],
    ] as const).filter(([, n]) => n);
  });
  /** Dibujo de cada clase de petición (24×24, trazo). */
  const GLYPH: Record<Tone, string> = {
    ask: 'M9 9.2a3 3 0 1 1 4.4 2.7c-.9.5-1.4 1-1.4 2.1M12 17.4v.1',
    review: 'M6.5 12.5l3.6 3.6 7.4-8',
    warn: 'M12 7v6M12 16.9v.1',
  };

  const OFFLINE_ERROR = 'Sin conexión con omabotd: no se ha enviado nada. Podrás responder al reconectar.';
  // Al reconectar, el aviso de que no se envió nada sin conexión ya no vale.
  $effect(() => {
    if (store.connected && actionError === OFFLINE_ERROR) actionError = '';
  });

  // Recargado el detalle, el aviso de que faltaba tampoco.
  $effect(() => {
    if (actionError === NO_SESSION_DETAIL && current && errorKey === current.key && hasSessionDetail(current, question(current))) actionError = '';
  });

  /**
   * Ejecuta una acción de la bandeja. Sin conexión no sale nada (también por atajo de teclado:
   * los botones apagados no bastan). Si falla, antes de proponer otro intento se vuelve a leer la
   * bandeja para decir si `keys` siguen pendientes. `on`: la petición junto a la que se dice el error.
   */
  async function act(fn: () => Promise<unknown>, keys: readonly string[] = [], unsupported = '',
    on = current?.key ?? null) {
    if (busy) return;
    if (!store.connected) {
      return fail(OFFLINE_ERROR, on);
    }
    // Apagar el botón pulsado le quita el foco.
    const pressed = document.activeElement;
    busy = true;
    actionError = '';
    outcome = '';
    moved = null;
    try {
      await fn();
      await store.loadAttention();
    } catch (e) {
      // Solo vale una lectura empezada tras el fallo: si ya había otra en curso, esta se aplaza y
      // lo que hay a la vista puede ser de antes.
      const mark = store.attentionMark();
      await store.loadAttention();
      const live = new Set(store.attention.map((i) => i.key));
      // Sin «Error:» repetidos: si el motivo ya dice «No se pudo…», no se antepone otra vez.
      const reason = String(e).replaceAll('Error: ', '').replace(/\.$/, '');
      // Un daemon anterior no sabe quitar avisos: se dice tal cual y el aviso queda donde estaba.
      if (unsupported && isUnsupportedRequest(e)) {
        fail(unsupported, on);
        return void (await finishAction(pressed));
      }
      fail(`${reason.startsWith('No se pudo') ? reason : `No se pudo: ${reason}`}. ${
        // Si el motivo ya dice cómo seguir («mira el PR antes de…»), no se le lleva la contraria.
        !keys.length ? (/volver a intentarlo|vuelve a aprobar/.test(reason) ? '' : 'Vuelve a intentarlo.')
        : !store.attentionReadSince(mark) || store.attentionLoad.kind !== 'ready' || !store.connected
          ? 'No se sabe si llegó: comprueba «Te necesita» antes de volver a intentarlo.'
          : keys.some((key) => live.has(key) && !store.answeredKeys.includes(key))
            ? 'Sigue pendiente; puedes volver a intentarlo.'
            : 'Ya no está pendiente: se respondió o caducó.'
      }`.trim(), on);
    } finally {
      busy = false;
    }
    await finishAction(pressed);
  }

  /**
   * Si el botón pulsado sigue ahí (la acción falló), recupera el foco sin desplazar la lista. Si
   * desapareció, el foco pasa al siguiente aviso (el cursor ya cae en él) o, si no queda ninguno, al título de la bandeja. Si la persona está en otra parte de la
   * ventana, no se le quita.
   */
  async function finishAction(pressed: Element | null) {
    await tick();
    // La lista ya puede tener el foco por haber desaparecido su tarjeta: también cuenta como perdido.
    const active = document.activeElement;
    if (active && active !== document.body && active !== list) return;
    if (pressed instanceof HTMLButtonElement && !pressed.disabled && section?.contains(pressed) && !pressed.closest('[data-leaving]')) {
      return pressed.focus({ preventScroll: true });
    }
    if (items.length) {
      // El cursor ya cae en el siguiente aviso: el foco va a su botón principal, no solo a la lista.
      const next = list?.querySelector<HTMLElement>(`[data-index="${cursor}"] button.main, [data-index="${cursor}"] [data-card]`);
      if (next) next.focus();
      else keepFocus(list, cursor, null);
    } else heading?.focus();
  }

  /** Descarta un aviso informativo (#1193). Solo se quita cuando el daemon lo confirma. */
  function dismiss(item: AttentionItem) {
    if (!isInformative(item)) return;
    void act(() => api.dismissAttention(item.key), [item.key], UNSUPPORTED_DISMISS);
  }

  /** «Limpiar avisos (N)»: quita los informativos y guarda sus claves para «Deshacer». */
  function clearInformative() {
    void act(async () => {
      const keys = await api.clearAttention();
      cleared = keys;
      outcome = keys.length
        ? `${keys.length === 1 ? '1 aviso quitado' : `${keys.length} avisos quitados`} de la bandeja. «Deshacer» los devuelve.`
        : 'No había avisos informativos que quitar.';
    }, [], UNSUPPORTED_CLEAR, null);
  }

  /** «Deshacer» de la última limpieza: solo vuelven las claves que esa limpieza quitó. */
  function undoClear() {
    const keys = cleared;
    if (!keys.length) return;
    void act(async () => {
      await api.restoreAttention(keys);
      cleared = [];
      outcome = `${keys.length === 1 ? '1 aviso vuelve' : `${keys.length} avisos vuelven`} a la bandeja.`;
    }, keys, UNSUPPORTED_RESTORE, null);
  }

  /**
   * «Recargar el detalle» (si `list_questions` falló al reconectar): solo el de esa petición y
   * ese bot, si sigue pendiente; nunca sustituye las demás ni pisa lo que llegó mientras tanto.
   */
  // Al reconectar, las lecturas anteriores solo pueden modificar su propio mapa.
  const details = $derived({
    connection: store.connection,
    byKey: new SvelteMap<string, { loading: true } | { loading: false; error: string }>(),
  });
  const formDeadline = $derived(current && isFormQuestion(current)
    ? current.expires_at_ms ?? question(current)?.expires_at_ms : undefined);
  let expiredDeadline = $state<number>();
  const formExpired = $derived(formDeadline != null && formDeadline === expiredDeadline);
  $effect(() => {
    const deadline = formDeadline;
    let timer: ReturnType<typeof setTimeout>;
    function checkExpiry() {
      const remaining = deadline == null ? Infinity : deadline - Date.now();
      expiredDeadline = remaining <= 0 ? deadline : undefined;
      if (deadline != null && remaining > 0) timer = setTimeout(checkExpiry, Math.min(remaining, 2_147_483_647));
    }
    checkExpiry();
    return () => clearTimeout(timer);
  });

  async function reloadDetail(item: AttentionItem) {
    const { byKey, connection } = details;
    if (byKey.get(item.key)?.loading || !store.connected || !item.ref_id) return;
    const form = isFormQuestion(item);
    if (form && (current !== item || !item.bot_id || (formDeadline != null && formDeadline <= Date.now()))) return;
    byKey.set(item.key, { loading: true });
    try {
      const applied = await store.reloadQuestion(item.ref_id, item.bot_id);
      if (form && connection === store.connection && store.connected && current === item && (!applied || !question(item)?.form)) {
        byKey.set(item.key, { loading: false, error: 'El formulario sigue sin estar disponible. Puede que ya se haya respondido o haya caducado.' });
        await store.loadAttention();
      } else byKey.delete(item.key);
    } catch (e) {
      byKey.set(item.key, { loading: false, error: form
        ? 'No se pudo recuperar el formulario. Vuelve a intentarlo.'
        : `No se pudo cargar el detalle: ${String(e).replaceAll('Error: ', '')}. Vuelve a intentarlo.` });
    }
  }

  /** Sin el detalle de esa petición no se sabe qué se concedería: nada para la sesión. */
  const NO_SESSION_DETAIL = 'Falta el detalle de esta petición: no se ha concedido nada para la sesión. Recarga el detalle y vuelve a intentarlo.';

  function answer(item: AttentionItem, text: string | null, grant = false, snapshot = captureApprovalGroup([item], question)) {
    if (!text?.trim() || !item.ref_id) return;
    if (grant && !hasSessionDetail(item, question(item))) return fail(NO_SESSION_DETAIL, item.key);
    if (item.kind === 'approval') return answerSelection(item, true, snapshot, text.trim(), grant);
    const id = item.ref_id;
    const key = item.key;
    void act(async () => {
      await api.answerQuestion(id, text.trim(), grant ? {} : undefined);
      store.markAnswered([key]);
      // Solo se borra lo escrito para esta petición, y solo si se ha enviado.
      delete replies[key];
    }, [key]);
  }

  /** Handler compartido de los botones y atajos; nunca vuelve a consultar el grupo al actuar. */
  function answerSelection(item: AttentionItem, approveIt: boolean, snapshot: ReturnType<typeof captureApprovalGroup>, override?: string, grant = false) {
    const q = question(item);
    const text = override ?? (approveIt ? approveAnswer(item, q) : denyAnswer(item, q));
    if (!text || !snapshot.ids.length) return;
    if (grant && !hasSessionDetail(item, q)) return fail(NO_SESSION_DETAIL, item.key);
    // Lo que se dirá al terminar se fija ahora, con la tarjeta que se pulsó: para la sesión, la
    // acción y el alcance confirmados de esa pregunta; el resumen (quizá de IA) va como dato.
    const decision = permissionDecision(item, q, text, grant);
    const asker = store.botById(item.bot_id);
    const lead = q?.explain ? approvalLead(q.explain) : undefined;
    const what = lead?.text ?? item.title;
    const granted = q?.approval ? { ...q.approval } : undefined;
    const original = q?.explain?.request;
    void act(async () => {
      const { answered, unapplied } = await respondToApprovalSelection(
        [...snapshot.ids],
        snapshot.labels,
        snapshot.groupable,
        approveIt,
        text,
        (ids, answer) => api.answerQuestions(ids, answer),
        async (id, answer, grantIt) => api.answerQuestion(id, answer, grantIt ? {} : undefined),
        grant,
      );
      // Una respuesta parcial también puede dejar peticiones pendientes. Decide la relectura.
      store.markAnswered(answered.map(({ id }) => `question:${id}`));
      for (const { id } of answered) delete replies[`question:${id}`];
      if (decision && answered.length) {
        outcome = permissionOutcome(decision, asker ? nameOf(asker) : 'El bot', what, answered.length, granted, lead?.caption, original);
      }
      if (unapplied.length) {
        fail(partialApprovalNotice(asker ? nameOf(asker) : 'El bot', answered.length, unapplied), item.key);
      }
    }, snapshot.ids.map((id) => `question:${id}`));
  }

  function changedWhilePressing() {
    fail('Las peticiones han cambiado. Revisa el grupo y vuelve a elegir.');
  }

  function selectionFromElement(element: HTMLElement | null | undefined, item: AttentionItem) {
    if (!element?.dataset.approvalIds || !element.dataset.approvalLabels) return captureApprovalGroup([item], question);
    try {
      return {
        ids: JSON.parse(element.dataset.approvalIds) as string[],
        labels: JSON.parse(element.dataset.approvalLabels) as Record<string, string>,
        groupable: element.dataset.approvalGroupable === 'true',
      };
    } catch {
      return captureApprovalGroup([item], question);
    }
  }

  function presentedSelection(item: AttentionItem) {
    const card = Array.from(list?.querySelectorAll<HTMLElement>('[data-attention-key]') ?? [])
      .find((element) => element.dataset.attentionKey === item.key);
    return selectionFromElement(card, item);
  }

  function triggerPresentedDecision(item: AttentionItem, decision: 'approve' | 'deny') {
    const card = Array.from(list?.querySelectorAll<HTMLElement>('[data-attention-key]') ?? [])
      .find((element) => element.dataset.attentionKey === item.key);
    card?.querySelector<HTMLButtonElement>(`[data-keyboard-decision="${decision}"]`)?.click();
  }

  function presentedItem() {
    const card = list?.querySelector<HTMLElement>(`[data-index="${cursor}"]`);
    const key = card?.dataset.attentionKey;
    return key ? store.attention.find((item) => item.key === key) : undefined;
  }

  function sendDraft(d: Draft) {
    void act(async () => {
      await api.sendDraft(d.id, draftTitle, draftBody);
      draftFor = null;
    });
  }

  function discardDraft(d: Draft) {
    void act(async () => {
      await api.discardDraft(d.id);
      draftFor = null;
    });
  }

  function approve(item: AttentionItem, snapshot: ReturnType<typeof captureApprovalGroup>, grant = false) {
    if (item.kind === 'approval') return answerSelection(item, true, snapshot, undefined, grant);
    const d = draftOf(item);
    if (d) return sendDraft(d);
    if (isAnswerable(item)) return answer(item, approveAnswer(item, question(item)), grant && !!item.grantable);
    if (item.kind === 'proposal' && item.ref_id) {
      const id = item.ref_id;
      if (item.source === 'profile') return void act(() => api.acceptProfileProposal(id));
      if (item.source === 'bot_config') return void act(() => api.acceptBotProposal(id));
      if (item.source === 'routine') return void act(() => api.acceptRoutineProposal(id));
    }
    if (item.kind === 'suggestion' && item.ref_id) {
      const id = item.ref_id;
      return void act(() => api.acceptSuggestion(id));
    }
  }

  function deny(item: AttentionItem, snapshot: ReturnType<typeof captureApprovalGroup>) {
    if (item.kind === 'approval') return answerSelection(item, false, snapshot);
    const d = draftOf(item);
    if (d) return discardDraft(d);
    if (isAnswerable(item)) return answer(item, denyAnswer(item, question(item)));
    if (item.kind === 'proposal' && item.ref_id) {
      const id = item.ref_id;
      if (item.source === 'profile') return void act(() => api.rejectProfileProposal(id));
      if (item.source === 'bot_config') return void act(() => api.rejectBotProposal(id));
      if (item.source === 'routine') return void act(() => api.rejectRoutineProposal(id));
    }
    if (item.kind === 'suggestion' && item.ref_id) {
      const id = item.ref_id;
      return void act(() => api.rejectSuggestion(id));
    }
  }

  /** Abre donde se ve: la tarea en el tablero o el chat del bot. */
  function open(item: AttentionItem) {
    // Un PR listo abre la pestaña «PR» de la tarea (MergePanel, #68), donde se aprueba el merge.
    if (item.kind === 'pr_ready' && item.task_id) return store.openTasks({ taskId: item.task_id, tab: 'merge' });
    if (item.kind === 'gateway_delivery') return void (store.view = { kind: 'gateways' });
    // Poco disco (#388): el desglose y «Liberar espacio», que pide confirmación.
    if (item.kind === 'disk_low' || item.source === 'backup') return void (store.view = { kind: 'system' });
    if (item.task_id) return store.openTasks({ taskId: item.task_id });
    if (item.kind === 'proposal' && item.source === 'profile') return void (store.view = { kind: 'user' });
    if (item.kind === 'proposal' && (item.source === 'bot_config' || item.source === 'bot_edit') && item.bot_id)
      return void (store.view = { kind: 'agent', botId: item.bot_id, tab: 'history' });
    if (item.channel_id) return void store.openChannelId(item.channel_id);
    const bot = store.botById(item.bot_id);
    if (bot) void store.openBot(bot);
  }

  const skillOf = (item: AttentionItem) =>
    item.kind === 'suggestion' && item.source === 'skill'
      ? store.suggestions.find((s) => s.id === item.ref_id)?.skill
      : undefined;

  const canDecide = (item: AttentionItem) =>
    isAnswerable(item) ||
    (item.kind === 'suggestion' && (item.source !== 'skill' || !!skillOf(item))) ||
    !!draftOf(item) ||
    (item.kind === 'proposal' && ['profile', 'bot_config', 'routine'].includes(item.source ?? ''));

  /** Elige un elemento. Un PR listo cambia de fila compacta a tarjeta (y al revés), así que el
   * botón con el foco puede desaparecer: se recoloca tras repintar. */
  async function select(i: number) {
    // La selección manual prevalece aunque el aviso inicial llegue más tarde.
    pendingKey = null;
    // Elegir una tarjeta explícitamente interrumpe el doble clic. El avance automático
    // después de una respuesta conserva la protección.
    decisionGuard.reset();
    if (i !== cursor) moved = null;
    cursor = i;
    await tick();
    keepFocus(list, i, document.activeElement);
  }

  async function move(to: number) {
    await select(Math.max(0, Math.min(items.length - 1, to)));
    if (current) announced = `${cursor + 1} de ${items.length}: ${KIND_LABEL[current.kind] ?? KIND_LABEL.other}. ${current.title}`;
    list?.querySelector<HTMLElement>(`[data-index="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  /** Teclas que deciden: una tecla mantenida no decide otra petición (la siguiente o tras reconectar). */
  const DECISION_KEY = /^([ads]|[1-9])$/;

  function onKey(e: KeyboardEvent) {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || e.ctrlKey || e.metaKey || e.altKey) return;
    // Las repeticiones de una tecla de decisión se ignoran antes de elegir la tarjeta: cada
    // decisión exige una pulsación nueva.
    if (e.repeat && DECISION_KEY.test(e.key)) return void e.preventDefault();
    // Intro y espacio sobre un botón de una tarjeta lo pulsan; no abren el elemento.
    if ((e.key === 'Enter' || e.key === ' ') && e.target instanceof Element && e.target.closest('button, a, summary')) return;
    // Resuelve la tarjeta desde el DOM ya presentado: el store puede haber recibido otra
    // solicitud mientras Svelte aún no ha actualizado el listado visible.
    const item = presentedItem();
    // Dos pulsaciones seguidas de la misma tecla decidirían también la petición que ocupa su lugar.
    const decide = (run: () => unknown) => {
      // Sin conexión no se decide nada: solo se explica.
      if (!store.connected) return run();
      // Cuenta cuándo se pulsó, no cuándo se atiende: con la app atascada llegan juntas.
      if (decisionGuard.keyTooSoon(e.timeStamp, item?.key)) return decisionIgnored();
      run();
      decisionGuard.decidedByKey(e.timeStamp, item?.key);
    };
    switch (e.key) {
      case 'ArrowDown':
      case 'j':
        void move(cursor + 1);
        break;
      case 'ArrowUp':
      case 'k':
        void move(cursor - 1);
        break;
      case 'Enter':
      case 'o':
        if (item) open(item);
        break;
      case 'a':
        if (item && canDecide(item)) {
          decide(() => (item.kind === 'approval' ? triggerPresentedDecision(item, 'approve') : approve(item, presentedSelection(item))));
        }
        break;
      case 'd':
        if (item && canDecide(item)) {
          decide(() => (item.kind === 'approval' ? triggerPresentedDecision(item, 'deny') : deny(item, presentedSelection(item))));
        }
        break;
      case 's':
        if (item?.grantable) {
          if (hasSessionDetail(item, question(item))) decide(() => approve(item, captureApprovalGroup([item], question), true));
          else fail(NO_SESSION_DETAIL, item.key);
        }
        break;
      case 'r':
        if (item && isAnswerable(item) && !isBrowserHandoff(item)) replyInput?.focus();
        break;
      default:
        if (item && isAnswerable(item) && /^[1-9]$/.test(e.key)) {
          const o = item.options?.[Number(e.key) - 1];
          if (o) decide(() => answer(item, o, false, captureApprovalGroup([item], question)));
          else return;
        } else return;
    }
    e.preventDefault();
  }

  function onReplyKey(e: KeyboardEvent, key: string) {
    if (e.key === 'Escape') {
      // Solo sale del campo: sin esto, en estrecho también cerraría el panel.
      e.preventDefault();
      delete replies[key];
      list?.focus();
    }
  }

  function toggleKind(kind: string, on: boolean) {
    const off = store.notify.off.filter((k) => k !== kind);
    if (!on) off.push(kind);
    store.setNotify({ ...store.notify, off });
  }
</script>

{#snippet who(item: AttentionItem, bot: ReturnType<typeof store.botById>)}
  <span class="who" aria-hidden="true">
    {#if bot}<Mascot {...lookFor(bot)} state={isAnswerable(item) ? 'waiting_approval' : 'idle'} size={34} pad={1} />{/if}
    <svg class="glyph" class:alone={!bot} viewBox="0 0 24 24"><path d={item.kind === 'pr_ready' ? GLYPH.review : GLYPH[toneOf(item)]} /></svg>
  </span>
{/snippet}

<section class="inbox wv" class:compact aria-label="Te necesita" bind:this={section}>
  <!-- El de una petición va junto a sus botones; aquí, lo que ya no tiene tarjeta donde decirse. Se queda
       a la vista aunque el panel esté desplazado y no ocupa sitio. -->
  <div class="loose">{#if !errorOnCard}<DecisionFailure text={actionError} down onclose={closeError} />{/if}</div>
  {#if scopedKeys === null}<header>
    <div>
      <h2 tabindex="-1" bind:this={heading}>Te necesita</h2>
      <p class="sub" role="status" tabindex="-1" bind:this={summary}>
        {attentionSummary(items.length, store.attentionLoad, store.connected)}
        {#if store.unreadTotal}· {store.unreadTotal} sin leer{/if}
      </p>
      {#if store.connected && store.attentionLoad.kind === 'error'}
        <p class="sub error" title={store.attentionLoad.message}>
          {items.length ? 'Lo que ves puede no estar al día.' : 'Puede haber peticiones sin ver.'}
          <button class="btn" type="button" onclick={() => {
            summary?.focus();
            void store.loadAttention();
          }}>Reintentar</button>
        </p>
      {/if}
    </div>
    <div class="head-actions">
      {#if clearable}
        <button class="btn quiet" disabled={busy || !store.connected} onclick={clearInformative}>Limpiar avisos ({clearable})</button>
      {/if}
      {#if cleared.length}
        <button class="btn" disabled={busy || !store.connected} onclick={undoClear}>Deshacer</button>
      {/if}
      <button class="btn quiet" onclick={() => (showSettings = !showSettings)} aria-expanded={showSettings}>Avisos</button>
    </div>
  </header>{/if}

  {#if scopedKeys === null && tally.length > 1}
    <ul class="tally" aria-label="Resumen">
      {#each tally as [tone, n, text] (tone)}<li class={tone}><b>{n}</b> {text}</li>{/each}
    </ul>
  {/if}

  {#if showSettings}
    <div class="settings appear" role="group" aria-label="Avisos de escritorio">
      <label class="row">
        <input
          type="checkbox"
          checked={store.notify.enabled}
          onchange={(e) => store.setNotify({ ...store.notify, enabled: e.currentTarget.checked })}
        />
        Avisos de escritorio cuando la ventana no está enfocada (como mucho uno cada 15 s)
      </label>
      <div class="kinds">
        {#each NOTIFY_KINDS as k (k.kind)}
          <label>
            <input
              type="checkbox"
              disabled={!store.notify.enabled}
              checked={!store.notify.off.includes(k.kind)}
              onchange={(e) => toggleKind(k.kind, e.currentTarget.checked)}
            />
            {k.label}
          </label>
        {/each}
      </div>
      <p class="hint">El «no molestar» lo decide mako (sus modos). Los textos llegan redactados.</p>
    </div>
  {/if}

  <span class="sr" id={keyboardHelpId} hidden>
    Flecha arriba y abajo para moverse; a para aprobar; d para denegar; s para permitir durante la sesión;
    del 1 al 9 para elegir una opción; r para responder otra cosa; Intro para abrir.
  </span>

  {#if outcome}<p class="outcome" role="status">{outcome}</p>{/if}
  <!-- Con el PR aún en la bandeja lo dice su tarjeta. Lo anuncia la región viva de abajo. -->
  {#if movedNotice && !movedItem}<p class="outcome">{movedNotice}</p>{/if}

  <!-- Una lista normal, no un `listbox`: dentro de una opción, los lectores de pantalla no ven
       los botones de la tarjeta. -->
  <p class="sr" aria-live="polite">{announced || movedNotice}</p>
  <!-- Sin pendientes no hay lista: el vacío lo dice una sola vez la cabecera («Nada pendiente.»). -->
  {#if items.length}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <ul class="list" bind:this={list} tabindex="0" onkeydown={onKey} use:guardDecisions={changedWhilePressing} aria-label="Pendientes" aria-describedby={keyboardHelpId}>
    {#each items as item, i (item.key)}
      {@const bot = store.botById(item.bot_id)}
      {@const rest = restOf.get(item.key) ?? []}
      {@const groupSnapshot = captureApprovalGroup([item, ...rest], question)}
      {@const singleSnapshot = captureApprovalGroup([item], question)}
      {@const q = question(item)}
      {@const lead = q?.explain ? approvalLead(q.explain) : undefined}
      {@const draft = draftOf(item)}
      {@const skill = skillOf(item)}
      <li
        data-index={i}
        data-attention-key={item.key}
        data-decision={item.key}
        data-approval-ids={JSON.stringify(groupSnapshot.ids)}
        data-approval-labels={JSON.stringify(groupSnapshot.labels)}
        data-approval-groupable={groupSnapshot.groupable}
        class="item {item.kind}"
        class:selected={i === cursor}
        class:high={item.urgency === 'high'}
        data-tone={toneOf(item)}
        data-flip={item.kind === 'pr_ready' && item.task_id ? `pr:${item.task_id}` : item.key}
        aria-current={i === cursor ? 'true' : undefined}
      >
        {#if item.kind === 'pr_ready' && i === cursor}
          {@const r = item.task_id ? readiness[item.task_id] : null}
          <PrReadyCard
            {item}
            readiness={item.task_id && !(item.task_id in readiness) ? undefined : r}
            files={item.task_id ? verifiedFiles(diffs[item.task_id], readiness[item.task_id], item.head_sha) : null}
            {busy}
            {act}
            onPostpone={() => postpone(item)}
            moved={movedItem === item ? movedNotice : ''}
            failure={errorOnCard ? actionError : ''}
            onFailureClose={closeError}
          />
        {:else if item.kind === 'pr_ready'}
          {@const r = item.task_id ? readiness[item.task_id] : undefined}
          <div class="pr-row">
            <button class="main pr" onclick={() => select(i)} ondblclick={() => open(item)}>
              {@render who(item, bot)}
              <span class="pr-text">
                <span class="kind"
                  ><span class="ready">PR listo</span> · {nameOf(bot)} · {ago(item.created_at_ms)}{postponed.includes(item.key)
                    ? ' · pospuesto'
                    : ''}</span
                >
                <span class="title">#{item.pr_number ?? r?.pr_number ?? '?'} · {(item.task_id && store.taskById(item.task_id)?.title) || r?.pr_title || item.title}</span>
              </span>
              {#if r !== undefined}
                <span class="chips">
                  {#each compactChips(forHead(r, item.head_sha) ?? null) as c (c.text)}
                    <span class="chip {c.tone}">{c.text}</span>
                  {/each}
                </span>
              {/if}
            </button>
            <button class="btn review" onclick={() => select(i)}>Revisar</button>
          </div>
        {:else}
        <button class="main" onclick={() => select(i)} ondblclick={() => open(item)}>
          {@render who(item, bot)}
          <span class="kind">{isBrowserHandoff(item) ? 'Te pasa el navegador' : isStalledTask(item) ? 'Tarea parada' : item.source === 'task_stopped' ? 'Parado' : KIND_LABEL[item.kind] ?? KIND_LABEL.other}{item.source === 'engine' ? ' · motor' : item.source === 'worktree_setup' ? ' · setup' : item.source === 'stuck_turn' ? ' · sin respuesta' : item.source === 'secret_request' ? ' · secreto' : ''}{#if item.urgency === 'high' && !isBrowserHandoff(item)}{' · '}<span class="urgent">Urgente</span>{/if}</span>
          <span class="title" class:explained={!!q?.explain}
            >{bot && !isBrowserHandoff(item) ? `${citeName(nameOf(bot))}: ` : ''}{lead?.text ?? (item.kind === 'task_failed' ? failedTaskTitle(item.title) : isBrowserHandoff(item) && q ? `${nameOf(bot)} te necesita en ${handoffSite(q)}` : item.title)}{#if lead?.caption}<small class="ai-caption">{lead.caption}</small>{/if}{#if rest.length}<span class="count" title="Peticiones iguales pendientes (mismo permiso y alcance)"> ×{rest.length + 1}</span>{/if}</span
          >
          <span class="when">{ago(item.created_at_ms)}</span>
        </button>
        <!-- Al cambiar de tarjeta, el formulario conserva los campos y el bloqueo de envío
             de QuestionFormFields hasta que llegue el acuse o falle la respuesta. -->
        {#if i === cursor || (isFormQuestion(item) && q?.form && q.bot_id === item.bot_id && q.state === 'pending')}
          {@const detail = details.byKey.get(item.key)}
          {@const guide = permissionGuide(item, q, bot ? nameOf(bot) : 'El bot',
            (item.task_id && store.taskById(item.task_id)?.title) || q?.explain?.task_title,
            rest.length ? groupSnapshot : undefined)}
          {@const failed = item.kind === 'task_failed' && item.task_id && !isStalledTask(item)
            ? failedTaskGuide(
              bot ? nameOf(bot) : 'El bot',
              item.bot_id,
              { id: item.task_id, title: store.taskById(item.task_id)?.title || failedTaskTitle(item.title) },
              store.front ? nameOf(store.front) : undefined,
              store.workDispatchOf(item.task_id),
              store.connected ? workRead[item.task_id] ?? 'reading' : 'offline',
            )
            : null}
          <div class="detail" hidden={i !== cursor}>
            {#if q?.explain}
              <ApprovalExplain explain={q.explain} showSummary={false} />
            {:else if draft}
              <p class="meta">
                {draft.kind === 'review' ? 'Revisión' : 'Issue'} para {draft.target}{draft.origin ? ` · turno de origen: ${draft.origin === 'event' ? t('activity.origin.event', {}, $language) : TURN_ORIGIN_LABELS[draft.origin] ?? draft.origin}` : ''}. No se ha publicado nada: se envía exactamente lo que dejes aquí.
              </p>
              {#if draft.state === 'failed' && draft.result}
                <p class="meta error">No se pudo enviar: {draft.result}</p>
              {/if}
              {#if draft.kind === 'issue'}
                <input class="draft-title" bind:value={draftTitle} aria-label="Título" disabled={busy} />
              {/if}
              <textarea class="draft-body" bind:value={draftBody} rows="12" aria-label="Texto" disabled={busy}></textarea>
            {:else if isBrowserHandoff(item) && q}
              <HandoffText question={q} />
              <HandoffTime question={q} />
            {:else if item.detail && item.detail !== item.title}
              {#if detailIsProse(item)}
                <div class="md prose">{@html renderMarkdown(item.detail, { filePaths: false, diagrams: false })}</div>
              {:else}<pre>{item.detail}</pre>{/if}
            {/if}
            {#if skill}<SkillProposal draft={skill} />{/if}
            {#if rest.length && !guide}
              <p class="meta">
                {rest.length + 1} peticiones iguales: {groupSnapshot.groupable
                  ? '«Aprobar» y «Denegar» responden todas.'
                  : 'se deniegan juntas, pero se aprueban de una en una.'}
              </p>
            {/if}
            {#if item.pr_number}
              <p class="meta">PR #{item.pr_number}{item.repo ? ` en ${item.repo}` : ''}{item.head_sha ? ` · ${item.head_sha.slice(0, 8)}` : ''}</p>
            {/if}
            {#if isSecretRequest(item)}
              <SecretField questionId={item.ref_id ?? ''} name={question(item)?.secret?.name ?? 'SECRETO'} />
            {/if}
            {#if isFormQuestion(item)}
              {#if (i === cursor && formExpired) || (q && q.state !== 'pending')}
                <p role="status">La pregunta ya se respondió o caducó.</p>
              {:else if q?.form && q.bot_id === item.bot_id}
                {#key q.id}
                  <QuestionFormFields question={q} form={q.form} />
                {/key}
              {:else}
                <div class="missing-detail" role="status">
                  <p>No se cargaron los campos del formulario. {store.connected
                    ? 'Recárgalo para responder.' : 'Podrás recargarlo cuando vuelva la conexión.'}</p>
                  <button class="btn" type="button" disabled={detail?.loading || !store.connected || !item.bot_id}
                    onclick={() => reloadDetail(item)}>
                    {detail?.loading ? 'Cargando el formulario…' : 'Recargar el formulario'}
                  </button>
                  {#if detail && !detail.loading}<p class="error">{detail.error}</p>{/if}
                </div>
              {/if}
            {/if}
            {#if guide}
              <div class="permission-guide" role="group" aria-label="Qué pasa con cada opción">
                <p class="guide-lead">{guide.lead}</p>
                <ul>
                  {#each guide.choices as choice (choice.label)}
                    <li><strong>{choice.label}:</strong> {choice.effect}</li>
                  {/each}
                </ul>
                {#if guide.noSession}<p>{guide.noSession}</p>{/if}
                {#if guide.expiry}<p>{guide.expiry}</p>{/if}
              </div>
            {/if}
            {#if failed}
              <div class="permission-guide" role="group" aria-label="Qué ha pasado y cómo seguir">
                <p class="guide-lead">{failed.lead}</p>
                <p>{failed.reason}</p>
                <p>{failed.pending}</p>
                <p>{failed.next}</p>
              </div>
            {/if}
            {#if item.grantable && isAnswerable(item) && !hasSessionDetail(item, q)}
              <div class="missing-detail" role="status">
                <p>Falta el detalle de esta petición (qué hace y sobre qué): «Permitir para esta sesión» queda apagado hasta cargarlo.</p>
                <button class="btn" type="button" disabled={detail?.loading || !store.connected} onclick={() => reloadDetail(item)}>
                  {detail?.loading ? 'Cargando el detalle…' : 'Recargar el detalle'}
                </button>
                {#if detail && !detail.loading}<p class="error">{detail.error}</p>{/if}
              </div>
            {/if}
            <div class="deciding">
            {#if errorOnCard && i === cursor}<DecisionFailure text={actionError} under={mustSeeOrder(q?.explain, item.kind === 'approval')} onclose={closeError} />{/if}
            <div class="actions" role="group" aria-label="Acciones de la tarjeta">
              {#if isAnswerable(item)}
                {#each item.options ?? [] as o, n (o)}
                  <button
                    class="btn"
                    disabled={busy || !store.connected}
                    data-approval-ids={JSON.stringify(singleSnapshot.ids)}
                    data-approval-labels={JSON.stringify(singleSnapshot.labels)}
                    data-approval-groupable={singleSnapshot.groupable}
                    data-keyboard-decision={!rest.length && approveAnswer(item, q) === o ? 'approve' : !rest.length && denyAnswer(item, q) === o ? 'deny' : undefined}
                    onclick={(event) => answer(item, o, false, selectionFromElement(event.currentTarget, item))}
                  >
                    <kbd>{n + 1}</kbd> {o}{guide && o === approveAnswer(item, q) && lastsOnce(q) ? ' una vez' : ''}
                  </button>
                {/each}
                {#if rest.length}
                  {#if groupSnapshot.groupable}
                    <button
                      class="btn primary"
                      disabled={busy || !store.connected}
                      data-approval-ids={JSON.stringify(groupSnapshot.ids)}
                      data-approval-labels={JSON.stringify(groupSnapshot.labels)}
                      data-approval-groupable={groupSnapshot.groupable}
                      data-keyboard-decision="approve"
                      onclick={(event) => approve(item, selectionFromElement(event.currentTarget, item))}
                    >Aprobar las {groupSnapshot.ids.length}</button>
                  {:else}
                    <button
                      class="btn primary"
                      disabled={busy || !store.connected}
                      title="Protegida, con caracteres ocultos, de un turno contaminado, envuelta u opaca o de riesgo alto: se aprueba de una en una"
                      data-approval-ids={JSON.stringify(singleSnapshot.ids)}
                      data-approval-labels={JSON.stringify(singleSnapshot.labels)}
                      data-approval-groupable={singleSnapshot.groupable}
                      data-keyboard-decision="approve"
                      onclick={(event) => approve(item, selectionFromElement(event.currentTarget, item))}>Aprobar esta</button
                    >
                  {/if}
                  <button
                    class="btn"
                    disabled={busy || !store.connected}
                    data-approval-ids={JSON.stringify(groupSnapshot.ids)}
                    data-approval-labels={JSON.stringify(groupSnapshot.labels)}
                    data-approval-groupable={groupSnapshot.groupable}
                    data-keyboard-decision="deny"
                    onclick={(event) => deny(item, selectionFromElement(event.currentTarget, item))}
                  >Denegar las {groupSnapshot.ids.length}</button>
                {:else if !item.options?.length}
                  <button
                    class="btn primary"
                    disabled={busy || !store.connected}
                    data-approval-ids={JSON.stringify(singleSnapshot.ids)}
                    data-approval-labels={JSON.stringify(singleSnapshot.labels)}
                    data-approval-groupable={singleSnapshot.groupable}
                    data-keyboard-decision="approve"
                    onclick={(event) => approve(item, selectionFromElement(event.currentTarget, item))}
                  >Aprobar</button>
                  <button
                    class="btn"
                    disabled={busy || !store.connected}
                    data-approval-ids={JSON.stringify(singleSnapshot.ids)}
                    data-approval-labels={JSON.stringify(singleSnapshot.labels)}
                    data-approval-groupable={singleSnapshot.groupable}
                    data-keyboard-decision="deny"
                    onclick={(event) => deny(item, selectionFromElement(event.currentTarget, item))}
                  >Denegar</button>
                {/if}
                {#if item.grantable}
                  <button class="btn" disabled={busy || !store.connected || !hasSessionDetail(item, q)} onclick={() => approve(item, singleSnapshot, true)}>Permitir para esta sesión</button>
                {/if}
                {#if item.kind === 'approval' && item.ref_id}
                  {@const taskAnswer = approveAnswer(item, q)}
                  {#if taskAnswer}
                    <TaskGrantAction
                      questionId={item.ref_id}
                      answer={taskAnswer}
                      channelId={item.channel_id ?? store.botById(item.bot_id ?? '')?.channel_id ?? store.channel?.id ?? null}
                      botName={item.bot_id && store.botById(item.bot_id) ? nameOf(store.botById(item.bot_id)) : undefined}
                    />
                  {/if}
                {/if}
              {:else if draft}
                <button
                  class="btn primary"
                  disabled={busy || !store.connected || !draftBody.trim() || (draft.kind === 'issue' && !draftTitle.trim())}
                  onclick={() => sendDraft(draft)}>Enviar</button
                >
                <button class="btn" disabled={busy || !store.connected} onclick={() => discardDraft(draft)}>Descartar</button>
              {:else if isStalledTask(item)}
                <button class="btn primary" disabled={busy || !store.connected}
                  onclick={() => void act(() => api.resumeTask(item.task_id ?? ''), [item.key])}>Retomar</button>
              {:else if failed && store.front}
                <!-- Solo prepara el mensaje: no envía, no reintenta y no necesita conexión. -->
                <button class="btn primary" type="button" onclick={() => void askCoordinator(failed.prompt)}
                  >Pedírselo a {nameOf(store.front)}</button
                >
              {:else if canDecide(item)}
                <button class="btn primary" disabled={busy || !store.connected} onclick={() => approve(item, singleSnapshot)}>{skill ? 'Guardar y activar' : 'Aceptar'}</button>
                <button class="btn" disabled={busy || !store.connected} onclick={() => deny(item, singleSnapshot)}>Rechazar</button>
              {/if}
              {#if isInformative(item)}
                <!-- Solo avisos informativos (#1193): preguntas, aprobaciones y PR listos no se descartan. -->
                <button class="btn" disabled={busy || !store.connected} aria-label={`Descartar: ${item.title}`}
                  onclick={() => dismiss(item)}>Descartar</button>
              {/if}
              <button class="btn" onclick={() => open(item)}
                >{item.source === 'bot_edit' ? 'Revisar cambios' : item.kind === 'pr_ready'
                  ? 'Revisar PR'
                  : item.kind === 'disk_low'
                    ? 'Liberar espacio…'
                    : item.source === 'backup'
                      ? 'Ver el disco'
                    : item.kind === 'gateway_delivery'
                      ? 'Ver pasarelas'
                      : item.task_id
                        ? 'Ver tarea'
                        : 'Abrir chat'}</button
              >
            </div>
            </div>
            {#if isAnswerable(item) && !isBrowserHandoff(item) && !permissionGuide(item, question(item), '')}
              <!-- Un permiso solo se da o se niega con sus botones: una casilla que rechaza lo escrito confunde (#1767).
                   El texto va con la clave de esta petición, nunca con la elegida en otro momento. -->
              <form
                data-reply-for={item.key}
                onsubmit={(e) => {
                  e.preventDefault();
                  answer(item, replies[item.key] ?? '');
                }}
              >
                <input
                  bind:this={replyInput}
                  value={replies[item.key] ?? ''}
                  oninput={(e) => (replies[item.key] = e.currentTarget.value)}
                  onkeydown={(e) => onReplyKey(e, item.key)}
                  placeholder="Otra respuesta…"
                  aria-label="Respuesta"
                  readonly={busy || !store.connected}
                />
                <!-- Durante el envío no se desactiva: perdería el foco. `act` ya descarta el segundo. -->
                <button class="btn primary" type="submit" aria-disabled={busy ? 'true' : undefined}
                  disabled={!store.connected || !(replies[item.key] ?? '').trim()}>Responder</button>
              </form>
            {/if}
          </div>
        {/if}
        {/if}
      </li>
    {/each}
  </ul>
  {/if}
  {#if scopedKeys === null && waiting}
    <div class="skeleton" aria-hidden="true"><span></span><span></span><span></span></div>
  {:else if scopedKeys === null && empty}
    <div class="calm">
      <Mascot {...lookFor(store.front)} state="idle" size={compact ? 64 : 104} pad={compact ? 6 : 12} />
      <!-- En el panel basta la mascota: el vacío ya lo dice la cabecera. -->
      {#if !compact}
        <strong>{hadItems ? 'Todo resuelto' : 'Todo en calma'}</strong>
        <p>El equipo sigue a lo suyo. Si alguien te necesita, lo verás aquí.</p>
      {/if}
    </div>
  {/if}
  {#if items.length}
    <p class="keys" aria-hidden="true">
      <kbd>↑</kbd><kbd>↓</kbd> moverse · <kbd>a</kbd> aprobar · <kbd>d</kbd> denegar · <kbd>s</kbd> para la sesión ·
      <kbd>1</kbd>–<kbd>9</kbd> opción · <kbd>r</kbd> responder · <kbd>Intro</kbd> abrir
    </p>
  {/if}
</section>

<style>
  .count {
    color: var(--yellow);
    font-weight: 800;
  }
  .error {
    color: var(--red);
  }
  .draft-title,
  .draft-body {
    width: 100%;
    box-sizing: border-box;
    padding: 8px 12px;
    border-radius: 12px;
    border: 2px solid var(--line);
    background: var(--bg-dark);
    color: var(--text);
    font-size: 14px;
  }
  .draft-body {
    font-family: var(--mono);
    font-size: 13px;
    resize: vertical;
  }
  .inbox {
    /* La lista ocupa todo el ancho (su barra queda en el borde) y el contenido, una columna centrada. */
    --side: max(24px, calc((100% - 780px) / 2));
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 34px 0 16px;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .inbox > :global(*) {
    margin-inline: var(--side);
  }
  .inbox > .list {
    margin-inline: 0;
    padding: 4px var(--side) 20px;
  }
  .loose {
    position: sticky;
    z-index: 7;
    top: 0;
    height: 0;
    margin-bottom: -14px;
  }
  .inbox.compact {
    --side: 0px;
    padding: 0;
    overflow: visible;
  }
  .compact :global(button), .compact :global(summary) {
    min-height: 44px;
    min-width: 44px;
  }
  .compact .keys {
    display: none;
  }
  /* En el panel no cabe en una línea: tipo y hora arriba y la petición entera debajo. */
  .compact .main:not(.pr) .title,
  .compact .main:not(.pr) .when {
    white-space: normal;
    overflow-wrap: anywhere;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }
  /* Un resumen largo (p. ej. el aviso de corte, #760) se parte en líneas en vez de comprimir
     «Avisos» hasta sacar su texto del botón. */
  header > div {
    flex: 1 1 auto;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .head-actions {
    flex-shrink: 0;
  }
  /* «Limpiar», «Deshacer» y «Avisos» van juntos; en 480 px pasan a otra línea sin desbordar. */
  .head-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    max-width: 100%;
  }
  h2 {
    margin: 0;
    font-size: 28px;
    font-weight: 800;
    letter-spacing: -0.01em;
    color: var(--text-strong);
  }
  .compact h2 {
    font-size: 20px;
  }
  .compact header {
    flex-wrap: wrap;
    gap: 4px 12px;
  }
  .compact .head-actions {
    margin-inline-start: -14px;
  }
  .sub,
  .hint,
  .keys {
    margin: 4px 0 0;
    color: var(--muted);
    font-size: 13.5px;
    font-weight: 500;
  }
  .keys {
    margin-block: 0;
    padding-top: 10px;
    border-top: 1px solid var(--line);
    font-size: 12px;
    text-align: center;
  }
  .tally {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 18px;
    margin-block: 0;
    padding: 0;
    list-style: none;
    font-size: 13.5px;
    font-weight: 500;
    color: var(--muted);
  }
  .tally li {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .tally li::before {
    content: '';
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--tone);
  }
  .tally b {
    color: var(--text-strong);
    font-weight: 700;
  }
  .tally .ask,
  .item {
    --tone: var(--yellow);
  }
  .tally .review,
  .item[data-tone='review'] {
    --tone: var(--green);
  }
  .tally .warn,
  .item[data-tone='warn'] {
    --tone: var(--red);
  }
  .settings {
    background: var(--surface-2);
    border-radius: var(--r-3);
    box-shadow: var(--edge), var(--lift-1);
    padding: 14px 18px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 14px;
    font-weight: 500;
  }
  .settings label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }
  .kinds {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
  }
  kbd {
    font-family: var(--mono);
    font-size: 11px;
    border: 1px solid var(--line);
    border-radius: 5px;
    padding: 0 4px;
    margin: 0 1px;
  }
  .list {
    list-style: none;
    display: flex;
    flex-direction: column;
    flex: 0 1 auto;
    gap: 4px;
    overflow-y: auto;
    min-height: 0;
    outline: none;
  }
  .compact .list {
    padding: 0;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  .inbox .list:focus-visible {
    outline: none;
  }
  .list:focus-visible .item.selected {
    outline: 2px solid var(--cyan);
    outline-offset: -2px;
  }
  .item {
    flex: none;
    border-radius: var(--r-3);
    transition: background-color var(--t-2), box-shadow var(--t-2);
  }
  .item:hover {
    background: var(--neutral-wash);
  }
  /* Encima de las vecinas: al abrirse, lo que se aparta pasa por debajo y sus botones ya responden. */
  .item.selected {
    position: relative;
    z-index: 1;
    background: var(--surface-2);
    box-shadow: var(--edge), var(--lift-2);
  }
  .main {
    display: grid;
    grid-template-columns: 40px minmax(0, 1fr) auto;
    align-items: center;
    gap: 2px 14px;
    width: 100%;
    padding: 12px 16px;
    border: 0;
    border-radius: inherit;
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .main .who {
    grid-row: 1 / 3;
  }
  .main:not(.pr) .title {
    grid-column: 2 / 4;
    grid-row: 2;
  }
  .who {
    position: relative;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    flex: none;
  }
  .glyph {
    position: absolute;
    right: -3px;
    bottom: -3px;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--tone);
    fill: none;
    stroke: var(--on-accent);
    stroke-width: 2.8;
    stroke-linecap: round;
    stroke-linejoin: round;
    box-shadow: 0 0 0 2px var(--bg);
    transition: box-shadow var(--t-2);
  }
  .selected .glyph {
    box-shadow: 0 0 0 2px var(--surface-2);
  }
  .glyph.alone {
    position: static;
    width: 32px;
    height: 32px;
    stroke-width: 2;
    background: color-mix(in srgb, var(--tone) 18%, transparent);
    stroke: var(--tone);
    box-shadow: none;
  }
  .kind {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
  }
  .urgent {
    color: var(--red);
    font-weight: 700;
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-strong);
    font-size: 15px;
    font-weight: 600;
    line-height: 1.4;
  }
  .selected .main:not(.pr) .title {
    white-space: normal;
    overflow-wrap: anywhere;
    font-size: 17px;
  }
  .ai-caption {
    display: block;
    color: var(--muted);
    font-size: 11px;
  }
  .when {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--muted);
  }
  .detail[hidden] {
    display: none;
  }
  .detail {
    padding: 2px 18px 18px 70px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    font-weight: 500;
  }
  .compact .detail {
    padding-inline: 14px;
  }
  .prose {
    max-height: 320px;
    overflow-y: auto;
    font-size: 14px;
    overflow-wrap: anywhere;
    padding: 12px 14px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
  }
  .prose :global(:first-child) {
    margin-top: 0;
  }
  .prose :global(:last-child) {
    margin-bottom: 0;
  }
  pre {
    margin: 0;
    white-space: pre-wrap;
    word-break: break-word;
    font-family: var(--sans);
    font-size: 14px;
    line-height: 1.5;
    max-height: 220px;
    overflow-y: auto;
    background: var(--bg-dark);
    border-radius: var(--r-2);
    padding: 12px 14px;
  }
  .meta {
    margin: 0;
    font-size: 13px;
    color: var(--soft);
  }
  .outcome {
    margin-block: 0;
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--success-wash);
    color: var(--text-strong);
    font-size: 14px;
    font-weight: 500;
    overflow-wrap: anywhere;
    animation: wv-rise var(--t-3) var(--ease-out);
  }
  .missing-detail {
    overflow-wrap: anywhere;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    font-size: 14px;
  }
  .missing-detail p {
    margin: 0;
    flex-basis: 100%;
  }
  .permission-guide {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  .permission-guide p,
  .permission-guide ul {
    margin: 0;
  }
  .permission-guide ul {
    padding-left: 18px;
  }
  .guide-lead {
    font-weight: 700;
    color: var(--text-strong);
  }
  .deciding {
    position: relative;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .actions kbd {
    border: 0;
    background: var(--neutral-tint);
  }
  form {
    display: flex;
    gap: 8px;
  }
  form input {
    flex: 1;
  }
  @media (max-width: 600px) {
    .inbox:not(.compact) {
      --side: 10px;
      padding-top: 18px;
    }
    .detail {
      padding-inline: 16px;
    }
    .keys {
      display: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .outcome {
      animation: none;
    }
  }
  form .btn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  /* «PR listo» compacto (#537). */
  .pr-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding-right: 12px;
  }
  .main.pr {
    display: flex;
    flex: 1;
    min-width: 0;
  }
  .pr-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  .ready {
    color: var(--green);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 4px;
  }
  .chip {
    font-size: 12px;
    font-weight: 700;
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 1px 8px;
    white-space: nowrap;
    color: var(--muted);
  }
  .chip.ok {
    color: var(--green);
  }
  .chip.warn {
    color: var(--yellow);
    border-color: var(--yellow);
  }
  .chip.bad {
    color: var(--red);
    border-color: var(--red);
  }
  .review {
    min-height: 44px;
  }
  .item button:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: 2px;
  }
</style>
