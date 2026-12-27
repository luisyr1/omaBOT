<!--
  Conectar Google y ver la agenda de hoy (#1654). Lo ve solo la persona: ningún bot ni ninguna IA recibe
  nada de aquí. Los títulos y lugares son texto ajeno: se pintan siempre con SeenText, sin enlaces, y
  desaparecen al salir de la pantalla.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from './api';
  import {
    ACCOUNT_URL, CALENDAR_API_URL, CONSOLE_URL, dayLabel, diagnosis, explain, google, GOOGLE_CAPABILITY, guestsLabel, minutesLeft,
    momentOf, PROJECT_URL, projectNumber, readKey, remaining, STEPS, whenLabel, type Agenda, type GoogleReply, type StepId,
  } from './google';
  import { forgetGoogleSession, googleSession as session } from './google-session.svelte';
  import { lookFor } from './look';
  import Mascot from './Mascot.svelte';
  import SeenText from './SeenText.svelte';
  import { store } from './store.svelte';
  import type { BotState } from './types';

  let {
    situation = $bindable(), authorizationOrigin = null, onAuthorizationStarted = () => {},
    onAuthorizationCancelled = () => {}, onAuthorizationEnded = () => {}, onAuthorizationNeedsKey = () => {},
    onAuthorizationAbandoned = () => {},
  }: {
    situation?: 'none' | 'connected' | 'reconnect'; authorizationOrigin?: string | null;
    onAuthorizationStarted?: (origin: string | null, attempt: number) => void;
    onAuthorizationCancelled?: (attempt: number) => void;
    onAuthorizationEnded?: (attempt: number) => void;
    onAuthorizationNeedsKey?: (origin: string | null, attempt: number) => void;
    onAuthorizationAbandoned?: () => void;
  } = $props();

  type Screen = 'loading' | 'off' | 'steps' | 'waiting' | 'problem' | 'on';
  interface Trouble { problem: string; keyring?: string; where: string }

  const host = google.host();
  const offered = $derived(store.connection.capabilities?.includes(GOOGLE_CAPABILITY) ?? false);
  const usable = $derived(host === 'linux' && store.connected && offered);

  let screen = $state<Screen>('loading');
  let account = $state('');
  let needs = $state<'nothing' | 'reconnect' | 'key'>('nothing');
  /** Falta que la persona diga si la cuenta es la suya. Lo guarda el daemon, y hasta entonces no lee nada. */
  let unconfirmed = $state(false);
  /** Número del proyecto de la llave guardada. */
  let savedProject = $state('');
  let agenda = $state.raw<Agenda>();
  let trouble = $state.raw<Trouble>();
  /** Un fallo al leer la agenda, sin tapar que la cuenta sigue conectada. */
  let agendaTrouble = $state.raw<Trouble>();
  let authUrl = $state('');
  let secondsLeft = $state(300);
  let notice = $state('');
  let leftInGoogle = $state(false);
  /** Lo principal es abrir Google; después, decir que ya está. */
  let visited = $state(false);
  const project = $derived(projectNumber(session.id));
  let copied = $state('');
  let copyFailed = $state(false);
  let openFailed = $state('');
  let wrong = $state<{ id?: string; secret?: string }>({});
  let busy = $state(false);
  let reading = $state(false);
  let removing = $state(false);
  let cheering = $state(false);
  let now = $state(Date.now());

  let root = $state<HTMLElement>();
  let alive = true;
  /** Cada conversación con el daemon lleva el suyo: lo que llega tarde no pisa lo de ahora. */
  let turn = 0;
  let readAt = 0;
  let authorizationSequence = 0;
  let authorizationAttempt: number | null = null;
  let cheer: ReturnType<typeof setTimeout> | undefined;
  let copyTimer: ReturnType<typeof setTimeout> | undefined;

  const step = $derived<StepId>(session.step ?? 'intro');
  const stepAt = $derived(STEPS.findIndex(({ id }) => id === step));
  const explained = $derived(trouble && explain(trouble.problem, trouble.keyring));
  const agendaExplained = $derived(agendaTrouble && explain(agendaTrouble.problem, agendaTrouble.keyring));
  const mood = $derived<BotState>(
    screen === 'problem' ? 'blocked' : screen === 'waiting' ? 'waiting_approval' : cheering ? 'celebrating' : busy ? 'thinking'
      : screen === 'steps' ? 'listening' : 'idle',
  );

  onMount(() => {
    const clock = setInterval(() => { now = Date.now(); }, 30_000);
    // Al volver a la ventana, una agenda de hace rato, o de ayer, se vuelve a leer.
    const back = () => {
      now = Date.now();
      if (busy) return;
      if (screen === 'problem' && trouble?.problem === 'cancelled') void look();
      else if (screen === 'on' && needs !== 'nothing') void look();
      else if (screen === 'on' && !unconfirmed && !reading && now - readAt > 5 * 60_000) void readAgenda();
    };
    window.addEventListener('focus', back);
    return () => {
      alive = false;
      turn += 1;
      agenda = undefined;
      clearInterval(clock);
      clearTimeout(cheer);
      clearTimeout(copyTimer);
      window.removeEventListener('focus', back);
    };
  });

  $effect(() => { if (usable) void look(); else situation = undefined; });

  async function show(next: Screen, focus?: string) {
    screen = next;
    if (!focus) return;
    await tick();
    const target = root?.querySelector<HTMLElement>(focus);
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: 'nearest' });
  }

  /** Cómo está ahora, al entrar o al recuperar la conexión. */
  async function look(focus = false) {
    const mine = ++turn;
    const reply = await google.status();
    if (alive && mine === turn) await take(reply, focus);
  }

  async function take(reply: GoogleReply, focus: boolean) {
    const at = (selector: string) => (focus ? selector : undefined);
    if (reply.state === 'waiting') {
      authUrl = reply.auth_url;
      secondsLeft = reply.seconds_left;
      session.step = 'allow';
      await show('waiting', at('[data-title]'));
      void follow();
    } else if (reply.state === 'connected') {
      // Lo leído de otra cuenta, o de una sin confirmar, no se queda a la vista.
      if (reply.unconfirmed || reply.account !== account) agenda = agendaTrouble = undefined;
      account = reply.account;
      unconfirmed = reply.unconfirmed;
      savedProject = reply.project;
      needs = reply.needs_key ? 'key' : reply.needs_reconnect ? 'reconnect' : 'nothing';
      situation = needs === 'nothing' ? 'connected' : 'reconnect';
      if (needs !== 'nothing' && session.walking) {
        // Está creando otra llave: volver de otra pantalla no la saca de ahí.
        await show('steps', at('[data-title]'));
        return;
      }
      forgetGoogleSession();
      trouble = undefined;
      await show('on', at('[data-title]'));
      if (needs === 'nothing' && !unconfirmed) void readAgenda();
    } else if (reply.state === 'failed') {
      await fail(reply, focus);
    } else {
      situation = 'none';
      unconfirmed = false;
      await show(session.step ? 'steps' : 'off', at(session.step ? '[data-title]' : '[data-start]'));
    }
  }

  async function fail(reply: { problem: string; keyring?: string }, focus = true) {
    trouble = { problem: reply.problem, keyring: reply.keyring, where: STEPS[stepAt]?.title ?? 'Conexión' };
    await show('problem', focus ? '[data-title]' : undefined);
  }

  // ── El recorrido ──

  function go(next: StepId) {
    notice = openFailed = '';
    leftInGoogle = visited = false;
    wrong = {};
    session.step = next;
    session.walking = true;
    void show('steps', '[data-title]');
  }

  function back() {
    if (stepAt > 0) go(STEPS[stepAt - 1].id); else leave();
  }

  /** Dejarlo: se olvida lo copiado. Una cuenta que ya estaba sigue estando. */
  function leave() {
    if (screen !== 'waiting') onAuthorizationAbandoned();
    forgetGoogleSession();
    wrong = {};
    trouble = undefined;
    void stop();
  }

  async function stop() {
    const wasWaiting = screen === 'waiting';
    const mine = ++turn;
    const reply = await google.cancel();
    if (alive && mine === turn) {
      await take(reply, true);
      if (wasWaiting) finishAuthorization(reply.state !== 'failed' || reply.problem === 'cancelled');
    }
  }

  async function open(url: string) {
    openFailed = '';
    // El error del sistema lleva la dirección dentro: no se enseña.
    try { await api.openUrl(url); } catch { if (alive) openFailed = url; }
  }

  async function copy(what: string, text: string) {
    clearTimeout(copyTimer);
    copyFailed = false;
    try { await navigator.clipboard.writeText(text); copied = what; } catch { copied = what; copyFailed = true; }
    copyTimer = setTimeout(() => { copied = ''; copyFailed = false; }, 4000);
  }

  function submitKey(event: SubmitEvent) {
    event.preventDefault();
    const read = readKey(session.id, session.secret);
    if (!('key' in read)) {
      wrong = read;
      void show('steps', read.id ? '[data-id]' : '[data-secret]');
      return;
    }
    session.id = read.key.client_id;
    session.secret = read.key.client_secret;
    go('enable');
  }

  function finishAuthorization(cancelled = false) {
    const attempt = authorizationAttempt;
    if (attempt === null) return;
    authorizationAttempt = null;
    if (cancelled) onAuthorizationCancelled(attempt);
    else onAuthorizationEnded(attempt);
  }

  /** Pide el permiso: con lo copiado o, si no hay nada, con la llave que ya está en el llavero. */
  async function connect() {
    if (busy) return;
    const read = readKey(session.id, session.secret);
    const key = 'key' in read ? read.key : undefined;
    const origin = authorizationOrigin;
    const attempt = ++authorizationSequence;
    authorizationAttempt = attempt;
    onAuthorizationStarted(origin, attempt);
    busy = true;
    const mine = ++turn;
    const reply = await google.connect(key);
    if (!alive) return;
    busy = false;
    if (mine !== turn) return;
    // Sin lo copiado se usa la llave del llavero. Solo si no la hay, o ya no vale, se pide otra vez.
    if (!key && reply.state === 'failed' && (reply.problem === 'not_connected' || reply.problem === 'invalid_key')) {
      void google.cancel();
      go('paste');
      authorizationAttempt = null;
      onAuthorizationNeedsKey(origin, attempt);
      return;
    }
    if (reply.state !== 'waiting') {
      await take(reply, true);
      finishAuthorization(reply.state === 'failed' && reply.problem === 'cancelled');
      return;
    }
    trouble = undefined;
    void open(reply.auth_url);
    await take(reply, true);
  }

  /** Espera a que la persona termine en el navegador. Cada pregunta dura unos segundos. */
  async function follow() {
    const mine = ++turn;
    while (alive && mine === turn) {
      const asked = Date.now();
      const reply = await google.wait();
      if (!alive || mine !== turn) return;
      if (reply.state !== 'waiting') {
        await take(reply, true);
        finishAuthorization(reply.state === 'failed' && reply.problem === 'cancelled');
        return;
      }
      secondsLeft = reply.seconds_left;
      // Una respuesta inmediata no convierte la espera en un bucle sin freno.
      if (Date.now() - asked < 500) await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  async function retry() {
    const way = explained?.way;
    if (trouble?.problem === 'daemon_offline') return void look(true);
    if (way === 'key') return void (await google.cancel(), alive && go('paste'));
    if (way === 'again') return void look(true);
    await connect();
  }

  // ── Conectada ──

  async function readAgenda() {
    if (reading) return;
    reading = true;
    const mine = turn;
    const reply = await google.agenda();
    if (!alive) return;
    reading = false;
    if (mine !== turn) {
      // Lo leído era de antes. Si ahora toca leer, se lee de nuevo.
      if (screen === 'on' && needs === 'nothing' && !unconfirmed) void readAgenda();
      return;
    }
    now = readAt = Date.now();
    if (reply.state === 'agenda') {
      agenda = reply.agenda;
      agendaTrouble = undefined;
      return;
    }
    const problem = reply.state === 'failed' ? reply.problem : 'unavailable';
    // Google ya no acepta el permiso, o se desconectó desde otra ventana: manda el estado.
    if (['needs_reconnect', 'not_connected', 'unconfirmed'].includes(problem)) { agenda = undefined; void look(); return; }
    agendaTrouble = { problem, keyring: reply.state === 'failed' ? reply.keyring : undefined, where: 'Leer la agenda' };
  }

  /** «Sí, es la mía». */
  async function confirmMine() {
    if (busy) return;
    busy = true;
    const mine = ++turn;
    const reply = await google.confirm(account);
    if (!alive) return;
    busy = false;
    if (mine !== turn) return;
    if (reply.state === 'connected' && !reply.unconfirmed) {
      cheering = true;
      cheer = setTimeout(() => { cheering = false; }, 4000);
    }
    await take(reply, true);
  }

  async function ask(sure: boolean) {
    removing = sure;
    await tick();
    root?.querySelector<HTMLElement>(sure ? '[data-confirm]' : '[data-remove]')?.focus();
  }

  async function disconnect() {
    if (busy) return;
    busy = true;
    const mine = ++turn;
    const reply = await google.disconnect();
    if (!alive) return;
    busy = removing = false;
    if (mine !== turn) return;
    if (reply.state === 'removed') {
      agenda = agendaTrouble = undefined;
      account = '';
      needs = 'nothing';
      situation = 'none';
      unconfirmed = false;
      leftInGoogle = !reply.revoked;
      notice = reply.revoked ? 'Cuenta desconectada.' : 'Cuenta desconectada de este ordenador. Para terminar, quita el acceso de tu llave en la página de tu cuenta de Google.';
      await show('off', '[data-notice]');
      return;
    }
    if (reply.state === 'failed' && reply.problem !== 'not_connected') { await fail(reply); trouble = { ...trouble!, where: 'Desconectar' }; return; }
    void look(true);
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.isComposing || !removing || busy) return;
    event.preventDefault();
    event.stopPropagation();
    void ask(false);
  }

  /** Desde el catálogo: aquí se empieza o se mira. */
  export function focus() {
    const target = root?.querySelector<HTMLElement>('[data-start], .actions button') ?? root;
    target?.focus({ preventScroll: true });
    root?.scrollIntoView({ block: 'start' });
  }
</script>

{#snippet copier(what: string, label: string, text: string)}
  <button type="button" class={['btn', copied === what && !copyFailed && 'done']} onclick={() => copy(what, text)}>{copied === what ? (copyFailed ? 'No se ha podido copiar' : 'Copiado') : label}</button>
{/snippet}

{#snippet unopened()}
  {#if openFailed}
    <div class="note bad" role="alert"><p>No se ha podido abrir el navegador. Copia la dirección y pégala tú en él.</p></div>
  {/if}
{/snippet}

{#snippet whichProject(number: string)}
  {#if number}
    <p class="soft">¿Dudas con el proyecto? El número del tuyo es <b>{number}</b>. Google enseña el de cada proyecto en su página de bienvenida: elígelo arriba y sale debajo del saludo.</p>
    <div class="actions"><button type="button" class="btn quiet" onclick={() => open(PROJECT_URL)}>Ver los números en Google</button></div>
  {/if}
{/snippet}

{#snippet progress()}
  <div class="progress">
    <p><b>Paso {stepAt + 1} de {STEPS.length}</b><span>{remaining(step)}</span></p>
    <ol aria-hidden="true">{#each STEPS as { id }, i (id)}<li class:done={i < stepAt} class:here={i === stepAt}></li>{/each}</ol>
  </div>
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="card google" aria-labelledby="google-title" tabindex="-1" bind:this={root} {onkeydown}>
  <header>
    <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="4" y="5.5" width="16" height="14.5" rx="3" /><path d="M4 10.5h16M8.5 3.5v4M15.5 3.5v4M8.5 14.5h3" /></svg>
    <div class="name">
      <h2 id="google-title">Google Calendar</h2>
      <p>{#if screen === 'on' && account}<SeenText text={account} />{:else}Mira aquí tu agenda de hoy, sin abrir el navegador.{/if}</p>
    </div>
    {#if usable && screen === 'on'}<span class="pill {needs === 'nothing' && !unconfirmed ? 'ok' : 'warn'}">{needs !== 'nothing' ? 'Hay que volver a conectar' : unconfirmed ? 'Falta confirmar' : 'Conectada'}</span>{/if}
  </header>

  {#if host !== 'linux'}
    <p class="away" data-away={host}>{host === 'mac' ? 'Por ahora Google solo se puede conectar en Linux. En Mac todavía no está disponible.' : 'Para conectar una cuenta tienes que estar delante del ordenador donde está omaBOT.'}</p>
  {:else if !store.connected}
    <p class="away" data-away="offline">Sin conexión con omaBOT. Esto aparecerá cuando se recupere.</p>
  {:else if !offered}
    <div class="away" data-away="old"><b>{explain('unsupported').title}</b><p>{explain('unsupported').text}</p></div>
  {:else if screen === 'loading'}
    <p class="soft" role="status">Mirando si hay una cuenta conectada…</p>
  {:else if screen === 'off'}
    <p class="said" role="status" tabindex="-1" data-notice>{notice}</p>
    <div class="actions">
      {#if leftInGoogle}<button type="button" class="btn" onclick={() => open(ACCOUNT_URL)}>Abrir mi cuenta de Google</button>{/if}
      <button type="button" class="btn primary" data-start onclick={() => go('intro')}>Conectar Google</button>
    </div>
    {@render unopened()}
  {:else}
    <div class="scene" class:compact={screen === 'on' && !unconfirmed && needs === 'nothing'}>
      <span class="pet" aria-hidden="true"><Mascot {...lookFor(store.front)} state={mood} size={screen === 'on' && !unconfirmed ? 56 : 92} pad={6} /></span>
      <div class="talk">
        {#if screen === 'steps'}
          {@render progress()}
          {#key step}
          <div class="step">
            <h3 tabindex="-1" data-title>{STEPS[stepAt].title}</h3>
            {#if step === 'intro'}
              <p>omaBOT podrá <b>leer</b> tu calendario. No podrá crear, cambiar ni borrar nada.</p>
              <ul class="promises">
                <li>Tu agenda solo la ves tú, en esta pantalla. Ningún bot ni ninguna IA la recibe.</li>
                <li>El permiso se guarda en el llavero de este ordenador.</li>
                <li>Puedes desconectar cuando quieras.</li>
              </ul>
              <p class="soft">Google pide que cada persona use su propia llave, que allí se llama «cliente de OAuth». Crearla lleva unos diez minutos, se hace una sola vez y es gratis. Te acompañamos paso a paso.</p>
              <div class="actions">
                <button type="button" class="btn primary" onclick={() => go('open')}>Entendido, seguir</button>
                <button type="button" class="btn quiet" onclick={leave}>Ahora no</button>
              </div>
            {:else if step === 'open'}
              <p>Se abrirá la página de Google en tu navegador. Entra con <b>la cuenta que quieres conectar</b> y vuelve aquí para ver qué pulsar.</p>
              <div class="actions">
                <button type="button" class={['btn', !visited && 'primary']} onclick={() => { visited = true; void open(CONSOLE_URL); }}>Abrir Google</button>
                {@render copier('console', 'Copiar la dirección', CONSOLE_URL)}
              </div>
              {@render unopened()}
              <p class="soft">Si tienes varias cuentas, mira arriba a la derecha de la página que estás en la buena.</p>
              <div class="actions ends">
                <button type="button" class={['btn', visited && 'primary']} onclick={() => go('project')}>Ya estoy dentro</button>
                <button type="button" class="btn quiet" onclick={back}>Atrás</button>
              </div>
            {:else if step === 'project'}
              <p>Google guarda cada llave dentro de un <b>proyecto</b>. En su página puede pasar una de estas dos cosas:</p>
              <ul class="promises">
                <li><b>Te deja elegir proyecto.</b> Coge <b>Crear un proyecto nuevo</b> y fíjate en su nombre.</li>
                <li><b>No te pregunta.</b> Entonces lo crea él solo, con el nombre <b>personal-mode-app</b>. No tienes que hacer nada.</li>
              </ul>
              <p class="soft">Acuérdate del nombre: hará falta dentro de un momento.</p>
              <div class="actions ends">
                <button type="button" class="btn primary" onclick={() => go('kind')}>Ya sé cuál es</button>
                <button type="button" class="btn quiet" onclick={back}>Atrás</button>
              </div>
            {:else if step === 'kind'}
              <p>La llave es lo que Google llama «cliente de OAuth». En la misma página:</p>
              <ol class="todo">
                <li>Elige <b>Aplicación de escritorio</b>. En inglés pone <i lang="en">Desktop app</i>.</li>
                <li>Si te pide un nombre, vale cualquiera, por ejemplo <b>omaBOT</b>.</li>
                <li>Deja <b>sin marcar</b> «Usar este cliente para un agente con IA» <i lang="en">(Use this client for an AI-powered agent)</i>.</li>
                <li>Acepta las condiciones y pulsa <b>Continuar</b>.</li>
              </ol>
              <details>
                <summary>¿Por qué sin marcar la casilla de IA?</summary>
                <p>Porque con esta llave solo miras tú tu agenda: ningún bot ni ninguna IA la usa. Google pide una llave aparte para lo que haga un agente de IA. Si más adelante quieres que un bot lea tu agenda, te avisaremos y tendrás que crear otra, esa sí con la casilla marcada.</p>
              </details>
              <p class="soft">Verás dos textos: el ID de cliente y el secreto. <b>No cierres esa página</b>: el secreto solo se enseña una vez.</p>
              {@render unopened()}
              <div class="actions ends">
                <button type="button" class="btn primary" onclick={() => go('paste')}>Ya veo los dos textos</button>
                <button type="button" class="btn" onclick={() => open(CONSOLE_URL)}>Abrir Google otra vez</button>
                <button type="button" class="btn quiet" onclick={back}>Atrás</button>
              </div>
            {:else if step === 'paste'}
              <form onsubmit={submitKey} novalidate autocomplete="off">
                <label class="field"><span>ID de cliente</span>
                  <input class="input mono" data-id type="text" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="….apps.googleusercontent.com"
                    aria-invalid={!!wrong.id} aria-describedby="google-id-help" bind:value={session.id} oninput={() => (wrong = {})} />
                  <small id="google-id-help" class:bad={wrong.id}>{wrong.id ?? 'Es el texto más largo.'}</small></label>
                <label class="field"><span>Secreto</span>
                  <input class="input mono" data-secret type="password" autocomplete="off" spellcheck="false"
                    aria-invalid={!!wrong.secret} aria-describedby="google-secret-help" bind:value={session.secret} oninput={() => (wrong = {})} />
                  <small id="google-secret-help" class:bad={wrong.secret}>{wrong.secret ?? 'Se guarda en el llavero y no se vuelve a enseñar.'}</small></label>
                <details>
                  <summary>¿Has cerrado la ventana sin copiar el secreto?</summary>
                  <p>Google no lo vuelve a enseñar. Crea otra llave; la anterior puedes borrarla allí.</p>
                  <button type="button" class="btn" onclick={() => go('open')}>Crear otra llave</button>
                </details>
                <p class="soft">No pegues estos textos en ningún chat, tampoco en los de tus bots.</p>
                <div class="actions ends">
                  <button type="submit" class="btn primary">Seguir</button>
                  <button type="button" class="btn quiet" onclick={back}>Atrás</button>
                </div>
              </form>
            {:else if step === 'enable'}
              <p>Tu llave ya existe, pero en su proyecto el calendario suele venir apagado. Enciéndelo una vez:</p>
              <ol class="todo">
                <li>Abre la página. Arriba a la derecha tiene que salir <b>la misma cuenta</b> con la que creaste la llave.</li>
                <li>Elige <b>el proyecto de tu llave</b>. Si no le cambiaste el nombre, es <b>personal-mode-app</b>.</li>
                <li>Sigue hasta pulsar <b>Habilitar</b> <i lang="en">(Enable)</i> en «Google Calendar API».</li>
              </ol>
              <div class="actions">
                <button type="button" class={['btn', !visited && 'primary']} onclick={() => { visited = true; void open(CALENDAR_API_URL); }}>Abrir la página del calendario</button>
                {@render copier('enable', 'Copiar la dirección', CALENDAR_API_URL)}
              </div>
              {@render unopened()}
              {@render whichProject(project)}
              <p class="soft">Puede tardar un par de minutos en notarse.</p>
              <div class="actions ends">
                <button type="button" class={['btn', visited && 'primary']} onclick={() => go('allow')}>Ya está encendido</button>
                <button type="button" class="btn quiet" onclick={back}>Atrás</button>
              </div>
            {:else}
              <p>Google te preguntará si dejas a tu llave:</p>
              <ul class="promises">
                <li>Ver tus calendarios y sus eventos, <b>solo para leerlos</b>.</li>
                <li>Saber qué cuenta es, para enseñártela aquí.</li>
              </ul>
              <p>Deja marcadas las casillas y pulsa <b>Permitir</b>. Tienes cinco minutos.</p>
              <p class="soft">Si el llavero está cerrado, antes te pedirá su contraseña.</p>
              <div class="actions ends">
                <button type="button" class="btn primary" aria-busy={busy} onclick={connect}>Continuar en el navegador</button>
                <button type="button" class="btn quiet" disabled={busy} onclick={back}>Atrás</button>
              </div>
            {/if}
          </div>
          {/key}
        {:else if screen === 'waiting'}
          {#if session.id}{@render progress()}{/if}
          <div class="step">
            <h3 tabindex="-1" data-title>Te esperamos en el navegador</h3>
            <p>Revisa lo que pide Google y pulsa <b>Permitir</b>. Esta pantalla se actualiza sola.</p>
            <p class="soft">{minutesLeft(secondsLeft)}</p>
            <div class="actions">
              <button type="button" class="btn" onclick={() => open(authUrl)}>Abrir otra vez</button>
              {@render copier('auth', 'Copiar la dirección', authUrl)}
              <button type="button" class="btn quiet" onclick={stop}>Cancelar</button>
            </div>
            {@render unopened()}
            <details>
              <summary>¿Google te enseña un error?</summary>
              <dl>
                <div><dt>Dice que la aplicación es de otra cuenta <code>client_user_mismatch</code></dt><dd>Entra con la cuenta con la que creaste la llave.</dd></div>
                <div><dt>Habla de la dirección de vuelta <code>redirect_uri_mismatch</code></dt><dd>La llave no es de «Aplicación de escritorio». Cancela y crea otra.</dd></div>
                <div><dt>No encuentra la aplicación <code>invalid_client</code></dt><dd>Cancela y revisa que copiaste entero el ID de cliente.</dd></div>
                <div><dt>Lo impide tu organización</dt><dd>Tiene que autorizarlo su administrador.</dd></div>
              </dl>
            </details>
          </div>
        {:else if screen === 'problem' && trouble && explained}
          <div class="step" data-problem={trouble.problem}>
            <h3 tabindex="-1" data-title>{explained.title}</h3>
            <p>{explained.text}</p>
            {#if trouble.problem === 'cancelled' && account}
              <p class="soft">Se conserva la cuenta seleccionada: <SeenText text={account} />.</p>
            {/if}
            {@render unopened()}
            <div class="actions ends">
              {#if explained.link}{@const link = explained.link}<button type="button" class="btn" onclick={() => open(link.url)}>{link.label}</button>{/if}
              {#if trouble.where === 'Desconectar'}
                <button type="button" class="btn primary" onclick={() => look(true)}>Volver</button>
              {:else if explained.way !== 'none'}
                <button type="button" class="btn primary" aria-busy={busy} onclick={retry}>{explained.way === 'key' ? 'Revisar la llave' : explained.way === 'again' ? 'Volver a mirar' : 'Volver a intentarlo'}</button>
              {/if}
              {#if explained.another}<button type="button" class="btn" disabled={busy} onclick={() => { void google.cancel(); go('open'); }}>Crear otra llave</button>{/if}
              {@render copier('diagnosis', 'Copiar diagnóstico', diagnosis(trouble.where, trouble.problem, trouble.keyring))}
              {#if trouble.where !== 'Desconectar'}<button type="button" class="btn quiet" disabled={busy} onclick={leave}>Dejarlo</button>{/if}
            </div>
            <p class="soft">El diagnóstico lleva el paso y el motivo. Nada tuyo.</p>
          </div>
        {:else if screen === 'on' && needs !== 'nothing'}
          <div class="step">
            <h3 tabindex="-1" data-title>Google ha dejado de aceptar el permiso</h3>
            {#if account}<p class="soft">Cuenta seleccionada: <SeenText text={account} />.</p>{/if}
            {#if needs === 'key'}
              <p>Ya no reconoce tu llave: puede que se haya borrado en Google. Crea otra y cópiala aquí.</p>
              <div class="actions"><button type="button" class="btn primary" onclick={() => go('open')}>Crear otra llave</button></div>
            {:else}
              <p>Pasa si lo quitaste en tu cuenta de Google, si diste permiso solo por un tiempo o después de seis meses sin usarlo. Con volver a dar permiso basta: tu llave sigue guardada.</p>
              <div class="actions"><button type="button" class="btn primary" aria-busy={busy} onclick={connect}>Volver a conectar</button></div>
              <details>
                <summary>¿Te pasa cada semana?</summary>
                <p>Entonces tu llave es de un proyecto «Externo» que sigue «En pruebas»: Google le retira el permiso a los siete días. Crea otra con los pasos de omaBOT, que usan el modo personal y no caducan así.</p>
                <button type="button" class="btn" onclick={() => go('open')}>Crear otra llave</button>
              </details>
            {/if}
          </div>
        {:else if screen === 'on' && unconfirmed}
          <div class="step" data-confirm-account>
            <h3 tabindex="-1" data-title>Has conectado <SeenText text={account} />. ¿Es la tuya?</h3>
            <p>Compruébalo antes de seguir. Si no la reconoces, quítala y empieza otra vez.</p>
            <div class="actions">
              <button type="button" class="btn primary" disabled={busy} onclick={confirmMine}>Sí, es la mía</button>
              <button type="button" class="btn" aria-busy={busy} onclick={disconnect}>No, quitarla</button>
            </div>
          </div>
        {:else if screen === 'on'}
          <div class="today">
            <h3 tabindex="-1" data-title>Tu agenda de hoy</h3>
            <p class="soft">{agenda ? dayLabel(agenda.day) : 'Leyendo tu calendario…'}</p>
          </div>
        {/if}
      </div>
    </div>

    {#if screen === 'on' && needs === 'nothing' && !unconfirmed}
      {#if agendaTrouble && agendaExplained}
        <div class="note" role="alert" data-agenda-problem={agendaTrouble.problem}>
          <b>{agendaExplained.title}</b>
          <p>{agendaExplained.text} Tu cuenta sigue conectada.</p>
          {#if agendaTrouble.problem === 'api_disabled'}{@render whichProject(savedProject)}{/if}
          <div class="actions">
            {#if agendaExplained.link}{@const link = agendaExplained.link}<button type="button" class="btn" onclick={() => open(link.url)}>{link.label}</button>{/if}
            {#if agendaTrouble.problem === 'scope_missing'}
              <button type="button" class="btn" aria-busy={busy} onclick={async () => { needs = 'reconnect'; await connect(); }}>Volver a dar permiso</button>
            {/if}
            {@render copier('agenda', 'Copiar diagnóstico', diagnosis(agendaTrouble.where, agendaTrouble.problem, agendaTrouble.keyring))}
          </div>
        </div>
      {/if}
      {#if agenda}
        {#if agenda.events.length}
          <ul class="agenda" aria-label="Eventos de hoy">
            {#each agenda.events as event, i (i)}
              {@const moment = momentOf(event, agenda.events, now)}
              <li class={moment} class:declined={event.declined} style:--i={Math.min(i, 7)}>
                <span class="when">{whenLabel(event)}</span>
                <div class="what">
                  <strong dir="auto">{#if event.title}<SeenText text={event.title} />{:else}Sin título{/if}</strong>
                  <span class="extra">
                    {#if event.place}<span dir="auto"><SeenText text={event.place} /></span>{/if}
                    {#if event.guests}<span>{guestsLabel(event.guests)}</span>{/if}
                    <span dir="auto"><SeenText text={event.calendar || 'Calendario sin nombre'} /></span>
                    {#if event.declined}<span>Dijiste que no</span>{/if}
                  </span>
                </div>
                {#if moment === 'now' || moment === 'next'}<span class="tag">{moment === 'now' ? 'Ahora' : 'Siguiente'}</span>{/if}
                {#if moment === 'past'}<span class="sr">Ya ha pasado</span>{/if}
              </li>
            {/each}
          </ul>
        {:else}
          <p class="empty">{agenda.unread ? 'No hay nada en los calendarios que se han podido leer.' : 'Hoy no tienes nada.'}</p>
        {/if}
        {#if agenda.truncated}<p class="soft">Hay más. Aquí salen los primeros {agenda.events.length}.</p>{/if}
        {#if agenda.unread}<p class="soft">{agenda.unread === 1 ? 'Hay 1 calendario que no se ha podido leer.' : `Hay ${agenda.unread} calendarios que no se han podido leer.`}</p>{/if}
      {/if}
    {/if}

    {#if screen === 'on' && !unconfirmed}
      {#if removing}
        <div class="confirm" role="group" aria-labelledby="google-remove">
          <b id="google-remove">¿Desconectar tu cuenta de Google?</b>
          <p id="google-remove-help">Se borrarán el permiso y la llave de este ordenador. Tu calendario no cambia. Para volver a conectarla necesitarás los dos textos de Google otra vez.</p>
          <div class="actions">
            <button type="button" class="btn danger armed" data-confirm aria-describedby="google-remove-help" aria-busy={busy} onclick={disconnect}>Desconectar</button>
            <button type="button" class="btn" disabled={busy} onclick={() => ask(false)}>Cancelar</button>
          </div>
        </div>
      {:else}
        <div class="actions foot">
          {#if needs === 'nothing'}<button type="button" class="btn" aria-busy={reading} onclick={readAgenda}>{reading ? 'Leyendo…' : agendaTrouble ? 'Volver a intentarlo' : 'Actualizar'}</button>{/if}
          <button type="button" class="btn quiet" data-remove onclick={() => ask(true)}>Desconectar</button>
          <span class="soft">Solo lectura. Ningún bot ve esto.</span>
        </div>
      {/if}
    {/if}
  {/if}
</section>

<style>
  .google { display: grid; grid-template-columns: minmax(0, 1fr); gap: 18px; border-color: transparent; container-type: inline-size; outline: none; }
  header { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 14px; }
  header svg { flex: none; width: 44px; height: 44px; padding: 9px; border-radius: var(--r-2); background: color-mix(in srgb, var(--blue) 14%, var(--bg)); fill: none; stroke: var(--blue); stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
  .name { flex: 1 1 180px; min-width: 0; }
  header .pill { background: var(--bg-dark); }
  h2, h3 { margin: 0; color: var(--text-strong); overflow-wrap: anywhere; }
  h2 { font-size: 18px; }
  h3 { font-size: 20px; }
  /* Reciben el foco para que el lector de pantalla siga el paso. No son controles. */
  h3:focus-visible, .said:focus-visible { outline: none; }
  p { margin: 0; line-height: 1.55; overflow-wrap: anywhere; }
  header p, .soft { color: var(--muted); font-size: 13.5px; }
  .bad, small.bad { color: var(--red); }
  .said { color: var(--text-strong); font-weight: 700; }
  .said:empty { position: absolute; }
  .away, .note { display: grid; gap: 6px; padding: 14px 16px; border: 1px dashed var(--line); border-radius: var(--r-2); color: var(--soft); }
  .away b, .note b, .confirm b { color: var(--text-strong); }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .ends { margin-top: 4px; }

  .scene { display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: start; gap: 8px 22px; }
  .pet { display: grid; place-items: center; }
  .talk { display: grid; gap: 18px; min-width: 0; max-width: 620px; }
  .compact { align-items: center; gap: 14px; }
  .step, form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; }
  .step { animation: rise-in var(--t-3) var(--ease-out) backwards; }
  .step b { color: var(--text-strong); }
  .today p::first-letter { text-transform: uppercase; }

  .progress p { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px 12px; color: var(--muted); font-size: 13px; }
  .progress b { color: var(--soft); }
  .progress ol { display: flex; gap: 6px; margin: 8px 0 0; padding: 0; list-style: none; }
  .progress li { flex: 1; height: 5px; border-radius: 3px; background: var(--neutral-tint); transition: background-color var(--t-3); }
  .progress .done { background: color-mix(in srgb, var(--blue) 50%, transparent); }
  .progress .here { background: var(--blue); }

  .promises, .todo { display: grid; gap: 8px; margin: 0; padding: 0 0 0 22px; line-height: 1.5; }
  .promises li::marker { color: var(--blue); }
  .todo li::marker { color: var(--blue); font-weight: 800; }
  summary { width: fit-content; min-height: 32px; padding: 6px 0; border-radius: var(--r-1); color: var(--soft); font-size: 14px; font-weight: 700; cursor: pointer; }
  summary:hover { color: var(--text-strong); }
  dl { display: grid; gap: 10px; margin: 8px 0 0; font-size: 14px; }
  dt { color: var(--text); font-weight: 700; }
  dd { margin: 2px 0 0; color: var(--muted); }
  code { color: var(--muted); font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }

  .agenda { display: grid; margin: 0; padding: 0; list-style: none; }
  .agenda li { display: grid; grid-template-columns: 132px minmax(0, 1fr) auto; align-items: baseline; gap: 4px 16px; padding: 12px 14px; border-left: 3px solid transparent; border-radius: var(--r-1); animation: rise-in var(--t-3) var(--ease-out) backwards; animation-delay: calc(var(--i) * 30ms); }
  .agenda li + li { margin-top: 2px; }
  .agenda .now { border-color: var(--blue); background: color-mix(in srgb, var(--blue) 10%, transparent); }
  .when { color: var(--soft); font-size: 13.5px; font-weight: 700; font-variant-numeric: tabular-nums; }
  .what { display: grid; gap: 2px; min-width: 0; overflow-wrap: anywhere; }
  .what strong { color: var(--text-strong); font-size: 15px; unicode-bidi: isolate; }
  .extra { color: var(--muted); font-size: 13px; }
  .extra > span { unicode-bidi: isolate; }
  .extra > span + span::before { content: '·'; margin-inline: 3px 7px; }
  .past strong, .declined strong { color: var(--muted); font-weight: 600; }
  .past .when { color: var(--muted); }
  .declined strong { text-decoration: line-through; }
  .tag { color: var(--blue); font-size: 12.5px; font-weight: 800; }
  .empty { padding: 18px 14px; color: var(--soft); font-size: 16px; }
  .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .confirm { display: grid; gap: 8px; padding: 16px; border-radius: var(--r-2); background: var(--bg-dark); }
  .foot { padding-top: 14px; border-top: 1px solid var(--line); }
  .foot .soft { margin-inline-start: auto; }

  @container (max-width: 520px) {
    .scene:not(.compact) { grid-template-columns: minmax(0, 1fr); }
    .pet { justify-self: start; }
    .agenda li { grid-template-columns: minmax(0, 1fr) auto; }
    .when { grid-column: 1; }
    .what { grid-column: 1 / -1; grid-row: 2; }
    .foot .soft { margin-inline-start: 0; flex-basis: 100%; }
  }
  @media (prefers-reduced-motion: reduce) {
    .step, .agenda li { animation: none; }
  }
</style>
