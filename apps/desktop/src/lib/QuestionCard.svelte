<script lang="ts">
  import { tick } from 'svelte';
  import DecisionFailure from './DecisionFailure.svelte';
  // Pregunta de un bot (`ask_human`): sus opciones como botones y un campo para responder
  // otra cosa. Responde con `answer_question`. Dice cuándo caduca y con qué se resolverá; si
  // ya ha caducado, se muestra así hasta que se cierra. Las aprobaciones repetibles admiten
  // «Permitir para esta sesión» (solo con una opción que no sea la segura). Las peticiones de
  // permiso del motor (#70) llevan la etiqueta «Motor» y admiten además «Siempre» (#69), que
  // crea una regla `allow` en la configuración del bot. Una petición de secreto (#340) se
  // responde con un campo enmascarado que lo manda directo al llavero (`SecretField`). La
  // etiqueta de origen (#342) dice quién lanzó el turno; si nadie estaba delante (una rutina,
  // la forja…), el bot ya siguió sin ello y, si lo permites, lo reintentará en otro turno.
  // Una pregunta rica (#380: varias opciones, pasos o formulario) enseña sus campos con los
  // valores por defecto puestos (`QuestionFormFields`).
  import ApprovalExplain from './ApprovalExplain.svelte';
  import { APPROVAL_SOON_MS, approvalExpiringSoon, approvalInWords, approveAnswer, whileWorking, hiddenParts, mustSeeOrder } from './inbox';
  import { REACTION_NO, REACTION_YES, reactionAnswer } from './chat';
  import { lookFor, nameOf } from './look';
  import { language, t } from './i18n';
  import Mascot from './Mascot.svelte';
  import HandoffText from './HandoffText.svelte';
  import HandoffTime from './HandoffTime.svelte';
  import { LATER, MORE, handoffCutShort, handoffPhase, handoffResume, handoffSite, isHandoff } from './browser-handoff';
  import QuestionFormFields from './QuestionFormFields.svelte';
  import SecretField from './SecretField.svelte';
  import TaskGrantAction from './TaskGrantAction.svelte';
  import { store } from './store.svelte';
  import { taskGrantAnswer } from './task-grant';
  import { isUnattended, TURN_ORIGIN_LABELS, type Question } from './types';

  let { question, onanswer }: {
    question: Question;
    /** Lo que omabotd ha aceptado como respuesta. Puede llegar con la tarjeta ya retirada. */
    onanswer?: (question: Question, answer: string) => void;
  } = $props();

  const bot = $derived(store.botById(question.bot_id));
  const expired = $derived(question.state === 'expired');
  /** Petición de permiso del propio motor (Claude Code, #70): su acción es `tool:<herramienta>`. */
  const browserHandoff = $derived(isHandoff(question));
  /** La cesión del navegador (#1607) es una sola tarjeta que cambia de fase; `null` en las demás. */
  const phase = $derived(browserHandoff ? handoffPhase(question) : null);
  const HANDOFF_LEAD = {
    asking: 'te necesita un momento', opening: 'te pasa el navegador', control: 'está en pausa',
    closing: 'sigue esperando', retry: 'sigue esperando', over: 'ya no espera',
  };
  // Con el control en tus manos cierra los ojos: no mira.
  const handoffMood = $derived(phase === 'control' || phase === 'over' ? 'sleeping' : 'waiting_approval');
  /** Vuelves tarde: el bot lo pide otra vez en un turno nuevo, con la conversación intacta. */
  async function resumeHandoff() {
    if (unavailable) return;
    busy = true;
    if (await store.resumeHandoff(question, handoffResume(handoffSite(question)))) store.dismissQuestion(question.id);
    busy = false;
  }
  const fromVault = $derived(question.approval?.action === 'vault_login');
  const fromEngine = $derived(question.approval?.action.startsWith('tool:') ?? false);
  let isExpiringSoon = $state(false);
  $effect(() => {
    const expiry = question.expires_at_ms;
    if (!question.approval || question.state !== 'pending' || expiry === undefined) {
      isExpiringSoon = false;
      return;
    }
    const deadline = expiry;
    let timer: ReturnType<typeof setTimeout>;
    function update() {
      const now = Date.now();
      isExpiringSoon = approvalExpiringSoon(deadline, now);
      const next = isExpiringSoon ? deadline : deadline - APPROVAL_SOON_MS;
      if (next > now) timer = setTimeout(update, next - now);
    }
    update();
    return () => clearTimeout(timer);
  });
  let other = $state('');
  let busy = $state(false);
  /** «Permitir para esta sesión» marcado. */
  let session = $state(false);
  /** «Siempre (crea una regla)» marcado; excluye «para esta sesión». */
  let always = $state(false);
  const canAlways = $derived(fromEngine && !!question.grantable);
  /** Regla más amplia que propone omaBOT para «siempre» (#345); la persona la elige. */
  const suggested = $derived(canAlways ? question.explain?.suggested_rule : undefined);
  const taskAnswer = $derived(taskGrantAnswer(question.options, question.on_expiry));
  /** «Siempre con la regla sugerida» marcado; excluye las otras dos. */
  let always_rule = $state(false);
  /**
   * La opción afirmativa de una petición de permiso: sin casillas marcadas permite solo esta vez
   * y lo dice («Permitir una vez», #760). Con una casilla marcada, concede más y no lo dice.
   */
  const allowOnce = $derived(
    question.approval && !whileWorking(question) && !fromVault && !session && !always && !always_rule
      ? approveAnswer({ options: question.options }, question)
      : null,
  );

  /** La afirmativa se destaca solo con riesgo bajo. Con cualquier otro, o sin clasificar, pesan igual. */
  const highlighted = $derived(
    question.explain && !question.explain.unclassified && question.explain.risk === 'low'
      ? approveAnswer({ options: question.options }, question)
      : null,
  );
  /** Opción pulsada, mientras se envía. */
  let chosen = $state<string | null>(null);

  /**
   * Trozos del texto de la pregunta: el daemon marca los caracteres invisibles o bidi de una
   * orden como `⟦U+202E⟧` (#71) y aquí se resaltan, para que se vea lo que se aprueba.
   */
  const parts = $derived(hiddenParts(question.form && !expired ? question.form.prompt : question.question));

  /** «a las 18:05» (o «el 4 dic, 18:05» si no es hoy). */
  function when(ms: number): string {
    const d = new Date(ms);
    const time = d.toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' });
    if (d.toDateString() === new Date().toDateString()) return `a las ${time}`;
    return `el ${d.toLocaleDateString('es-ES', { day: 'numeric', month: 'short' })}, ${time}`;
  }

  /** Se puede conceder para la sesión con esta respuesta: una opción que no es la segura. */
  function grantableWith(text: string): boolean {
    return !!question.grantable && text !== question.on_expiry && (question.options ?? []).includes(text);
  }

  /** Por qué no salió la última respuesta. */
  let error = $state('');
  /** Los controles no se desactivan al enviar ni sin conexión: `disabled` les quitaría el foco. */
  const unavailable = $derived(busy || !store.connected);

  async function answer(text: string) {
    if (busy || !text.trim()) return;
    if (!store.connected) {
      error = 'Sin conexión con omabotd: no se ha enviado nada. Podrás responder al reconectar.';
      return;
    }
    busy = true;
    chosen = text;
    error = '';
    // Al llegar el acuse, la tarjeta puede haber desaparecido con sus propiedades.
    const [asked, accepted] = [question, onanswer];
    const ok = grantableWith(text.trim());
    const grant =
      always_rule && suggested && ok
        ? { always: true, rule: suggested }
        : always && canAlways && ok
          ? { always: true }
          : session && ok
            ? {}
            : undefined;
    const failure = await store.answer(asked, text, grant);
    // Enviada, el bloqueo sigue hasta que desaparezca la tarjeta o cambie de fase.
    if (failure === null) return accepted?.(asked, text.trim());
    error = failure;
    busy = false;
    chosen = null;
  }

  // Al cambiar de fase desaparece el botón pulsado: el foco se queda en la tarjeta.
  let section = $state<HTMLElement>();
  $effect.pre(() => {
    if (!phase || !section?.contains(document.activeElement)) return;
    void tick().then(() => {
      if (!section || document.activeElement !== document.body) return;
      section.tabIndex = -1;
      section.focus();
    });
  });
  // La cesión reutiliza la tarjeta: con otra pregunta se decide de nuevo.
  let shown = '';
  $effect.pre(() => {
    if (shown && shown !== question.id) {
      busy = false;
      chosen = null;
      error = '';
    }
    shown = question.id;
  });

  /** Escape borra lo escrito y el aviso; sin nada que borrar, hace lo de siempre. */
  function onReplyKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || e.isComposing || busy || (!other && !error)) return;
    e.preventDefault();
    other = '';
    error = '';
  }

  /** 👍/👎 la responden solo si es una pregunta de sí o no que lo admite (#379): nunca una
   * aprobación, un secreto ni lo que admite «permitir para esta sesión». */
  const thumbs = $derived(!!reactionAnswer(question, REACTION_YES));

  async function react(emoji: string) {
    if (unavailable) return;
    busy = true;
    const [asked, accepted] = [question, onanswer];
    const answered = reactionAnswer(asked, emoji);
    if (await store.reactQuestion(asked, emoji) && answered) accepted?.(asked, answered);
    busy = false;
  }

  function onSubmit(e: Event) {
    e.preventDefault();
    void answer(other);
  }
