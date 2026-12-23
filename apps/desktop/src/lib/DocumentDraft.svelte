<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api } from './api';
  import { newClientId } from './chat';
  import {
    acceptAllHunks, acceptHunk, addAsk, addComment, changeRequest, clearProposal, createReviewSender, editDraft, editHunk,
    expectedReplies, extractFragment, extractProposal, isCurrentVersion, loadAskReply, loadProposal, markSent, rejectAllHunks, rejectHunk, removeAsk, removeComment,
    reanchorComment, replyForAsk, replyForReview, replyToMessage, exportRevision, reportExportInputs, restoreVersion, reviewMessage, reviewPayloadBytes, reviewTooLarge, saveVersion, draftStorageKey,
    anyVersionDraft, documentDraftShape, hasOwnWork, keepBoth, restoreDraft, type AskAnswer, type DocumentDraft,
  } from './document-draft';
  import { draftKeeper, forgetUnsaved, unsavedDraft, unsavedKeys } from './draft-keeper';
  import { draftSlots, draftStorage, removeDraft } from './draft-storage';
  import DraftNotices from './DraftNotices.svelte';
  import DocumentEditor from './DocumentEditor.svelte';
  import { marksOf, type DocumentEditorElement } from './document-editor';
  import { stackCards, type MarkRange } from './draft-margin';
  import { mentionParts } from './chat-layout';
  import { composerBusy } from './inbox';
  import { store } from './store.svelte';
  import { language, t } from './i18n';
  import { changeNotes } from './document-suggestion';
  import { settle } from './work-motion';
  import './work-views.css';
  import { guardDecisions } from './decision-guard';
  import { visibleParts } from './hidden-text';
  import type { ChannelPage, Message } from './types';

  // El borrador y su historial se guardan en el almacenamiento local de esta conversación.
  let { page, channelId, botId, onclose }: { page: ChannelPage; channelId: string; botId?: string; onclose: () => void } = $props();
  // Se parte de la página al abrir la revisión; ChannelPages recrea el componente por página.
  const storageKey = draftStorageKey(channelId, untrack(() => page.id));
  const stored = (key: string) => anyVersionDraft(unsavedDraft(key) ?? draftStorage(() => globalThis.localStorage, key, documentDraftShape).read(), page);
  const slots = untrack(() => draftSlots(() => globalThis.localStorage, storageKey, page.version, (key) => {
    const found = stored(key);
    if (!found) return 'none';
    return found.baseVersion === page.version ? (hasOwnWork(found) ? 'same' : 'blank') : hasOwnWork(found) ? 'other' : 'none';
  }, documentDraftShape, unsavedKeys()));
  // Una versión nueva de la página no borra los borradores de las anteriores: siguen en su sitio y se ofrecen.
  let olderKeys = $state(slots.others);
  let openKey = $state(slots.home);
  let olderSeen = $state(false);
  let vanished = $state(false);
  const older = $derived.by(() => {
    if (openKey !== slots.home) return { page: page.version, open: true, drafts: [{ key: openKey, version: draft.baseVersion }] };
    if (olderSeen || !olderKeys.length) return undefined;
    return { page: page.version, open: false, drafts: olderKeys.map((key) => ({ key, version: untrack(() => stored(key))?.baseVersion })) };
  });
  const keeper = draftKeeper<DocumentDraft>({
    getStorage: () => globalThis.localStorage, shape: documentDraftShape,
    get: () => draft, set: (next) => (draft = next), show: (next) => (view = next),
    open: (raw, key) => (key === slots.home ? null : anyVersionDraft(raw, page)) ?? restoreDraft(raw, page),
    parse: (raw) => anyVersionDraft(raw, page), merge: keepBoth, count: (item) => item.history.length,
  });
  let draft: DocumentDraft = $state(untrack(() => keeper.load(slots.home)));
  let view = $state(keeper.view());
  untrack(() => keeper.begin());
  // Lo que se teclea se guarda al parar un instante, y también al cerrar la vista, recargar u ocultar
  // la ventana; lo demás (comentar, aceptar, volver a una versión), en el acto.
  let typing = false;
  let waiting: ReturnType<typeof setTimeout> | undefined;
  /** Sin pausas tampoco se espera más de esto: tecleando seguido, el instante no llegaría nunca. */
  const MAX_UNSAVED_MS = 1500;
  let waitingSince = 0;
  function flush() {
    waitingSince = 0;
    clearTimeout(waiting);
    waiting = undefined;
    keeper.persist();
  }
  $effect(() => {
    void draft;
    if (typing) {
      untrack(keeper.touch);
      clearTimeout(waiting);
      waitingSince ||= Date.now();
      waiting = setTimeout(flush, Math.max(0, Math.min(250, waitingSince + MAX_UNSAVED_MS - Date.now())));
    }
    else untrack(flush);
    typing = false;
  });
  $effect(() => {
    const hidden = () => { if (document.visibilityState === 'hidden') flush(); };
    document.addEventListener('visibilitychange', hidden);
    const stop = keeper.listen();
    return () => {
      document.removeEventListener('visibilitychange', hidden);
      clearTimeout(waiting);
      stop();
    };
  });
  function openDraft(key: string) {
    // Con algo sin guardar no se cambia: el aviso dice qué hay que resolver antes.
    if (!keeper.leave('switch')) return;
    vanished = key !== slots.home && !stored(key);
    if (vanished) { olderKeys = olderKeys.filter((item) => item !== key); return; }
    draft = keeper.load(key);
    openKey = key;
    keeper.begin();
    replyIds = [];
    offered = choices = null;
    sent = sendError = notice = proposalNotice = historyNotice = askNotice = '';
    void focusAfterChange(() => heading);
  }
  function discardOlder(key: string) {
    forgetUnsaved(key);
    removeDraft(() => globalThis.localStorage, key);
    olderKeys = olderKeys.filter((item) => item !== key);
    keeper.refresh();
    void focusAfterChange(() => heading);
  }
  let editor: DocumentEditorElement | undefined = $state();
  /** «Leer» enseña el documento limpio; «Escribir», el mismo texto con sus herramientas. */
  let reading = $state(false);
  let paper: DocumentEditor | undefined = $state();
  let heading: HTMLElement | undefined = $state();
  let proposalHeading: HTMLElement | undefined = $state();
  let historyHeading: HTMLElement | undefined = $state();
  let root: HTMLElement | undefined = $state();
  let note = $state('');

  // Con teclado, el botón pulsado suele desaparecer al cambiar la vista («Revisar», «Traer la
  // respuesta», «Aceptar», «Volver a esta versión»): el foco pasa a donde sigue el trabajo
  // en vez de perderse en el `body`.
  async function focusAfterChange(target: () => HTMLElement | null | undefined) {
    await tick();
    target()?.focus();
  }
  /** Escrito por la persona, sin página publicada detrás. */
  const own = $derived(page.version === 0);
  // Un borrador propio se abre para escribir: el cursor ya está en el texto. Con el foco en el
  // título, lo primero que se tecleaba se perdía y el espacio bajaba la página (#1668).
  onMount(() => {
    if (!own || !editor) { heading?.focus(); return; }
    editor.focus({ preventScroll: true });
    editor.setSelectionRange(draft.markdown.length, draft.markdown.length);
  });
  let notice = $state('');

  function edit(markdown: string, change?: { from: number; to: number; insert: string }) {
    typing = true;
    draft = editDraft(draft, markdown, change);
  }

  /** Comentario escrito junto a la selección. */
  function commentOn(start: number, end: number, text: string): boolean {
    const next = addComment(draft, start, end, text);
    if (next === draft) return false;
    draft = next;
    notice = '';
    return true;
  }

  // «Pedir un cambio al bot» deja la petición en el compositor del canal, como hace «Te necesita»: no
  // envía nada y, si allí ya hay algo a medias, no lo toca.
  const askInChat = (code: string) => !!store.draftOf(channelId)?.text.includes(code);
  /** Referencia corta y sin letras que se confundan, para reconocer la respuesta en el chat. */
  const newCode = () => `D-${[...crypto.getRandomValues(new Uint8Array(6))].map((byte) => 'ABCDEFGHJKMNPQRSTUVWXYZ23456789'[byte % 31]).join('')}`;
  function askChange(start: number, end: number, request: string): string | null {
    const code = newCode();
    const message = changeRequest({ pageTitle: page.title, baseVersion: draft.baseVersion, code }, draft.markdown.slice(start, end), request);
    if (composerBusy(store.draftOf(channelId), store.drafts[channelId]?.length ?? 0, store.hasPendingClipboardPaste(channelId), message)) {
      return 'En el chat ya tienes algo a medias: no lo he tocado. Envíalo o bórralo y vuelve a intentarlo.';
    }
    const tooLarge = reviewTooLarge(message);
    if (tooLarge) return tooLarge;
    store.setDraft(channelId, message);
    draft = addAsk(draft, { code, start, end, request });
    askNotice = '';
    return null;
  }

  // La respuesta vuelve al documento cuando la persona lo pide, y entra como un cambio por decidir.
  const SHARED_REPLY = 'El bot contestó de una vez a varios mensajes seguidos. Comprueba que esto es lo que pediste antes de aceptarlo.';
  let fetchingAsk = $state('');
  let askNotice = $state('');
  /** Varias respuestas posibles (la petición se envió dos veces o contestó más de un bot): elige la persona. */
  let choices = $state<{ code: string; answers: AskAnswer<Message>[] } | null>(null);
  /** A quién se pidió: el bot de este chat o, en un grupo, el único al que se menciona. */
  function askedTo(text: string): string | undefined {
    if (botId) return botId;
    const names = new Set(mentionParts(text.split('\n').filter((line) => !/^\s*>/.test(line)).join('\n'), store.bots.map((bot) => bot.name))
      .filter((part) => part.mention).map((part) => part.text.replace(/^@/, '').toLowerCase()));
    return names.size === 1 ? store.bots.find((bot) => names.has(bot.name.toLowerCase()))?.id : undefined;
  }
  const botName = (message: Message) => (message.author.kind === 'bot' ? store.botById(message.author.bot_id)?.name : undefined) ?? 'Bot';
  /** Mover el foco solo si la persona sigue donde pulsó: si está escribiendo, se le avisa y ya irá. */
  const stillAt = (place: Element | null) => !!place && place !== document.body && document.activeElement === place;
  async function fetchAsk(code: string) {
    if (fetchingAsk) return;
    const pressed = document.activeElement;
    fetchingAsk = code;
    askNotice = '';
    choices = null;
    try {
      const { messages } = await api.channelHistory(channelId, 100);
      const found = replyForAsk(messages, code, askedTo);
      if (found.state !== 'ready') {
        askNotice = found.state === 'waiting' ? 'El bot aún no ha respondido a esta petición. Espera a que termine y vuelve a intentarlo.'
          : askInChat(code) ? 'La petición sigue escrita en el chat, sin enviar.' : 'No encuentro esta petición entre los últimos mensajes del chat. ¿La has enviado?';
      } else if (found.answers.length > 1 || unsure(found.answers[0])) {
        choices = { code, answers: found.answers };
        askNotice = found.answers.length > 1 ? 'Hay varias respuestas a esta petición. Elige cuál quieres traer.' : UNSURE_REPLY;
      } else bring(code, found.answers[0], stillAt(pressed));
    } catch (e) {
      askNotice = `No se ha podido leer el chat del canal: ${String(e)}`;
    } finally {
      fetchingAsk = '';
    }
  }
  const UNSURE_REPLY = 'No mencionaste a ningún bot, así que esta respuesta puede ser a otro mensaje del grupo. Mírala antes de traerla.';
  /** En un grupo, sin mención y con varios mensajes juntos, la respuesta puede ser de otro bot a otra pregunta. */
  const unsure = ({ shared, addressed }: AskAnswer<Message>) => shared && !addressed;
  function bring(code: string, { reply, shared }: AskAnswer<Message>, follow: boolean) {
    choices = null;
    const { text, loose, more } = extractFragment(reply.text);
    const loaded = loadAskReply(saveVersion(draft, 'Antes de traer un cambio pedido al bot'), code, text);
    if (loaded.outcome === 'overlap') {
      askNotice = 'En ese fragmento ya hay un cambio por decidir. Acéptalo o recházalo y vuelve a traer la respuesta.';
      return;
    }
    draft = loaded.draft;
    if (loaded.outcome === 'same') askNotice = 'El bot ha dejado el fragmento como estaba: no hay nada que cambiar.';
    else if (loaded.outcome === 'stale') {
      askNotice = 'El fragmento ha cambiado desde que lo pediste, así que la respuesta no se aplica. La tienes abajo, en «Propuesta del bot».';
    } else {
      askNotice = [!follow && 'Ha llegado la respuesta del bot. Pulsa F8 para verla.', shared && SHARED_REPLY,
        loose && 'La respuesta no venía en un bloque: comprueba que no traiga frases de más antes de aceptarla.',
        more && 'La respuesta traía más texto o más bloques, además de este: míralos en el chat por si falta algo.'].filter(Boolean).join(' ');
      if (!follow) return;
      reading = false;
      void focusAfterChange(() => { paper?.showSuggestion(loaded.first); return null; });
    }
  }

  function comment() {
    const start = editor?.selectionStart ?? 0;
    const end = editor?.selectionEnd ?? 0;
    const next = addComment(draft, start, end, note);
    if (next === draft) {
      notice = start === end ? 'Selecciona un texto del borrador para comentarlo.' : 'Escribe una nota y selecciona un texto.';
      return;
    }
    draft = next;
    note = '';
    notice = '';
  }

  function reanchor(id: number) {
    const start = editor?.selectionStart ?? 0;
    const end = editor?.selectionEnd ?? 0;
    const next = reanchorComment(draft, id, start, end);
    if (next === draft) {
      notice = 'Selecciona un fragmento vigente del borrador para reanclar el comentario.';
      return;
    }
    draft = reanchorComment(saveVersion(draft, 'Antes de reanclar un comentario'), id, start, end);
    notice = 'Comentario reanclado al texto seleccionado.';
  }

  // El canal de origen queda ligado al abrir la página; el editor no puede redirigir el envío.
  const sender = createReviewSender(api.sendMessage, channelId, () => newClientId());
  let sending = $state(false);
  let sent = $state('');
  let sendError = $state('');
  let exporting = $state(false);
  let exportMenu: HTMLDetailsElement | undefined = $state();
  /** Elegida una opción, el menú se recoge y el foco queda en su botón. */
  function fromMenu(run: () => unknown) {
    if (exportMenu?.open) { exportMenu.open = false; exportMenu.querySelector('summary')?.focus(); }
    void run();
  }
  let exportNotice = $state('');
  let exportError = $state('');
  let exportedFile: { path: string; format: 'DOCX' | 'PDF' } | null = $state(null);
  let exportedPair: { docx: string; pdf: string } | null = $state(null);
  let templateDialog = $state(false);
  let selectedTemplate = $state('informe');
  const reportTemplates = [
    { id: 'informe', name: 'Informe', sections: ['Resumen', 'Análisis', 'Conclusiones'], footer: 'Informe preparado desde la revisión indicada.' },
    { id: 'ejecutivo', name: 'Resumen ejecutivo', sections: ['Resumen ejecutivo', 'Hallazgos', 'Acciones'], footer: 'Resumen ejecutivo · OmaBOT' },
  ];
  const currentTemplate = $derived(reportTemplates.find((item) => item.id === selectedTemplate) ?? reportTemplates[0]);

  async function exportTemplatedReport() {
    if (!botId) return;
    exporting = true;
    templateDialog = false;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      // Congela una sola revisión; el DOCX queda disponible aunque falle el PDF.
      const inputs = reportExportInputs({ botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown, comments: draft.comments });
      const result = await api.exportOfficeReportTemplate({
        ...inputs.pdf,
        template: { sections: currentTemplate.sections, footer: currentTemplate.footer },
      });
      if (result.pdf && result.docx.source === 'workspace' && result.pdf.source === 'workspace') {
        exportedPair = { docx: result.docx.path, pdf: result.pdf.path };
      } else if (result.docx.source === 'workspace') {
        exportedFile = { path: result.docx.path, format: 'DOCX' };
      }
      exportNotice = result.pdf
        ? `DOCX y PDF de la revisión ${inputs.pdf.revision} guardados con «${currentTemplate.name}» en la Biblioteca.${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`
        : `DOCX de la revisión ${inputs.pdf.revision} guardado con «${currentTemplate.name}» en la Biblioteca; no se generó el PDF.${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `No se guardó la pareja DOCX/PDF. El borrador sigue intacto. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function exportReport(format: 'DOCX' | 'PDF') {
    if (!botId) return;
    exporting = true;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      const inputs = reportExportInputs({
        botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown,
        comments: draft.comments,
      });
      const result = format === 'DOCX'
        ? await api.exportOfficeReportDocx(inputs.docx)
        : await api.exportOfficeReportPdf(inputs.pdf);
      if (result.file.source === 'workspace') exportedFile = { path: result.file.path, format };
      exportNotice = `${format} guardado en la Biblioteca: ${result.name}${result.warnings.length ? ` ${result.warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `No se ha exportado el ${format}; no se ha guardado un archivo parcial. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function exportPairedReport() {
    if (!botId) return;
    exporting = true;
    exportNotice = '';
    exportError = '';
    exportedFile = null;
    exportedPair = null;
    try {
      // Ambas peticiones salen de una sola instantánea del borrador y comparten revisión y fuentes.
      const inputs = reportExportInputs({
        botId, title: page.title, revision: draft.baseVersion, markdown: draft.markdown,
        comments: draft.comments,
      });
      const docx = await api.exportOfficeReportDocx(inputs.docx);
      const pdf = await api.exportOfficeReportPdf(inputs.pdf);
      if (docx.file.source === 'workspace' && pdf.file.source === 'workspace') {
        exportedPair = { docx: docx.file.path, pdf: pdf.file.path };
      }
      const warnings = [...docx.warnings, ...pdf.warnings];
      exportNotice = `DOCX y PDF de la revisión ${inputs.docx.revision} guardados en la Biblioteca: ${docx.name} y ${pdf.name}${warnings.length ? ` ${warnings.join(' ')}` : ''}`;
    } catch (e) {
      exportError = `La pareja DOCX/PDF no se ha completado. Si el primer formato llegó a guardarse, conserva su versión; vuelve a generar ambos desde la revisión actual. ${String(e)}`;
    } finally {
      exporting = false;
    }
  }

  async function openPairedFile(format: 'DOCX' | 'PDF') {
    if (!botId || !exportedPair) return;
    const path = format === 'DOCX' ? exportedPair.docx : exportedPair.pdf;
    try {
      await api.openBotLibraryFile(botId, { source: 'workspace', path });
    } catch (e) {
      exportError = `El ${format} está guardado, pero no se pudo abrir: ${String(e)}`;
    }
  }

  async function openExport() {
    if (!botId || !exportedFile) return;
    try {
      await api.openBotLibraryFile(botId, { source: 'workspace', path: exportedFile.path });
    } catch (e) {
      exportError = `El ${exportedFile.format} está guardado, pero no se pudo abrir: ${String(e)}`;
    }
  }

  async function sendReview() {
    sending = true;
    sent = '';
    sendError = '';
    offered = null;
    const markdown = draft.markdown;
    const context = { channelId, pageTitle: page.title };
    const result = await sender.send(
      reviewMessage(draft, context),
      reviewPayloadBytes(draft, context),
    );
    sending = sender.sending;
    if (result.ok) {
      draft = saveVersion(markSent(draft, markdown), 'Tras enviar la revisión al chat');
      replyIds = expectedReplies(result.accepted);
      sentId = result.accepted.message_id;
      sent = result.accepted.delivery === 'queued'
        ? 'Revisión enviada: espera en la cola del chat del canal.'
        : 'Revisión enviada al chat del canal.';
    } else {
      sendError = result.error;
    }
  }

  // Propuesta del bot (corte 3): se revisa como cambios marcados y lo aceptado solo
  // cambia este borrador local.
  // Ids de las respuestas al último envío: solo esas se ofrecen como propuesta.
  let replyIds: string[] = $state([]);
  let sentId = '';
  let pasted = $state('');
  let fetching = $state(false);
  let proposalNotice = $state('');
  /** Respuesta que quizá no es a esta revisión: la persona decide si la trae. */
  let offered = $state.raw<Message | null>(null);

  function review(text: string, follow = true) {
    withVersion('Antes de cargar la propuesta del bot', (current) => loadProposal(current, extractProposal(text)));
    const count = draft.proposal?.hunks.length ?? 0;
    proposalNotice = !count ? 'La propuesta coincide con el texto enviado: no hay cambios que revisar.'
      : follow ? '' : 'Ha llegado la propuesta del bot. Con el cursor en el documento, F8 lleva al primer cambio.';
    if (follow) void focusAfterChange(() => proposalHeading);
  }

  function decideHunk(id: number, label: string, change: (current: DocumentDraft) => DocumentDraft) {
    const hunk = draft.proposal?.hunks.find((item) => item.id === id);
    const { start = 0, inserted = '' } = hunk ?? {};
    withVersion(label, change);
    // Lo aceptado se enseña un momento donde ha caído, en el papel.
    if (draft.proposal?.hunks.find((item) => item.id === id)?.status === 'accepted') showFresh(start, inserted.length);
    void focusAfterChange(() => root?.querySelector<HTMLElement>(`#hunk-status-${id}`))
      .then(() => settle(root?.querySelector(`#hunk-status-${id}`)?.closest('li')));
  }

  /** Decisión tomada en el propio documento: el foco lo lleva el editor al cambio siguiente. */
  function decideInPlace(id: number, accept: boolean) {
    const hunk = draft.proposal?.hunks.find((item) => item.id === id);
    withVersion(`Antes de ${accept ? 'aceptar' : 'rechazar'} el cambio ${id}`, (current) => (accept ? acceptHunk : rejectHunk)(current, id));
    if (accept && hunk) showFresh(hunk.start, hunk.inserted.length);
    askNotice = '';
    decided = `Cambio ${id} ${accept ? 'aceptado' : 'rechazado'}. ${pendingCount === 1 ? 'Queda 1 por decidir.' : pendingCount ? `Quedan ${pendingCount} por decidir.` : 'No queda ninguno por decidir.'}`;
  }
  let decided = $state('');

  function reviewPasted() {
    if (!pasted.trim()) {
      proposalNotice = 'Pega la versión del bot para revisarla.';
      return;
    }
    review(pasted);
    pasted = '';
  }

  async function fetchReply() {
    if (fetching || !replyIds.length) return;
    const pressed = document.activeElement;
    fetching = true;
    proposalNotice = '';
    try {
      const { messages } = await api.channelHistory(channelId, 100);
      const reply = replyForReview(messages, replyIds);
      const joined = reply ? null : replyToMessage(messages, sentId, botId);
      offered = null;
      if (reply) review(reply.text, stillAt(pressed));
      else if (joined && unsure(joined)) {
        offered = joined.reply;
        proposalNotice = UNSURE_REPLY;
      }
      else if (joined) {
        review(joined.reply.text, stillAt(pressed));
        if (joined.shared && draft.proposal?.hunks.length) proposalNotice = `${SHARED_REPLY} ${proposalNotice}`.trim();
      }
      else proposalNotice = 'El bot aún no ha respondido a esta revisión. Espera a que termine y vuelve a intentarlo.';
    } catch (e) {
      proposalNotice = `No se ha podido leer el chat del canal: ${String(e)}`;
    } finally {
      fetching = false;
    }
  }

  /** Una línea para reconocer un texto largo; no sirve para decidir sobre él. */
  const brief = (text: string) => { const line = text.trim().replace(/\s+/g, ' '); return line.length > 110 ? `${line.slice(0, 110)}…` : line; };
  const statusLabel = { pending: 'Pendiente', accepted: 'Aceptado', rejected: 'Rechazado', conflict: 'En conflicto' };
  let pendingCount = $derived(draft.proposal?.hunks.filter((hunk) => hunk.status === 'pending').length ?? 0);

  // Historial local (corte 4): se guarda una versión antes de cada paso que cambia mucho
  // el borrador, y a mano. Vive en memoria con el borrador y se descarta al cerrar.
  let historyNotice = $state('');

  /** Guarda el estado actual con `label` y luego aplica `change`. */
  function withVersion(label: string, change: (current: DocumentDraft) => DocumentDraft) {
    draft = change(saveVersion(draft, label));
  }

  function saveNow() {
    const next = saveVersion(draft, 'Guardada a mano');
    const same = next === draft;
    draft = next;
    keeper.persist();
    historyNotice = ['failed', 'partial', 'conflict'].includes(view.state) ? 'La versión está en el historial, pero no se ha podido guardar en este equipo.'
      : same ? 'No hay cambios desde la última versión guardada.' : 'Versión guardada.';
  }

  function restore(id: number) {
    const label = draft.history.find((version) => version.id === id)?.label ?? '';
    draft = restoreVersion(draft, id);
    proposalNotice = '';
    historyNotice = `Has vuelto a «${label}». El estado anterior queda guardado en el historial.`;
    void focusAfterChange(() => historyHeading);
  }

  const timeFormat = new Intl.DateTimeFormat('es-ES', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  let versions = $derived([...draft.history].reverse());

  // Marcas bajo el texto: comentarios, cambios pendientes del bot y lo que se acaba de incorporar.
  let activeComment = $state<number | null>(null);
  let fresh = $state<{ start: number; end: number } | null>(null);
  let freshTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(freshTimer));
  function showFresh(start: number, length: number) {
    clearTimeout(freshTimer);
    fresh = length ? { start, end: start + length } : null;
    freshTimer = setTimeout(() => (fresh = null), 1600);
  }
  const ranges = $derived<MarkRange[]>([
    ...draft.comments.filter((item) => !item.stale).map((item): MarkRange => ({ start: item.start, end: item.start + item.quote.length, id: item.id, kind: 'comment' })),
    ...(draft.asks ?? []).filter((ask) => !ask.stale).map((ask): MarkRange => ({ start: ask.start, end: ask.start + ask.quote.length, kind: 'ask' })),
    ...(fresh ? [{ ...fresh, kind: 'fresh' } as MarkRange] : []),
  ]);

  const suggestions = $derived((draft.proposal?.hunks ?? []).filter((hunk) => hunk.status === 'pending')
    .map(({ id, start, removed, inserted }) => ({ id, start, removed, inserted })));

  // Con sitio, cada tarjeta va al margen a la altura de su texto y una línea la une a él.
  let desk: HTMLElement | undefined = $state();
  let cards: HTMLElement | undefined = $state();
  let wide = $state(false);
  let tops = $state(new Map<number, number>());
  let marginHeight = $state(0);
  let link = $state('');
  function layoutMargin() {
    wide = !reading && (desk?.clientWidth ?? 0) >= 780;
    if (!wide || !desk || !editor || !cards) { tops = new Map(); link = ''; marginHeight = 0; return; }
    const base = cards.getBoundingClientRect().top;
    const found = [...cards.querySelectorAll<HTMLElement>(':scope > li')].map((el) => {
      const id = Number(el.dataset.comment);
      const mark = marksOf(editor, id)[0];
      return { id, height: el.offsetHeight, target: mark ? mark.getBoundingClientRect().top - base - 10 : Number.MAX_SAFE_INTEGER };
    });
    // Lo desfasado no tiene texto al que arrimarse: va al final de la columna.
    const last = Math.max(0, ...found.filter((card) => card.target < Number.MAX_SAFE_INTEGER).map((card) => card.target));
    for (const card of found) if (card.target === Number.MAX_SAFE_INTEGER) card.target = last + 1;
    tops = stackCards(found);
    marginHeight = Math.max(0, ...found.map((card) => (tops.get(card.id) ?? 0) + card.height));
    link = connector(base);
  }
  /** Del final del texto marcado a su tarjeta, por el borde del papel. */
  function connector(base: number): string {
    const id = activeComment;
    const marks = id === null ? undefined : marksOf(editor, id);
    const top = id === null ? undefined : tops.get(id);
    if (!marks?.length || top === undefined || !desk || !cards) return '';
    const box = desk.getBoundingClientRect();
    const rects = marks[marks.length - 1].getClientRects();
    const end = rects[rects.length - 1];
    if (!end) return '';
    const card = cards.getBoundingClientRect();
    const y = end.bottom - box.top + 1;
    const edge = card.left - box.left - 18;
    return `M${end.right - box.left} ${y}H${edge}L${card.left - box.left} ${base - box.top + top + 20}`;
  }
  $effect(() => {
    void ranges;
    void draft.comments.length;
    void activeComment;
    void reading;
    void tick().then(layoutMargin);
  });
  // Señalar un comentario solo cambia el tono de su marca: no hace falta repintar el texto.
  $effect(() => {
    void ranges;
    const id = activeComment;
    void tick().then(() => {
      for (const mark of editor?.querySelectorAll('mark.active') ?? []) mark.classList.remove('active');
      if (id !== null) for (const mark of marksOf(editor, id)) mark.classList.add('active');
    });
  });
  $effect(() => {
    if (!desk || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => untrack(layoutMargin));
    observer.observe(desk);
    return () => observer.disconnect();
  });
  function goToText(start: number, length: number) {
    editor?.focus({ preventScroll: true });
    editor?.setSelectionRange(start, start + length);
    const id = activeComment;
    void tick().then(() => { if (id !== null) marksOf(editor, id)[0]?.scrollIntoView?.({ block: 'center' }); });
  }
</script>

{#snippet seen(text: string)}{#each visibleParts(text) as part}{#if part.hidden}<mark class="hidden-char" title="Carácter que no se ve en el texto">{part.text}</mark>{:else}{part.text}{/if}{/each}{/snippet}

<section class="draft wv" aria-labelledby="document-draft-heading" bind:this={root}>
  <div class="draft-header">
    <div>
      <h3 id="document-draft-heading" tabindex="-1" bind:this={heading}>Revisar «{page.title}»</h3>
      <p class="hint">{own ? t('draft.own', {}, $language) : `Borrador local sobre la versión ${draft.baseVersion}. Se guarda solo en este equipo; nada se publica.`}</p>
    </div>
    <button class="btn quiet" type="button" onclick={() => { if (keeper.leave('close')) onclose(); }}>Cerrar revisión</button>
  </div>
  <DraftNotices {view} {older} {vanished} onmine={() => keeper.settle(true)} ontheirs={() => keeper.settle(false)} onsave={() => keeper.persist(true)} onleave={onclose}
    onresume={openDraft} onnew={() => { if (openKey === slots.home) { olderSeen = true; void focusAfterChange(() => heading); } else openDraft(slots.home); }} ondiscard={discardOlder} />

  <div class="bar" role="group" aria-label="Acciones del documento">
    <button id="send-review-button" class="btn primary" type="button" onclick={sendReview} disabled={sending} aria-busy={sending}>
      {sending ? 'Enviando…' : sendError ? 'Reintentar envío' : 'Enviar cambios al chat'}
    </button>
    <details class="export" bind:this={exportMenu} onfocusout={(event) => { if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget as Node)) exportMenu!.open = false; }}
      onkeydown={(event) => { if (event.key === 'Escape' && exportMenu?.open) { event.stopPropagation(); exportMenu.open = false; exportMenu.querySelector('summary')?.focus(); } }}>
      <summary class="btn quiet">Exportar</summary>
      <div class="menu">
        <button class="btn quiet" type="button" onclick={() => fromMenu(() => { templateDialog = true; })} disabled={exporting || !botId}>
          Exportar con plantilla…
        </button>
        <button class="btn quiet" type="button" onclick={() => fromMenu(exportPairedReport)} disabled={exporting || !botId} aria-busy={exporting}>
          {exporting ? 'Exportando…' : 'Exportar revisión a DOCX y PDF'}
        </button>
        <button class="btn quiet" type="button" onclick={() => fromMenu(() => exportReport('DOCX'))} disabled={exporting || !botId} aria-busy={exporting}>
          {exporting ? 'Exportando…' : 'Exportar revisión a DOCX'}
        </button>
        <button class="btn quiet" type="button" onclick={() => fromMenu(() => exportReport('PDF'))} disabled={exporting || !botId} aria-busy={exporting}>
          {exporting ? 'Exportando…' : 'Exportar revisión a PDF'}
        </button>
        <p class="hint">El DOCX incluye los comentarios de revisión. El PDF se exporta sin comentarios.</p>
        {#if !botId}<p class="hint">La exportación a la Biblioteca está disponible en canales directos con un bot.</p>{/if}
      </div>
    </details>
    {#if exportedFile}<button class="btn" type="button" onclick={openExport}>Abrir {exportedFile.format}</button>{/if}
    {#if exportedPair}
      <button class="btn" type="button" onclick={() => openPairedFile('DOCX')}>Abrir DOCX</button>
      <button class="btn" type="button" onclick={() => openPairedFile('PDF')}>Abrir PDF</button>
    {/if}
    <div class="views" role="group" aria-label="Vista del documento">
      <button type="button" aria-pressed={!reading} onclick={() => (reading = false)}>Escribir</button>
      <button type="button" aria-pressed={reading} onclick={() => (reading = true)}>Leer</button>
    </div>
    <span class="grow meta">{draft.comments.length} {draft.comments.length === 1 ? 'comentario' : 'comentarios'}{pendingCount ? ` · ${pendingCount} por decidir` : ''}</span>
  </div>
  {#if exportNotice}<p class="notice" role="status">{exportNotice}</p>{/if}
  {#if exportError}<p class="notice bad" role="alert">{exportError}</p>{/if}
  {#if sent}<p class="notice" role="status">{sent}</p>{/if}
  {#if sendError}<p class="notice bad" role="alert">{sendError}</p>{/if}
  {#if draft.asks?.length || askNotice}
    <section class="asks" aria-label="Peticiones al bot">
      {#each draft.asks ?? [] as ask (ask.code)}
        <div class="ask">
          <p><strong>{ask.request}</strong> <span class="meta">sobre «{ask.quote.trim().slice(0, 60)}{ask.quote.trim().length > 60 ? '…' : ''}»{ask.stale ? ' · el fragmento ha cambiado después' : ''}</span></p>
          <div class="send">
            {#if askInChat(ask.code)}
              <button class="btn" type="button" onclick={() => (store.pagesChannel = null)}>Ir al chat</button>
            {:else}
              <button class="btn" type="button" onclick={() => fetchAsk(ask.code)} aria-disabled={!!fetchingAsk} aria-busy={fetchingAsk === ask.code}>
                {fetchingAsk === ask.code ? 'Buscando…' : 'Traer la respuesta'}
              </button>
            {/if}
            <button class="btn quiet" type="button" aria-label={`Olvidar la petición: ${ask.request}`} onclick={() => (draft = removeAsk(draft, ask.code))}>Olvidar</button>
          </div>
          {#if askInChat(ask.code)}<p class="meta" role="status">Petición escrita en el chat. No se ha enviado nada: revísala y envíala tú.</p>{/if}
        </div>
      {/each}
      {#if askNotice}<p role="status">{askNotice}</p>{/if}
      {#if choices}
        {@const { code, answers } = choices}
        <ul class="choices" aria-label="Respuestas a la petición">
          {#each answers as answer (answer.reply.id)}
            <li>
              <p><strong>{botName(answer.reply)}</strong> <span class="meta">{timeFormat.format(answer.reply.created_at_ms)}</span> {brief(extractFragment(answer.reply.text).text)}</p>
              <button class="btn" type="button" onclick={() => bring(code, answer, true)}>Traer esta</button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
  {#if templateDialog}
    <section class="proposal template appear" aria-labelledby="report-template-heading">
      <h4 id="report-template-heading">Elegir plantilla de informe</h4>
      <label for="report-template">Plantilla</label>
      <select id="report-template" bind:value={selectedTemplate}>
        {#each reportTemplates as template (template.id)}<option value={template.id}>{template.name}</option>{/each}
      </select>
      <div class="preview" aria-live="polite">
        <strong>Vista previa</strong>
        <p>{page.title} · revisión {exportRevision(draft.baseVersion)}</p>
        <ol>{#each currentTemplate.sections as section}<li>{section}</li>{/each}</ol>
        <p>{currentTemplate.footer}</p>
        <p>Contenido: {draft.markdown.slice(0, 180)}{draft.markdown.length > 180 ? '…' : ''}</p>
      </div>
      <div class="send">
        <button class="btn" type="button" onclick={() => { templateDialog = false; }}>Cancelar</button>
        <button class="btn primary" type="button" onclick={exportTemplatedReport} disabled={exporting || !botId} aria-busy={exporting}>
          Exportar DOCX y PDF
        </button>
      </div>
    </section>
  {/if}

  <div class="desk" class:reading class:wide={wide && !reading} bind:this={desk}>
    <div class="paper">
      <label class="sr-only" id="document-draft-label" for="document-draft-text">Markdown del borrador</label>
      <DocumentEditor bind:this={paper} value={draft.markdown} {ranges} {suggestions} {reading} label="document-draft-label" bind:element={editor}
        onchange={edit} oncomment={commentOn} onask={askChange} ondecide={decideInPlace} />
      <p class="sr-only" role="status">{decided}</p>
    </div>
    <div class="margin" hidden={reading}>
      <div class="add">
        <label for="document-draft-note">Nota sobre el texto seleccionado</label>
        <input id="document-draft-note" type="text" placeholder="Selecciona un texto y anota…" bind:value={note} />
        <button class="btn" type="button" onclick={comment}>Comentar selección</button>
        {#if notice}<p class="hint" role="status">{notice}</p>{/if}
      </div>
      {#if draft.comments.length}
        <ul class="comments" aria-label="Comentarios del borrador" bind:this={cards} style:height={wide ? `${marginHeight}px` : undefined}>
          {#each draft.comments as item (item.id)}
            <li class:stale={item.stale} class:active={activeComment === item.id} data-comment={item.id}
              style:transform={wide ? `translateY(${tops.get(item.id) ?? 0}px)` : undefined}
              onpointerenter={() => (activeComment = item.id)} onpointerleave={() => (activeComment = null)}
              onfocusin={() => (activeComment = item.id)} onfocusout={() => (activeComment = null)}>
              <blockquote>{item.quote}</blockquote>
              <p>{item.note}</p>
              {#if item.stale}<p class="meta">Desfasado: el texto comentado ya no está.</p>
              {:else if item.occurrence}<p class="meta">Aparición {item.occurrence + 1}</p>{/if}
              <div class="send">
                {#if !item.stale}
                  <button class="btn quiet" type="button" onclick={() => goToText(item.start, item.quote.length)}>Ver en el texto</button>
                {/if}
                <button class="btn quiet" type="button"
                  onclick={() => withVersion('Antes de quitar un comentario', (current) => removeComment(current, item.id))}>
                  Quitar comentario
                </button>
                {#if item.stale}
                  <button class="btn quiet" type="button" onclick={() => reanchor(item.id)}>
                    Reanclar a la selección del borrador
                  </button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {:else}
        <p class="hint">Aún no hay comentarios.</p>
      {/if}
    </div>
    {#if link && !reading}<svg class="link" aria-hidden="true"><path d={link} /></svg>{/if}
  </div>

  <section class="proposal" aria-labelledby="document-proposal-heading">
    <h4 id="document-proposal-heading" tabindex="-1" bind:this={proposalHeading}>Propuesta del bot</h4>
    <p class="hint">
      Revisa cada cambio antes de incorporarlo: lo aceptado solo cambia este borrador; la página no se publica.
    </p>
    {#if !draft.proposal}
      <div class="send">
        <button class="btn" type="button" onclick={fetchReply} disabled={!replyIds.length} aria-disabled={fetching} aria-busy={fetching}>
          {fetching ? 'Buscando…' : 'Traer la respuesta del bot a esta revisión'}
        </button>
      </div>
      {#if offered}
        {@const message = offered}
        <ul class="choices" aria-label="Respuesta que quizá no es a esta revisión">
          <li>
            <p><strong>{botName(message)}</strong> <span class="meta">{timeFormat.format(message.created_at_ms)}</span> {brief(extractProposal(message.text))}</p>
            <button class="btn" type="button" onclick={() => { offered = null; review(message.text); }}>Traer esta</button>
          </li>
        </ul>
      {/if}
      {#if !replyIds.length}<p class="hint">Envía antes los cambios al chat para traer su respuesta.</p>{/if}
      <label for="document-proposal-text">O pega aquí la versión del bot</label>
      <textarea id="document-proposal-text" bind:value={pasted} rows="5"></textarea>
      <div class="send">
        <button class="btn" type="button" onclick={reviewPasted}>Revisar propuesta</button>
      </div>
    {:else}
      {#if draft.proposal.stale}
        <p role="alert">
          Has editado el borrador desde que lo enviaste: los cambios que tocan tus ediciones salen en conflicto
          y no se pueden aceptar.
        </p>
      {/if}
      <div class="send">
        {#if pendingCount}
          <button class="btn primary" type="button" title="Con el cursor en el documento, F8"
            onclick={() => { reading = false; void focusAfterChange(() => { paper?.showSuggestion(); return null; }); }}>Ver en el documento</button>
        {/if}
        <button class="btn" type="button" disabled={!pendingCount}
          onclick={() => withVersion('Antes de aceptar todos los pendientes', acceptAllHunks)}>
          Aceptar todos los pendientes ({pendingCount})
        </button>
        <button class="btn" type="button" disabled={!pendingCount}
          onclick={() => withVersion('Antes de rechazar todos los pendientes', rejectAllHunks)}>
          Rechazar todos los pendientes
        </button>
        <button class="btn" type="button"
          onclick={() => {
            withVersion('Antes de cerrar la propuesta', clearProposal);
            void focusAfterChange(() => proposalHeading);
          }}>Cerrar propuesta</button>
      </div>
      <p class="hint">Ctrl+Z no deshace un cambio aceptado. Para volver atrás, usa el «Historial del borrador», más abajo.</p>
      <ol class="hunks" aria-label="Cambios propuestos" use:guardDecisions>
        {#each draft.proposal.hunks as hunk (hunk.id)}
          <li class={hunk.status} data-decision={`${hunk.id} ${hunk.status}`}>
            <p class="meta" id="hunk-status-{hunk.id}" tabindex="-1">
              Cambio {hunk.id}: {statusLabel[hunk.status]}{#if hunk.inserted !== hunk.proposed} (editado){/if}
            </p>
            <!-- Entero y con lo que no se ve a la vista: también desde aquí se puede aceptar. -->
            <p class="brief">
              {#if hunk.removed.trim()}<del aria-label="Texto que se descarta">{@render seen(hunk.removed.trim())}</del>{/if}
              {#if hunk.inserted.trim()}<ins aria-label="Texto que se incorpora">{@render seen(hunk.inserted.trim())}</ins>{/if}
            </p>
            {#each changeNotes(hunk, hunk.status === 'pending' ? draft.markdown : undefined) as note (note)}<p class="warn">{@render seen(note)}</p>{/each}
            {#if hunk.status === 'conflict'}
              <p class="meta">Tu borrador cambió en esta zona: no se aplica para no pisar tus ediciones.</p>
            {/if}
            {#if hunk.status === 'pending' || hunk.status === 'conflict'}
              <details open={hunk.status === 'conflict'}>
                <summary>{hunk.status === 'pending' ? 'Retocar antes de aceptar' : 'Texto completo'}</summary>
                {#if hunk.status === 'pending'}
                  <label for="hunk-{hunk.id}">Texto que se incorpora</label>
                  <textarea id="hunk-{hunk.id}" rows="3" value={hunk.inserted}
                    oninput={(event) => (draft = editHunk(draft, hunk.id, event.currentTarget.value))}></textarea>
                {:else}<ins class="full">{hunk.inserted}</ins>{/if}
              </details>
            {/if}
            {#if hunk.status === 'pending' || hunk.status === 'conflict'}
              <div class="send">
                {#if hunk.status === 'pending'}
                  <button class="btn primary" type="button" aria-describedby="hunk-status-{hunk.id}"
                    onclick={() => decideHunk(hunk.id, `Antes de aceptar el cambio ${hunk.id}`, (current) => acceptHunk(current, hunk.id))}>
                    Aceptar
                  </button>
                {/if}
                <button class="btn" type="button" aria-describedby="hunk-status-{hunk.id}"
                  onclick={() => decideHunk(hunk.id, `Antes de rechazar el cambio ${hunk.id}`, (current) => rejectHunk(current, hunk.id))}>
                  Rechazar
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ol>
    {/if}
    {#if proposalNotice}<p role="status">{proposalNotice}</p>{/if}
  </section>

  <section class="history" aria-labelledby="document-history-heading">
    <h4 id="document-history-heading" tabindex="-1" bind:this={historyHeading}>Historial del borrador</h4>
    <p class="hint">
      Se guarda una versión antes de aceptar, rechazar o quitar algo, y al enviar al chat. Volver a una versión
      recupera su texto, sus comentarios y su propuesta; el estado actual queda guardado antes. Es solo local:
      no publica la página ni la guarda en la Biblioteca.
    </p>
    <div class="send">
      <button class="btn" type="button" onclick={saveNow}>Guardar versión</button>
    </div>
    {#if historyNotice}<p role="status">{historyNotice}</p>{/if}
    <ol class="versions" aria-label="Versiones guardadas">
      {#each versions as version (version.id)}
        {@const current = isCurrentVersion(draft, version.id)}
        <li class:current>
          <p>
            <strong id="document-version-{version.id}">{version.label}</strong>
            <span class="meta">
              · {timeFormat.format(version.at)} · {version.markdown.length} caracteres
              · {version.comments.length} {version.comments.length === 1 ? 'comentario' : 'comentarios'}
              {#if version.proposal}· con propuesta del bot{/if}
            </span>
          </p>
          {#if current}
            <p class="meta">Es el estado actual.</p>
          {:else}
            <button class="btn" type="button" aria-describedby="document-version-{version.id}"
              onclick={() => restore(version.id)}>Volver a esta versión</button>
          {/if}
        </li>
      {/each}
    </ol>
  </section>
</section>

<style>
  .draft { display: grid; gap: 14px; min-width: 0; max-width: 1080px; margin-inline: auto; font-weight: 500; }
  .draft-header { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: 8px 16px; }
  .draft-header > div { flex: 1 1 260px; min-width: 0; }
  h3 { margin: 0; font-size: 20px; font-weight: 700; color: var(--text-strong); overflow-wrap: anywhere; }
  h4 { margin: 0; font-size: 16px; font-weight: 700; color: var(--text-strong); }
  p { margin: 0; }
  .hint, .meta { font-weight: 500; color: var(--muted); font-size: 13px; line-height: 1.5; }
  .bar { position: sticky; top: -20px; z-index: 5; display: flex; align-items: center; flex-wrap: wrap; gap: 6px; padding: 7px 8px; border-radius: 14px; background: var(--surface); box-shadow: var(--edge), var(--lift-2); }
  .grow { margin-inline: auto 8px; }
  .export { position: relative; }
  .export summary { list-style: none; }
  .export summary::after { content: ''; width: 6px; height: 6px; margin: -3px 0 0 2px; border: solid currentColor; border-width: 0 1.5px 1.5px 0; transform: rotate(45deg); }
  .menu { position: absolute; top: calc(100% + 10px); left: 0; display: grid; gap: 2px; width: min(310px, 78vw); padding: 8px; border-radius: 14px; background: var(--surface); box-shadow: var(--edge), var(--lift-3); transform-origin: 20px 0; animation: wv-rise var(--t-2) var(--ease-out); }
  .menu .btn { justify-content: flex-start; }
  .menu .hint { padding: 4px 14px 6px; }
  .notice { padding: 10px 14px; border-radius: var(--r-2); background: var(--success-wash); color: var(--text-strong); font-size: 14px; overflow-wrap: anywhere; }
  .notice.bad { background: var(--error-wash); }

  .desk { position: relative; display: grid; gap: 18px; min-width: 0; }
  .desk.wide { grid-template-columns: minmax(0, 1fr) 264px; gap: 28px; }
  .paper { --pad-x: clamp(18px, 8cqi, 72px); --pad-y: clamp(52px, 7cqi, 72px); display: grid; min-width: 0; align-self: start; min-height: 560px; border-radius: 6px; background: var(--surface); box-shadow: var(--edge), var(--lift-3); }
  .paper:focus-within { box-shadow: 0 0 0 1px var(--control-line), var(--lift-3); }
  .draft { container-type: inline-size; }
  .margin[hidden] { display: none; }
  .views { display: flex; gap: 2px; padding: 3px; border-radius: 10px; background: var(--neutral-wash); }
  .views button { min-height: 32px; padding: 3px 12px; border: 0; border-radius: 8px; background: none; color: var(--muted); font-size: 13px; font-weight: 600; cursor: pointer; }
  .views button[aria-pressed='true'] { background: var(--neutral-tint); box-shadow: inset 0 0 0 1px var(--control-line); color: var(--text-strong); }
  .asks { display: grid; gap: 8px; padding: 10px 14px; border-radius: var(--r-2); background: color-mix(in srgb, var(--purple) 12%, transparent); font-size: 14px; color: var(--text-strong); }
  .ask { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 4px 14px; overflow-wrap: anywhere; }
  .ask > p:first-child { flex: 1 1 240px; min-width: 0; }
  .ask > .meta { flex-basis: 100%; }
  .link { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; pointer-events: none; }
  .link path { fill: none; stroke: var(--yellow); stroke-width: 1.5; stroke-linejoin: round; }

  .margin { display: grid; align-content: start; gap: 14px; min-width: 0; }
  .add { display: grid; justify-items: start; gap: 7px; font-size: 13px; color: var(--soft); }
  .add input { width: 100%; }
  .comments { position: relative; list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
  .comments li { min-width: 0; padding: 12px 14px 8px; border-radius: 14px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); color: var(--text-strong); font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .wide .comments li { position: absolute; inset: 0 0 auto; transition: transform var(--t-3) var(--ease-in-out), box-shadow var(--t-2); }
  .comments li.active { box-shadow: 0 0 0 1px var(--yellow), var(--lift-2); }
  .comments li.stale { background: var(--neutral-wash); box-shadow: none; }
  .comments .send { margin: 4px 0 0 -10px; gap: 0; }
  .comments .btn { min-height: 32px; padding: 4px 10px; font-size: 12.5px; }
  blockquote { display: -webkit-box; margin: 0 0 4px; color: var(--muted); font-size: 12.5px; white-space: pre-wrap; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }

  .proposal, .history { display: grid; gap: 10px; min-width: 0; margin-top: 14px; }
  .proposal label { font-size: 13px; color: var(--soft); }
  .proposal textarea { width: 100%; }
  .send { display: flex; flex-wrap: wrap; gap: 8px; }
  .template { margin: 0; padding: 18px 20px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-2); }
  .template select { max-width: 320px; }
  .preview { display: grid; gap: 4px; padding: 14px 16px; border-radius: 6px; background: var(--bg-dark); font-size: 13.5px; overflow-wrap: anywhere; }
  .preview ol { margin: 0; padding-inline-start: 1.3rem; }
  .hunks { list-style: none; margin: 0; padding: 0; display: grid; }
  .hunks li { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 2px 14px; min-width: 0; padding: 9px 0; border-top: 1px solid var(--line); }
  .hunks li > .send { grid-column: 2; grid-row: 1 / 3; }
  .hunks li > :is(p, details):not(.brief) { grid-column: 1; }
  .hunks details { font-size: 13px; color: var(--soft); }
  .hunks summary { width: fit-content; cursor: pointer; }
  .hunks textarea { margin-top: 6px; }
  .brief { grid-column: 1; max-height: 14em; overflow: auto; font-size: 14px; white-space: pre-wrap; overflow-wrap: anywhere; }
  .warn { font-size: 13px; color: var(--yellow); overflow-wrap: anywhere; }
  .hidden-char { padding: 0 3px; border-radius: 4px; background: var(--red); color: var(--on-accent); font: 600 0.8em var(--mono); }
  .choices { display: grid; gap: 6px; margin: 0; padding: 0; list-style: none; }
  .choices li { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 4px 12px; }
  .choices p { flex: 1 1 240px; min-width: 0; overflow-wrap: anywhere; }
  .btn[aria-disabled='true'] { opacity: 0.55; cursor: default; }
  .hunks .meta { display: flex; align-items: center; gap: 7px; width: fit-content; font-weight: 600; }
  .hunks .meta[id]::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--purple); }
  .hunks .accepted .meta { color: var(--green); }
  .hunks .accepted .meta[id]::before { width: 9px; height: 5px; border: solid currentColor; border-width: 0 0 2px 2px; border-radius: 0; background: none; transform: translateY(-1px) rotate(-45deg); }
  .hunks .rejected .meta[id]::before { height: 2px; border-radius: 1px; background: var(--muted); }
  .hunks .conflict .meta { color: var(--yellow); }
  .hunks .conflict .meta[id]::before { background: var(--yellow); }
  del { color: var(--muted); text-decoration: line-through; text-decoration-color: var(--red); }
  ins { color: var(--text-strong); text-decoration: none; }
  .full { display: block; margin-top: 6px; padding: 8px 12px; border-radius: 8px; background: var(--neutral-wash); white-space: pre-wrap; overflow-wrap: anywhere; font-size: 14px; }
  .accepted del, .rejected ins { display: none; }
  .rejected del { text-decoration: none; }
  .versions { list-style: none; margin: 0; padding: 0; display: grid; }
  .versions li { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 4px 12px; min-height: 48px; padding: 6px 0; border-top: 1px solid var(--line); font-size: 14px; }
  .versions strong { font-weight: 600; color: var(--text-strong); }
  .versions li.current > .meta { color: var(--green); }
  .sr-only { position: absolute; width: 1px; height: 1px; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; }
  @container (max-width: 560px) { .hunks li { grid-template-columns: minmax(0, 1fr); } .hunks li > .send { grid-column: 1; grid-row: auto; } }
  @media (prefers-reduced-motion: reduce) { .menu { animation: none; } }
</style>
