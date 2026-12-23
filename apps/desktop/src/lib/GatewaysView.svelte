<!--
  Ajustes → Pasarelas (#137, #138): hablar con el equipo desde otra aplicación de mensajería.
  Telegram, Slack y Discord. Apagadas por defecto. El token va al llavero del sistema (nunca vuelve a la
  app); el código de emparejamiento se manda desde el chat del teléfono y solo los chats
  emparejados hablan con omaBOT. Los demás se ignoran en silencio y salen aquí contados.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import { finder } from './complement-finder.svelte';
  import { GATEWAYS as PROVIDERS } from './complements';
  import OpenAiApiCard from './OpenAiApiCard.svelte';
  import { nameOf } from './look';
  import { store } from './store.svelte';
  import type { GatewayKind, GatewayStatus } from './types';

  // Abierta desde una ficha de Complementos (#933): enseña esa pasarela y permite volver.
  const fromFinder = finder.gateway;
  onMount(() => { finder.gateway = null; });

  function backToFinder() {
    finder.returning = true;
    store.view = { kind: 'plugins' };
  }

  let kind = $state<GatewayKind>(fromFinder ?? 'telegram');
  const provider = $derived(PROVIDERS[kind]);

  let status = $state<GatewayStatus | null>(null);
  let token = $state('');
  let appToken = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let pairing = $state<{ code: string; expires_at_ms: number } | null>(null);
  let armedRemove = $state(false);
  let now = $state(Date.now());

  async function load() {
    if (!store.connected) return;
    try {
      const gateways = await api.gatewayStatus();
      status = gateways.find((g) => g.kind === kind) ?? null;
    } catch (err) {
      error = String(err);
    }
  }

  $effect(() => {
    if (!store.visible || !(pairing || status?.rejected?.length || status?.chats.some(c => c.last_seen_ms))) return;
    now = Date.now();
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  // Al conectar y con cada `gateway_changed`.
  $effect(() => {
    const live = store.gateways[kind];
    if (live) status = live;
  });
  $effect(() => {
    if (store.connected && !status) void load();
  });

  // El código se olvida cuando se gasta (ya hay un chat más) o caduca.
  $effect(() => {
    if (pairing && (!status?.pairing_expires_at_ms || pairing.expires_at_ms < now)) pairing = null;
  });

  async function run(f: () => Promise<GatewayStatus | void>) {
    busy = true;
    error = null;
    try {
      const s = await f();
      if (s) status = s;
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  function saveToken(e: Event) {
    e.preventDefault();
    const value = kind === 'slack' ? `${token.trim()} ${appToken.trim()}` : token.trim();
    if (!token.trim() || (kind === 'slack' && !appToken.trim())) return;
    void run(async () => {
      const s = await api.configureGateway(kind, { token: value, enabled: true });
      token = '';
      appToken = '';
      return s;
    });
  }

  const setEnabled = (enabled: boolean) => run(() => api.configureGateway(kind, { enabled }));
  const setDmOnly = (dm_only: boolean) => run(() => api.configureGateway(kind, { dm_only }));

  function selectProvider(value: GatewayKind) {
    kind = value;
    status = store.gateways[kind] ?? null;
    token = '';
    appToken = '';
    pairing = null;
    armedRemove = false;
    error = null;
    void load();
  }

  function pair() {
    void run(async () => {
      const r = await api.pairGateway(kind);
      pairing = { code: r.code, expires_at_ms: r.expires_at_ms };
      await load();
    });
  }

  function remove() {
    if (!armedRemove) {
      armedRemove = true;
      setTimeout(() => (armedRemove = false), 4000);
      return;
    }
    armedRemove = false;
    pairing = null;
    void run(() => api.removeGateway(kind));
  }

  function shown(code: string): string {
    return code.length === 8 ? `${code.slice(0, 4)}-${code.slice(4)}` : code;
  }

  function ago(ms?: number): string {
    if (!ms) return '';
    const s = Math.max(0, Math.round((now - ms) / 1000));
    if (s < 60) return 'hace un momento';
    if (s < 3600) return `hace ${Math.floor(s / 60)} min`;
    if (s < 86400) return `hace ${Math.floor(s / 3600)} h`;
    return `hace ${Math.floor(s / 86400)} días`;
  }

  function botName(id?: string): string {
    const bot = id ? store.bots.find((b) => b.id === id) : store.bots.find((b) => b.is_front);
    return bot ? nameOf(bot) : '—';
  }

  /** Estado conocido de cada servicio; sin foto de las pasarelas todavía, no se supone nada. */
  function known(id: GatewayKind): GatewayStatus | null {
    return id === kind ? status : store.gateways[id] ?? null;
  }
  function pill(s: GatewayStatus | null): { text: string; cls: string } {
    if (!s) return { text: 'Sin confirmar', cls: 'off' };
    if (!s.configured) return { text: 'Sin token', cls: 'off' };
    return { text: STATE_LABEL[s.state] ?? s.state, cls: { connected: 'ok', error: 'bad', connecting: 'warn', off: 'off' }[s.state] ?? 'off' };
  }

  const STATE_LABEL: Record<string, string> = {
    off: 'Apagada',
    connecting: 'Conectando…',
    connected: 'Conectada',
    error: 'Parada',
  };
</script>

<section class="page">
  <div class="page-inner">
    <header>
      {#if fromFinder}<button type="button" class="btn" onclick={backToFinder}>Volver a la búsqueda de complementos</button>{/if}
      <h1>Pasarelas</h1>
      <p class="lede">
        Habla con tu equipo desde otras aplicaciones. Las pasarelas de mensajería no abren puertos ni webhooks y solo
        atienden a los chats que emparejes con un código.
      </p>
    </header>

    <fieldset disabled={busy}>
      <legend>Servicio de mensajería</legend>
      <div class="services">
        {#each Object.entries(PROVIDERS) as [id, service] (id)}
          {@const now = pill(known(id as GatewayKind))}
          <label class="service">
            <input type="radio" name="gateway-kind" value={id} checked={kind === id} onchange={() => selectProvider(id as GatewayKind)} />
            <span class="logo" aria-hidden="true">{service.mark}</span>
            <span class="title"><b>{service.label}</b><span class="pill {now.cls}">{now.text}</span></span>
          </label>
        {/each}
      </div>
    </fieldset>

    <article class="card gateway">
      <div class="top">
        <span class="logo" aria-hidden="true">{provider.mark}</span>
        <div class="title">
          <h3>{provider.label}</h3>
          <span class="hint">
            {#if status?.account}Tu bot: <b class="mono">{status.account}</b>{:else}{provider.setup}{/if}
          </span>
        </div>
      </div>

      {#if status?.delivery_paused_since_ms != null}
        <p class="result bad" role="status">
          Envíos en pausa por fallos seguidos. Los pendientes se conservan y se reintentan tras la espera.
        </p>
      {/if}

      {#if status?.detail}
        <p class="result bad" role="alert">{status.detail}</p>
      {/if}

      <form class="row" onsubmit={saveToken}>
        <label class="field grow">
          <span>Token del bot</span>
          <input
            class="input mono"
            type="password"
            autocomplete="off"
            spellcheck="false"
            bind:value={token}
            placeholder={status?.configured ? '•••••••• guardado en el llavero' : 'Pega el token'}
          />
          <small>Va directo al llavero del sistema y omaBOT lo comprueba con {provider.label}. No vuelve a la app.</small>
        </label>
        {#if kind === 'slack'}
          <label class="field grow">
            <span>Token de aplicación (xapp)</span>
            <input class="input mono" type="password" autocomplete="off" spellcheck="false" bind:value={appToken} />
          </label>
        {/if}
        <button class="btn primary" type="submit" disabled={busy || !token.trim() || (kind === 'slack' && !appToken.trim()) || !store.connected}>
          {status?.configured ? 'Cambiar token' : 'Guardar y encender'}
        </button>
      </form>

      {#if status?.configured}
        <div class="options">
          <label class="setting">
            <span class="what"><span>Encendida</span></span>
            <input class="toggle-switch" type="checkbox" checked={status.enabled} disabled={busy} onchange={(e) => setEnabled(e.currentTarget.checked)} />
          </label>
          <label class="setting">
            <span class="what"><span>Solo chats privados (recomendado)</span></span>
            <input class="toggle-switch" type="checkbox" checked={status.dm_only} disabled={busy} onchange={(e) => setDmOnly(e.currentTarget.checked)} />
          </label>
          {#if kind !== 'telegram' && !status.dm_only}
            <label class="setting">
              <span class="what"><span>Solo menciones en salas</span></span>
              <input class="toggle-switch" type="checkbox" checked={!!status.mentions_only} disabled={busy}
                onchange={(e) => run(() => api.configureGateway(kind, { mentions_only: e.currentTarget.checked }))} />
            </label>
          {/if}
        </div>

        <section class="block">
          <h4>Chats emparejados</h4>
          {#if status.chats.length === 0}
            <p class="blank">Ninguno todavía. Pide un código y mándalo a tu bot desde {provider.label}.</p>
          {:else}
            <ul class="list">
              {#each status.chats as c (c.chat_id)}
                <li>
                  <div class="who">
                    <b>{c.name || c.chat_id}</b>
                    <span class="hint">
                      {c.kind === 'group' ? 'grupo' : 'privado'} · habla con {botName(c.bot_id)}{c.last_seen_ms ? ` · ${ago(c.last_seen_ms)}` : ''}
                    </span>
                  </div>
                  <label class="check small">
                    <input
                      class="toggle-switch"
                      type="checkbox"
                      checked={!!c.brief}
                      disabled={busy}
                      onchange={(e) => run(() => api.setGatewayChatBrief(kind, c.chat_id, e.currentTarget.checked))}
                    />
                    Parte diario
                  </label>
                  <button class="btn" disabled={busy} onclick={() => run(() => api.unpairGateway(kind, c.chat_id))}>Desemparejar</button>
                </li>
              {/each}
            </ul>
          {/if}

          {#if pairing}
            <div class="code" role="status">
              <span class="hint">Manda esto a tu bot desde el chat privado (vale {Math.max(1, Math.round((pairing.expires_at_ms - now) / 60000))} min):</span>
              <code>{kind === 'telegram' ? '/start ' : ''}{shown(pairing.code)}</code>
              {#if kind !== 'telegram' && !status.dm_only}
                <span class="hint">En una sala de confianza, menciona al bot antes del código y envíalo fuera de un hilo.</span>
              {/if}
              <span class="hint">Cinco códigos equivocados lo anulan. Solo ese chat, y solo tú en él, podrá hablar con omaBOT.</span>
            </div>
          {:else}
            <button class="btn pair" onclick={pair} disabled={busy || !status.enabled || !store.connected}>
              Emparejar un chat
            </button>
            {#if !status.enabled}<span class="hint">Enciéndela antes: el código se lee desde ella.</span>{/if}
          {/if}
        </section>

        {#if status.rejected?.length}
          <section class="block">
            <h4>Ignorados</h4>
            <p class="hint">Escribieron a tu bot sin estar emparejados. No se les contestó ni se guardó lo que escribieron.</p>
            <ul class="list">
              {#each status.rejected as r (r.sender_id)}
                <li>
                  <div class="who">
                    <b>{r.name || r.sender_id}</b>
                    <span class="hint">{r.reason} · {r.count} {r.count === 1 ? 'vez' : 'veces'} · {ago(r.last_at_ms)}</span>
                  </div>
                </li>
              {/each}
            </ul>
          </section>
        {/if}

        <details class="more">
          <summary>Qué puedes escribir desde {provider.label}</summary>
          <p class="hint">
            Desde {provider.label}: escribe para hablar con el Coordinador, <code>/bot</code> para cambiar de bot, <code>/parar</code> (o <code>/parar todo</code>), <code>/reanudar</code>,
            <code>/pendientes</code> y <code>/parte si</code>. {kind !== 'telegram' ? 'Si el servicio interpreta la barra, escribe «omabot /parar» como texto. ' : ''}Las preguntas llegan con botones; los secretos nunca se dan desde allí.
          </p>
        </details>

        <div class="row">
          <span class="spacer"></span>
          <button class="btn danger" class:armed={armedRemove} onclick={remove} disabled={busy}>
            {armedRemove ? '¿Seguro? Pulsa otra vez' : `Quitar ${provider.label}`}
          </button>
        </div>
      {/if}

      {#if error}
        <p class="result bad" role="alert">{error}</p>
      {/if}
    </article>

    <OpenAiApiCard />
  </div>
</section>

<style>
  .page-inner {
    max-width: 860px;
  }
  .gateway {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    margin-bottom: 10px;
    padding: 0;
    color: var(--text-strong);
    font-size: 17px;
    font-weight: 800;
  }
  .services {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 190px), 1fr));
    gap: 12px;
  }
  .service {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 14px;
    border: 2px solid transparent;
    border-radius: var(--r-3);
    background: var(--surface);
    box-shadow: var(--lift-1), var(--edge);
    transition: border-color var(--t-1);
  }
  .service:hover {
    border-color: var(--control-line);
  }
  .service:has(input:checked) {
    border-color: var(--blue);
  }
  .service:has(input:focus-visible) {
    outline: 2px solid var(--cyan);
    outline-offset: 2px;
  }
  /* El control nativo cubre la tarjeta, transparente: recibe el clic, el foco y las flechas. */
  .service input {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .service .pill {
    align-self: flex-start;
    margin-top: 4px;
    background: var(--bg-dark);
  }
  .service b {
    color: var(--text-strong);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .logo {
    width: 42px;
    height: 42px;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 900;
    font-family: var(--mono);
    color: var(--on-accent);
    background: var(--blue);
    flex: none;
  }
  .title {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  h3 {
    margin: 0;
    font-size: 18px;
    font-weight: 900;
    color: var(--text-strong);
  }
  h4 {
    margin: 0 0 8px;
    font-size: 14px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 10px;
  }
  .grow {
    flex: 1 1 240px;
  }
  /* A la altura del campo, no de su ayuda. */
  form .btn {
    min-height: 44px;
    margin-top: 25px;
  }
  .pair {
    align-self: flex-start;
  }
  .spacer {
    flex: 1;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 800;
    color: var(--soft);
    cursor: pointer;
  }
  .check.small {
    font-size: 13px;
  }
  .block {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .list li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
  }
  .who {
    display: flex;
    flex-direction: column;
    flex: 1 1 200px;
    min-width: 0;
  }
  .code {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 12px;
    border: 1px dashed var(--blue);
    border-radius: 10px;
  }
  .code code {
    font-family: var(--mono);
    font-size: 22px;
    font-weight: 900;
    letter-spacing: 1px;
    color: var(--text-strong);
    user-select: all;
  }
  .hint {
    margin: 0;
  }
  .result {
    margin: 0;
  }
  .mono {
    font-family: var(--mono);
  }
</style>