</script>

<section
  class="question"
  class:high={question.urgency === 'high' && !expired && !browserHandoff}
  class:expired
  data-question={question.id}
  bind:this={section}
  data-handoff={phase ? question.bot_id : undefined}
  data-decision={question.id}
  aria-label={expired ? 'Pregunta caducada' : 'Pregunta pendiente'}
>
  <header>
    <Mascot {...lookFor(bot)} state={phase ? handoffMood : expired ? 'sleeping' : 'waiting_approval'} size={phase ? 52 : 38} pad={1} still={expired && phase !== 'closing'} />
    <span class="who">
      <strong>{bot ? nameOf(bot) : 'Un bot'}</strong>
      {phase ? HANDOFF_LEAD[phase] : question.secret ? 'te pide un secreto' : fromEngine || fromVault ? 'pide permiso' : 'te pregunta'}
    </span>
    {#if question.secret}
      <span class="tag" title="Lo que escribas va directo al llavero del sistema">🔑 ${question.secret.name}</span>
    {/if}
    {#if fromEngine}
      <span class="tag" title="Lo pide el motor del bot: una herramienta que no tiene permitida de antemano">Motor</span>
    {/if}
    {#if question.origin && !browserHandoff}
      <span
        class="tag"
        class:unattended={isUnattended(question.origin)}
        title={isUnattended(question.origin)
          ? 'Turno sin nadie delante: el bot no se quedó esperando y siguió sin ello. Si lo permites, se lo diré para que lo reintente.'
          : 'Quién lanzó el turno en el que se pide'}
      >
        {question.origin === 'event' ? t('activity.origin.event', {}, $language) : TURN_ORIGIN_LABELS[question.origin] ?? question.origin}
      </span>
    {/if}
    {#if phase}
      <!-- La frase y el plazo ya lo dicen todo. -->
    {:else if expired}
      <span class="tag">Caducada</span>
    {:else if isExpiringSoon}
      <span class="tag urgent">¡Urgente!</span>
    {:else if question.urgency === 'high'}
      <span class="tag urgent">{question.approval ? 'Prioridad alta' : 'Urgente'}</span>
    {:else if question.urgency === 'low'}
      <span class="tag">Sin prisa</span>
    {/if}
    {#if expired && phase !== 'closing'}
      <button class="close" aria-label="Cerrar" title="Cerrar" onclick={() => store.dismissQuestion(question.id)}>×</button>
    {/if}
  </header>
  {#if phase}
    <div class="handoff" aria-live="polite">
      {#if phase === 'opening'}<p class="step">Abriendo la ventana…</p>
      {:else if phase === 'closing'}<p class="step">{handoffCutShort(question) ? 'Ha terminado el control. Un momento…' : 'Se acabó el tiempo de control.'}</p>
      {:else if phase === 'over'}<p class="step">Se quedó sin entrar en <strong>{handoffSite(question)}</strong>. Cuando puedas, te lo vuelve a pedir y retoma lo que estaba haciendo.</p>
      {:else}<HandoffText {question} />{/if}
    </div>
    <HandoffTime {question} />
    <!-- Aquí irá «Rellenar desde el gestor» (#1603): entre la frase y los botones, en las fases
         `asking` y `retry`, sin ventana abierta. -->
    <div class="options">
      <DecisionFailure text={error} under={false} onclose={() => (error = '')} />
      {#if phase === 'over'}
        <button class="option main" aria-disabled={unavailable} onclick={resumeHandoff}>Ya puedo, pídemelo otra vez</button>
      {:else if phase !== 'opening' && phase !== 'closing'}
        {#each question.options ?? [] as o, n (o)}
          <button class="option" class:main={n === 0} class:quiet={o === MORE || o === LATER} class:chosen={chosen === o} aria-disabled={unavailable} onclick={() => answer(o)}>{o}</button>
        {/each}
      {/if}
    </div>
  {:else if question.explain}
    <ApprovalExplain explain={question.explain} />
  {:else}
  <p>
    {#each parts as part, i (i)}{#if part.hidden}<mark class="hidden-char" title="Carácter oculto o de dirección: en la orden real no se ve">{part.text}</mark>{:else}{part.text}{/if}{/each}
  </p>
  {/if}
  {#if phase}
    <!-- Sus botones van arriba. -->
  {:else if expired}
    <span class="foot">{`Nadie respondió a tiempo: se resolvió como «${question.answer ?? 'No'}».`}</span>
  {:else if question.form}
    {#key question.id}
      <QuestionFormFields {question} form={question.form} />
    {/key}
    {#if question.expires_at_ms}
      <span class="foot">
        Caduca {when(question.expires_at_ms)}; si no respondes, «{question.on_expiry ?? 'No'}».
      </span>
    {/if}
  {:else if question.secret}
    <SecretField questionId={question.id} name={question.secret.name} />
    {#if question.expires_at_ms}
      <span class="foot">Caduca {when(question.expires_at_ms)}; si no lo das, el bot sigue sin él.</span>
    {/if}
  {:else}
    {#if question.options?.length}
      <div class="options">
        <DecisionFailure text={error} under={mustSeeOrder(question.explain, !!question.approval)} onclose={() => (error = '')} />
        {#each question.options as o (o)}
          <button class="option" class:main={o === highlighted} class:chosen={chosen === o} aria-disabled={unavailable} onclick={() => answer(o)}>{o}{o === allowOnce ? ' una vez' : ''}</button>
        {/each}
        {#if thumbs}
          <span class="thumbs" role="group" aria-label="Responder con una reacción">
            <button
              class="react"
              aria-disabled={unavailable}
              title="Reaccionar con 👍: responde «{reactionAnswer(question, REACTION_YES)}»"
              aria-label="Reaccionar con pulgar arriba"
              onclick={() => react(REACTION_YES)}>{REACTION_YES}</button
            >
            <button
              class="react"
              aria-disabled={unavailable}
              title="Reaccionar con 👎: responde «{reactionAnswer(question, REACTION_NO)}»"
              aria-label="Reaccionar con pulgar abajo"
              onclick={() => react(REACTION_NO)}>{REACTION_NO}</button
            >
          </span>
        {/if}
      </div>
    {/if}
    {#if !fromVault}
      <form onsubmit={onSubmit}>
        {#if !question.options?.length}<DecisionFailure text={error} under={mustSeeOrder(question.explain, !!question.approval)} onclose={() => (error = '')} />{/if}
        <input
          bind:value={other}
          placeholder={question.options?.length ? 'U otra respuesta…' : 'Tu respuesta…'}
          aria-label="Respuesta"
          readonly={unavailable}
          oninput={() => (error = '')}
          onkeydown={onReplyKey}
        />
        <button class="btn" type="submit" aria-disabled={unavailable || !other.trim()}>Responder</button>
      </form>
    {/if}
    {#if question.grantable}
      <label class="session" title="Las siguientes aprobaciones iguales de este bot se darán por buenas sin preguntar, hasta que reinicies omabotd o la revoques">
        <input
          type="checkbox"
          bind:checked={session}
          disabled={busy}
          onchange={() => session && ((always = false), (always_rule = false))}
        />
        Permitir para esta sesión:
        <!-- En palabras y con el alcance exacto: «abrir páginas de «a.example»». -->
        <span class="scope">{approvalInWords(question.approval, question.explain?.request)}</span>
      </label>
      {#if canAlways}
        <label
          class="session"
          title="Añade una regla «Permitir» a la configuración de este bot: queda como versión y la puedes cambiar o quitar en su pestaña «Permisos»"
        >
          <input
            type="checkbox"
            bind:checked={always}
            disabled={busy}
            onchange={() => always && ((session = false), (always_rule = false))}
          />
          Siempre, solo esta petición exacta (crea una regla)
        </label>
        {#if suggested}
          <label
            class="session"
            title="Añade esta regla «Permitir» a la configuración del bot (queda como versión): cubre también las variantes del mismo subcomando"
          >
            <input
              type="checkbox"
              bind:checked={always_rule}
              disabled={busy}
              onchange={() => always_rule && ((session = false), (always = false))}
            />
            Permitir siempre <code class="rule">{suggested}</code> en este bot
            {#if suggested === 'Edit(./**)'}
              <span class="scope">Permite editar sin preguntar en la copia de cada tarea, también por encargo de otro bot.</span>
            {/if}
          </label>
        {/if}
      {/if}
    {/if}
    {#if taskAnswer}
      <TaskGrantAction
        questionId={question.id}
        answer={taskAnswer}
        channelId={question.channel_id ?? bot?.channel_id ?? store.channel?.id ?? null}
        botName={bot ? nameOf(bot) : undefined}
      />
    {/if}
    {#if question.expires_at_ms}
      <span class="foot">
        Caduca {when(question.expires_at_ms)}; si no respondes, «{question.on_expiry ?? 'No'}».
      </span>
    {/if}
  {/if}
</section>

<style>
  .question {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 16px 20px 18px;
    border: 1.5px solid color-mix(in srgb, var(--yellow) 60%, var(--line));
    border-radius: var(--r-4);
    background: var(--surface-2);
    box-shadow: var(--lift-2), var(--edge);
  }
  .question:focus { outline: none; }
  .question.high {
    border-color: var(--red);
  }
  .question.expired {
    border-color: var(--line);
    background: var(--bg-dark);
    box-shadow: none;
  }
  .close {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    margin-left: auto;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--muted);
    font-size: 20px;
    line-height: 1;
    cursor: pointer;
    transition: background var(--t-1), color var(--t-1);
  }
  .close:hover {
    background: var(--surface);
    color: var(--text);
  }
  .foot {
    font-size: 13px;
    color: var(--muted);
  }
  .session {
    position: relative;
    min-height: 24px;
    padding-left: 28px;
    font-size: 14px;
    font-weight: 700;
    color: var(--soft);
    cursor: pointer;
  }
  .session input {
    position: absolute;
    top: 2px;
    left: 0;
    width: 16px;
    height: 16px;
    margin: 0;
    padding: 0;
    accent-color: var(--blue);
  }
  .scope {
    font-weight: 400;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 8px;
  }
  .who {
    margin-right: auto;
    font-size: 14px;
    color: var(--muted);
  }
  .who strong {
    font-weight: 800;
    color: var(--text-strong);
  }
  .tag {
    font-size: 12px;
    font-weight: 700;
    color: var(--muted);
  }
  .tag + .tag::before {
    content: '·' / '';
    margin-right: 8px;
  }
  .tag.unattended {
    color: var(--yellow);
  }
  .tag.urgent {
    padding: 3px 10px;
    border-radius: 999px;
    background: var(--error-bg);
    color: var(--error-text);
  }
  .tag.urgent::before {
    content: none;
  }
  .rule {
    font-family: var(--mono);
    font-size: 13px;
  }
  .hidden-char {
    padding: 0 2px;
    border-radius: 3px;
    background: var(--error-wash);
    color: var(--red);
    font-family: var(--mono);
    font-size: 0.9em;
  }
  p {
    margin: 0;
    font-size: 17px;
    font-weight: 700;
    line-height: 1.45;
    color: var(--text-strong);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .options {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .option {
    min-height: 44px;
    max-width: 100%;
    padding: 9px 20px;
    border: 1.5px solid var(--control-line);
    border-radius: var(--r-2);
    background: transparent;
    color: var(--text-strong);
    font-weight: 800;
    font-size: 15px;
    overflow-wrap: anywhere;
    cursor: pointer;
    transition: border-color var(--t-1), background var(--t-1), opacity var(--t-2), transform var(--t-2) var(--ease-spring);
  }
  .option.main {
    border-color: var(--blue);
    background: var(--blue);
    color: var(--on-accent);
  }
  .option.quiet {
    border-color: transparent;
    color: var(--soft);
  }
  .handoff {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .handoff .step {
    font-size: 16px;
    font-weight: 600;
  }
  .options:not(:has(button)) { display: none; }
  .option:hover:not([aria-disabled='true']) {
    border-color: var(--blue);
    background: var(--neutral-wash);
  }
  .option.main:hover:not([aria-disabled='true']) {
    background: color-mix(in srgb, var(--blue) 88%, var(--text-strong));
  }
  .option:active:not([aria-disabled='true']),
  .react:active:not([aria-disabled='true']) {
    transform: scale(0.96);
  }
  .option[aria-disabled='true'],
  .btn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  /* La elegida se queda encendida mientras sale. */
  .option.chosen[aria-disabled='true'] {
    border-color: var(--blue);
    opacity: 1;
  }
  .thumbs {
    display: inline-flex;
    gap: 4px;
    margin-left: auto;
  }
  .react {
    min-width: 44px;
    border: 0;
    background: transparent;
    border-radius: var(--r-2);
    padding: 4px 8px;
    font-size: 18px;
    cursor: pointer;
    transition: background var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .react:hover:not([aria-disabled='true']) {
    background: var(--neutral-tint);
  }
  .react[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  form {
    position: relative;
    display: flex;
    gap: 8px;
  }
  input {
    flex: 1;
    min-width: 0;
    padding: 9px 14px;
    border-radius: var(--r-2);
    border: 1.5px solid var(--line);
    background: var(--bg-dark);
    color: var(--text);
    font-size: 15px;
    outline: none;
    transition: border-color var(--t-1);
  }
  input:focus {
    border-color: var(--cyan);
  }
  .session input:focus-visible {
    outline: 2px solid var(--cyan);
    outline-offset: 2px;
  }
</style>
