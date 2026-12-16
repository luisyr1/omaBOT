<script lang="ts">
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
  import { APPROVAL_SOON_MS, approvalExpiringSoon, approvalInWords, approveAnswer, hiddenParts } from './inbox';
  import { REACTION_NO, REACTION_YES, reactionAnswer } from './chat';
  import { nameOf } from './look';
  import QuestionFormFields from './QuestionFormFields.svelte';
  import SecretField from './SecretField.svelte';
  import TaskGrantAction from './TaskGrantAction.svelte';
  import { store } from './store.svelte';
  import { taskGrantAnswer } from './task-grant';
  import { isUnattended, TURN_ORIGIN_LABELS, type Question } from './types';

  let { question }: { question: Question } = $props();

  const bot = $derived(store.botById(question.bot_id));
  const expired = $derived(question.state === 'expired');
  /** Petición de permiso del propio motor (Claude Code, #70): su acción es `tool:<herramienta>`. */
  const browserHandoff = $derived(question.approval?.action === 'browser_handoff_control');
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
    question.approval && !browserHandoff && !fromVault && !session && !always && !always_rule
      ? approveAnswer({ options: question.options }, question)
      : null,
  );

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
    error = '';
    const ok = grantableWith(text.trim());
    const grant =
      always_rule && suggested && ok
        ? { always: true, rule: suggested }
        : always && canAlways && ok
          ? { always: true }
          : session && ok
            ? {}
            : undefined;
    const failure = await store.answer(question, text, grant);
    // Enviada, el bloqueo sigue hasta que desaparezca la tarjeta.
    if (failure === null) return;
    error = failure;
    busy = false;
  }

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
    await store.reactQuestion(question, emoji);
    busy = false;
  }

  function onSubmit(e: Event) {
    e.preventDefault();
    void answer(other);
  }
</script>

<section
  class="question"
  class:high={question.urgency === 'high' && !expired}
  class:expired
  data-question={question.id}
  aria-label={expired ? 'Pregunta caducada' : 'Pregunta pendiente'}
>
  <header>
    <span class="who">
      {bot ? nameOf(bot) : 'Un bot'}
      {browserHandoff ? 'te cede el navegador' : question.secret ? 'te pide un secreto' : fromEngine || fromVault ? 'pide permiso' : 'te pregunta'}
    </span>
    {#if question.secret}
      <span class="tag" title="Lo que escribas va directo al llavero del sistema">🔑 ${question.secret.name}</span>
    {/if}
    {#if fromEngine}
      <span class="tag" title="Lo pide el motor del bot: una herramienta que no tiene permitida de antemano">Motor</span>
    {/if}
    {#if question.origin}
      <span
        class="tag"
        class:unattended={isUnattended(question.origin)}
        title={isUnattended(question.origin)
          ? 'Turno sin nadie delante: el bot no se quedó esperando y siguió sin ello. Si lo permites, se lo diré para que lo reintente.'
          : 'Quién lanzó el turno en el que se pide'}
      >
        {TURN_ORIGIN_LABELS[question.origin] ?? question.origin}
      </span>
    {/if}
    {#if expired}
      <span class="tag">Caducada</span>
    {:else if isExpiringSoon}
      <span class="tag urgent">¡Urgente!</span>
    {:else if question.urgency === 'high'}
      <span class="tag urgent">{question.approval ? 'Prioridad alta' : 'Urgente'}</span>
    {:else if question.urgency === 'low'}
      <span class="tag">Sin prisa</span>
    {/if}
    {#if expired}
      <button class="close" aria-label="Cerrar" title="Cerrar" onclick={() => store.dismissQuestion(question.id)}>×</button>
    {/if}
  </header>
  {#if question.explain}
    <ApprovalExplain explain={question.explain} />
  {:else}
  <p>
    {#each parts as part, i (i)}{#if part.hidden}<mark class="hidden-char" title="Carácter oculto o de dirección: en la orden real no se ve">{part.text}</mark>{:else}{part.text}{/if}{/each}
  </p>
  {/if}
  {#if expired}
    <span class="foot">
      {browserHandoff ? 'El traspaso terminó.' : `Nadie respondió a tiempo: se resolvió como «${question.answer ?? 'No'}».`}
    </span>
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
        {#each question.options as o (o)}
          <button class="option" aria-disabled={unavailable} onclick={() => answer(o)}>{o}{o === allowOnce ? ' una vez' : ''}</button>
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
    {#if !fromVault && !browserHandoff}
      <form onsubmit={onSubmit}>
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
    {#if error}<p class="failure" role="alert">{error}</p>{/if}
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
    border: 2px solid var(--yellow);
    background: var(--surface-2);
    border-radius: 18px;
    padding: 14px 18px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    max-width: 88%;
  }
  .question.high {
    border-color: var(--red);
  }
  .question.expired {
    border-color: var(--line);
    opacity: 0.75;
  }
  .close {
    margin-left: auto;
    border: 0;
    background: transparent;
    color: var(--muted);
    font-size: 20px;
    line-height: 1;
    cursor: pointer;
  }
  .foot {
    font-size: 13px;
    color: var(--muted);
  }
  .session {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 14px;
    font-weight: 700;
    color: var(--soft);
    cursor: pointer;
  }
  .session input {
    flex: none;
    width: auto;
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
    align-items: center;
    gap: 8px;
  }
  .who {
    font-size: 13px;
    font-weight: 800;
    color: var(--muted);
  }
  .tag {
    font-size: 12px;
    font-weight: 800;
    border-radius: 999px;
    padding: 2px 10px;
    background: var(--surface);
    color: var(--soft);
  }
  .tag.unattended {
    color: var(--yellow);
  }
  .tag.urgent {
    background: var(--error-bg);
    color: var(--error-text);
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
    font-size: 16px;
    line-height: 1.45;
    color: var(--text-strong);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .options {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .option {
    border: 2px solid var(--line);
    background: var(--surface);
    color: var(--text);
    border-radius: 999px;
    padding: 8px 16px;
    font-weight: 800;
    font-size: 15px;
    cursor: pointer;
    transition: border-color 0.15s;
  }
  .option:hover:not([aria-disabled='true']) {
    border-color: var(--blue);
  }
  .option[aria-disabled='true'],
  .btn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  .failure {
    font-size: 14px;
    color: var(--error-text);
  }
  .thumbs {
    display: inline-flex;
    gap: 4px;
    margin-left: auto;
  }
  .react {
    border: 2px solid var(--line);
    background: var(--surface);
    border-radius: 999px;
    padding: 4px 10px;
    font-size: 16px;
    cursor: pointer;
  }
  .react:hover:not([aria-disabled='true']) {
    border-color: var(--blue);
  }
  .react[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  form {
    display: flex;
    gap: 8px;
  }
  input {
    flex: 1;
    min-width: 0;
    padding: 8px 12px;
    border-radius: 12px;
    border: 2px solid var(--line);
    background: var(--bg-dark);
    color: var(--text);
    font-size: 15px;
    outline: none;
  }
  input:focus {
    border-color: var(--control-line);
  }
</style>
