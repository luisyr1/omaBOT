<!--
  Pestaña «Permisos» del editor de agentes (#69): las reglas de permisos del bot, en orden,
  con su efecto (Permitir, Auto-revisar, Preguntar o Denegar) y su texto `Herramienta(alcance)`. Se
  añaden, editan, quitan y ordenan aquí y «Guardar reglas» manda la lista entera
  (`set_permission_rules`), que queda como versión de su configuración. Se recarga con cada
  `permission_rules_changed` si no hay cambios sin guardar. Una regla puede llevar detrás los
  orígenes de turno en los que vale (#342): `Bash(git push:*) @persona`.

  Vive dentro del <form> del editor: ningún botón es de envío y Enter en los campos no
  envía el formulario.
-->
<script lang="ts">
  import { untrack } from 'svelte';
  import { api, onDaemonEvent } from './api';
  import Autonomy from './Autonomy.svelte';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';
  import { codexMcpHint, judgeHelp, judgeLabel, noteAfterChoice, parsePermissionRule as parse, ruleText, severalMcpServers, undeclaredAccepted, undeclaredWarning } from './permissionrules';
  import type { ApprovalReviewStatus, PermissionEffect, PermissionMode, PermissionModeStatus, PermissionRule } from './types';

  let { botId, botName, developer, engine }: { botId: string; botName: string; developer: boolean; engine: string } = $props();

  interface Row {
    key: number;
    effect: PermissionEffect;
    text: string;
    note?: string;
  }

  const EFFECTS: { value: PermissionEffect; label: string }[] = [
    { value: 'allow', label: 'Permitir' },
    { value: 'review', label: 'Auto-revisar' },
    { value: 'ask', label: 'Preguntar' },
    { value: 'deny', label: 'Denegar' },
  ];

  /** Lo guardado en el daemon (null hasta la primera lectura). */
  let saved = $state<PermissionRule[] | null>(null);
  let rows = $state<Row[]>([]);
  let claudeAllowed = $state<string[]>([]);
  let error = $state<string | null>(null);
  let done = $state<string | null>(null);
  let busy = $state(false);
  let review = $state<ApprovalReviewStatus | null>(null);
  let reviewError = $state<string | null>(null);
  let reviewWriteError = $state<string | null>(null);
  let reviewBusy = $state(false);
  let mode = $state<PermissionModeStatus | null>(null);
  let modeError = $state<string | null>(null);
  let modeWriteError = $state<string | null>(null);
  let modeBusy = $state(false);

  let draftEffect = $state<PermissionEffect>('allow');
  let draftText = $state('');
  let nextKey = 0;

  const key = (list: { effect: PermissionEffect; text: string; note?: string }[]) =>
    JSON.stringify(list.map((r) => [r.effect, r.text.trim(), r.note ?? '']));
  const dirty = $derived(
    saved !== null && key(rows) !== key(saved.map((r) => ({ effect: r.effect, text: ruleText(r), note: r.note }))),
  );
  const draftError = $derived(draftText.trim() ? parse(draftText) : null);

  function show(rules: PermissionRule[], allowed?: string[]) {
    saved = rules;
    rows = rules.map((r) => ({ key: nextKey++, effect: r.effect, text: ruleText(r), note: r.note }));
    claudeAllowed = allowed ?? [];
  }

  // Carga al abrir y con cada cambio de fuera (otra ventana, «Siempre», una vuelta atrás…),
  // salvo que haya cambios sin guardar aquí.
  $effect(() => {
    void botId;
    void store.permissionRulesVersion[botId];
    untrack(() => {
      if (!dirty) void load();
    });
  });

  let refreshPermissions = () => {};
  $effect(() => {
    void botId;
    modeWriteError = null;
    reviewWriteError = null;
  });
  $effect(() => {
    const id = botId;
    const connected = store.connected;
    mode = null;
    modeError = null;
    modeBusy = false;
    review = null;
    reviewError = null;
    let alive = true;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    const loadMode = () => {
      const current = ++revision;
      if (!connected) return;
      if (untrack(() => modeBusy || reviewBusy)) return;
      api.permissionMode(id)
        .then((status) => { if (alive && current === revision) { mode = status; modeError = null; } })
        .catch((err) => { if (alive && current === revision) modeError = `No se pudo leer el modo: ${err}`; });
      api.approvalReview(id)
        .then((status) => { if (alive && current === revision) { review = status; reviewError = null; } })
        .catch((err) => { if (alive && current === revision) reviewError = `No se pudo leer el estado de la revisión automática de permisos: ${err}`; });
    };
    refreshPermissions = loadMode;
    loadMode();
    void onDaemonEvent((event) => {
      if (event.type === 'timeline_entry' && event.entry.bot_id === id && event.entry.kind === 'error'
        && event.entry.message.startsWith('Permisos automáticos en pausa:')) loadMode();
    }).then((dispose) => { if (alive) unlisten = dispose; else dispose(); });
    window.addEventListener('focus', loadMode);
    return () => { alive = false; ++revision; unlisten?.(); window.removeEventListener('focus', loadMode); };
  });

  async function changeMode(global: boolean, value: string) {
    if (modeBusy || !mode) return;
    if (value !== 'inherit' && value !== 'ask' && value !== 'auto') return;
    const next: PermissionMode | undefined = value === 'inherit' ? undefined : value;
    const id = botId;
    modeBusy = true;
    refreshPermissions();
    modeWriteError = null;
    try {
      const updated = await api.setPermissionMode(global ? undefined : id, next);
      if (id === botId) mode = global ? null : updated;
    } catch (err) {
      if (id === botId) {
        if (mode) mode = { ...mode };
        modeWriteError = `No se pudo cambiar el modo: ${err}`;
      }
    } finally {
      if (id === botId) { modeBusy = false; refreshPermissions(); }
    }
  }

  async function toggleReview() {
    if (!review || reviewBusy) return;
    const id = botId;
    reviewBusy = true;
    refreshPermissions();
    reviewWriteError = null;
    try {
      const status = await api.setApprovalReview(id, !review.enabled);
      if (id === botId) review = status;
    } catch (err) {
      if (id === botId) reviewWriteError = `No se pudo cambiar el estado de la revisión automática de permisos: ${err}`;
    } finally {
      if (id === botId) { reviewBusy = false; refreshPermissions(); }
    }
  }

  async function load() {
    try {
      const res = await api.listPermissionRules(botId);
      if (!dirty) show(res.rules, res.claude_allowed_tools);
      error = null;
    } catch (err) {
      error = `No se pudieron leer sus permisos: ${err}`;
    }
  }

  function add() {
    if (busy || typeof parse(draftText) === 'string') return;
    rows.push({ key: nextKey++, effect: draftEffect, text: draftText.trim() });
    draftText = '';
    done = null;
  }

  function move(i: number, by: number) {
    const j = i + by;
    if (j < 0 || j >= rows.length) return;
    [rows[i], rows[j]] = [rows[j], rows[i]];
  }

  function remove(i: number) {
    rows.splice(i, 1);
  }

  function discard() {
    if (saved) show(saved, claudeAllowed);
    error = null;
  }

  async function save() {
    if (busy || !dirty) return;
    const rules: PermissionRule[] = [];
    for (const [i, r] of rows.entries()) {
      const p = parse(r.text);
      if (typeof p === 'string') {
        error = `La regla ${i + 1} ${p}.`;
        return;
      }
      rules.push({
        tool: p.tool,
        scope: p.scope || undefined,
        effect: r.effect,
        note: r.note || undefined,
        origins: p.origins.length ? p.origins : undefined,
      });
    }
    busy = true;
    error = null;
    done = null;
    try {
      const res = await api.setPermissionRules(botId, rules);
      show(res.rules, res.claude_allowed_tools);
      done = 'Guardadas: quedan como versión nueva de su configuración.';
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  async function applyDeveloperRules() {
    if (!developer || !saved || busy || dirty || draftText.trim() || !store.connected) return;
    const id = botId;
    busy = true;
    done = null;
    error = null;
    try {
      const res = await api.applyDeveloperPermissionRules(id);
      if (id !== botId) return;
      show(res.rules, res.claude_allowed_tools);
      done = 'Reglas de programador aplicadas. Se conservan las que ya tenías.';
    } catch (err) {
      if (id === botId) error = `No se pudieron aplicar las reglas de programador: ${err}`;
    } finally {
      busy = false;
    }
  }

  const noEnter = (ev: KeyboardEvent) => ev.key === 'Enter' && ev.preventDefault();
</script>

<section class="card" data-permission-mode>
  <SectionHead title="Modo de permisos de {botName}">
    {#if mode}<span class="pill">{mode.effective === 'auto' ? 'Automático' : 'Preguntar'}</span>{/if}
  </SectionHead>
  <p class="hint">Automático es el valor por defecto. En turnos tuyos sin contaminación, aprueba lecturas verificadas y ediciones dentro del espacio del bot. Si no puede verificar una acción, pregunta.</p>
  {#if mode}
    {#if mode.pause_reason}
      <p role="status">Automático en pausa: {mode.pause_reason}. Ahora te pregunta.</p>
      <button type="button" class="btn apart" disabled={modeBusy || !store.connected} onclick={() => { if (window.confirm('Se activará Automático solo para este bot como excepción. Los cambios posteriores del modo del equipo no lo modificarán. ¿Quieres continuar?')) void changeMode(false, 'auto'); }}>Volver a activar Automático</button>
    {/if}
    {#key mode}
      <label class="setting">
        <span class="what"><span>Este bot</span></span>
        <select class="select" value={mode.override_mode ?? 'inherit'} disabled={modeBusy} onchange={(e) => changeMode(false, e.currentTarget.value)}>
          <option value="inherit">Heredar ({mode.global === 'auto' ? 'Automático' : 'Preguntar'})</option>
          <option value="ask">Preguntar</option>
          <option value="auto">Automático</option>
        </select>
      </label>
      <label class="setting">
        <span class="what"><span>Valor global (bots sin excepción)</span></span>
        <select class="select" value={mode.global} disabled={modeBusy} onchange={(e) => changeMode(true, e.currentTarget.value)}>
          <option value="ask">Preguntar</option>
          <option value="auto">Automático</option>
        </select>
      </label>
    {/key}
  {:else if !modeError}
    <p class="blank" role="status">Leyendo el modo de permisos…</p>
  {/if}
  {#if modeError}<p role="alert">{modeError}</p>{/if}
  {#if modeWriteError}<p role="alert">{modeWriteError}</p>{/if}
</section>

<Autonomy {botId} {botName} able={developer && engine === 'claude'} asks={mode?.effective === 'ask'} changes={mode} />

<section class="card">
  <SectionHead title="Qué puede hacer {botName} sin preguntarte">
    {#if saved}<span class="pill">{saved.length} {saved.length === 1 ? 'regla' : 'reglas'}</span>{/if}
  </SectionHead>
  <p class="hint">
    Cada regla dice qué hacer con una herramienta: <code>Herramienta(alcance)</code>, o solo
    <code>Herramienta</code> para cualquier alcance. Si varias encajan, gana Denegar, después Preguntar, Auto-revisar y Permitir. Sin regla se aplica el modo de permisos. Lo prohibido (fusionar, forzar un push, secretos…) nunca se permite, diga lo que diga una regla.
    Escribir en las rutas protegidas (sus instrucciones, <code>AGENTS.md</code>, <code>.omabot/</code>, los flujos
    de CI, los hooks de git, <code>~/.ssh</code>…) se te pregunta siempre, una vez cada vez.
  </p>
  <details class="more">
    <summary>Ejemplos y quién lo pide</summary>
    <p class="hint">
      Ejemplos: <code>Bash(git status*)</code>, <code>Edit(src/**)</code>, <code>WebFetch(domain:docs.rs)</code>,
      <code>pr_create</code>. Con <code>@persona</code> detrás, solo vale cuando lo pides tú en el chat (también
      <code>@bot</code>, <code>@rutina</code>, <code>@ronda</code>, <code>@forja</code>, <code>@api</code>, <code>@reanudacion</code>,
      <code>@sistema</code>): <code>Bash(git push:*) @persona</code>.
    </p>
  </details>
  {#if claudeAllowed.length}
    <p class="hint">
      Claude Code las tiene permitidas de antemano:
      {#each claudeAllowed as t, i (i)}<code>{t}</code>{i < claudeAllowed.length - 1 ? ', ' : ''}{/each}.
    </p>
  {/if}

  <div class="rule-list">
  {#if !saved}
    {#if !error}<p class="blank" role="status">Leyendo sus permisos…</p>{/if}
  {:else}
    {#if developer}
      <p class="hint">Añade los permisos de serie que falten. El conjunto se limita a la carpeta de trabajo verificada de la tarea.</p>
      <button type="button" class="btn"
        disabled={dirty || busy || !!draftText.trim() || !store.connected}
        onclick={applyDeveloperRules}>Aplicar reglas de programador</button>
    {/if}
    {#if !rows.length}
      <p class="blank">Sin reglas: se aplica el modo de permisos efectivo.</p>
    {:else}
      <ol class="rules">
        {#each rows as r, i (r.key)}
          {@const bad = parse(r.text)}
          {@const codexHint = codexMcpHint(engine, r.effect, r.text)}
          {@const undeclared = undeclaredAccepted(engine, r.effect, r.text, r.note)}
          <li>
            <div class="row">
              <span class="n">{i + 1}</span>
              <select class="select effect {r.effect}" bind:value={r.effect} disabled={busy} aria-label="Efecto de la regla {i + 1}">
                {#each EFFECTS as e (e.value)}<option value={e.value}>{e.label}</option>{/each}
              </select>
              <input
                class="input mono"
                class:invalid={typeof bad === 'string'}
                bind:value={r.text}
                disabled={busy}
                aria-label="Regla {i + 1}"
                spellcheck="false"
                onkeydown={noEnter}
              />
              <button type="button" class="icon" title="Subir" aria-label="Subir la regla {i + 1}" disabled={busy || i === 0} onclick={() => move(i, -1)}>↑</button>
              <button
                type="button"
                class="icon"
                title="Bajar"
                aria-label="Bajar la regla {i + 1}"
                disabled={busy || i === rows.length - 1}
                onclick={() => move(i, 1)}>↓</button
              >
              <button type="button" class="icon danger" title="Quitar" aria-label="Quitar la regla {i + 1}" disabled={busy} onclick={() => remove(i)}>×</button>
            </div>
            {#if typeof bad === 'string'}
              <small class="bad-text">Esta regla {bad}.</small>
            {/if}
            {#if typeof bad !== 'string' && bad.scope.startsWith('worktree:')}
              <small class="hint">Solo en la carpeta de trabajo de la tarea.</small>
            {/if}
            {#if codexHint}
              <small class="note">{codexHint}</small>
            {/if}
            {#if undeclared !== null}
              <label class="note undeclared">
                <input type="checkbox" checked={undeclared} disabled={busy}
                  onchange={(e) => (r.note = noteAfterChoice(r.text, e.currentTarget.checked))} />
                <span>{undeclaredWarning}</span>
              </label>
            {/if}
            {#if r.note}
              <small class="note">{r.note}</small>
            {/if}
          </li>
        {/each}
      </ol>
      {#if engine === 'codex' && severalMcpServers(rows)}
        <p class="hint">
          Has permitido herramientas de más de un servidor. Lo que el bot lea en uno podría acabar en una consulta
          al otro sin que omaBOT lo vea.
        </p>
      {/if}
    {/if}

    <div class="row add">
      <select class="select effect {draftEffect}" bind:value={draftEffect} disabled={busy} aria-label="Efecto de la regla nueva">
        {#each EFFECTS as e (e.value)}<option value={e.value}>{e.label}</option>{/each}
      </select>
      <input
        class="input mono"
        class:invalid={typeof draftError === 'string'}
        bind:value={draftText}
        disabled={busy}
        placeholder="Bash(git status*)"
        aria-label="Regla nueva"
        spellcheck="false"
        onkeydown={(ev) => {
          if (ev.key === 'Enter') {
            ev.preventDefault();
            add();
          }
        }}
      />
      <button type="button" class="btn" disabled={busy || !draftText.trim() || typeof draftError === 'string'} onclick={add}
        >Añadir regla</button
      >
    </div>
    {#if typeof draftError === 'string'}
      <small class="bad-text">La regla nueva {draftError}.</small>
    {/if}

    {#if error}
      <p class="result bad" role="alert">{error}</p>
    {:else if done}
      <p class="result ok" role="status">{done}</p>
    {/if}

    <div class="row foot">
      {#if dirty}<span class="hint">Cambios sin guardar.</span>{/if}
      <span class="spacer"></span>
      <button type="button" class="btn" disabled={!dirty || busy} onclick={discard}>Descartar</button>
      <button type="button" class="btn primary" disabled={!dirty || busy || !store.connected} onclick={save}
        >{busy ? 'Guardando…' : 'Guardar reglas'}</button
      >
    </div>
  {/if}
  {#if error && !saved}
    <p class="result bad" role="alert">{error}</p>
  {/if}
  </div>
</section>

<section class="card">
  <SectionHead title="{judgeLabel} de {botName}">
    {#if review}<span class="pill {review.enabled ? 'ok' : 'off'}">{review.enabled ? 'Activado' : 'Desactivado'}</span>{/if}
  </SectionHead>
  <p class="hint">
    {judgeHelp} Los motivos quedan en la actividad del bot o de su tarea.
  </p>
  {#if review}
    <p class="hint">
      Presupuesto compartido al consultar: {review.used_today} de {review.daily_limit} juicios usados hoy (UTC).
    </p>
    <button class="btn apart" type="button" disabled={reviewBusy} onclick={toggleReview}>
      {review.enabled ? 'Desactivar revisión automática de permisos' : 'Activar revisión automática de permisos'}
    </button>
  {:else if !reviewError}
    <p class="blank" role="status">Leyendo el estado de la revisión automática de permisos…</p>
  {/if}
  {#if reviewError}<p role="alert">{reviewError}</p>{/if}
  {#if reviewWriteError}<p role="alert">{reviewWriteError}</p>{/if}
</section>

<style>
  .hint {
    margin: 6px 0 0;
    line-height: 1.5;
  }
  .rule-list {
    display: grid;
    gap: 10px;
    margin-top: 16px;
    padding-top: 16px;
    border-top: 1px solid var(--line);
  }
  .rule-list > .btn {
    justify-self: start;
  }
  .apart {
    margin-top: 12px;
    white-space: normal;
  }
  code {
    font-family: var(--mono);
    font-size: 12.5px;
  }
  .rules {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .row .input {
    flex: 1 1 160px;
    min-width: 0;
    padding: 8px 12px;
  }
  .effect {
    flex: none;
    width: 140px;
    padding: 8px 34px 8px 12px;
    font-weight: 800;
    font-size: 14px;
  }
  .effect.allow {
    color: var(--green);
  }
  .effect.ask {
    color: var(--yellow);
  }
  .effect.deny {
    color: var(--red);
  }
  .n {
    flex: none;
    width: 18px;
    text-align: right;
    font-size: 12px;
    font-weight: 800;
    color: var(--muted);
  }
  .invalid {
    border-color: var(--red);
  }
  .icon {
    flex: none;
    width: 32px;
    height: 32px;
    border: 2px solid var(--line);
    background: var(--surface);
    color: var(--text);
    border-radius: 10px;
    font-weight: 800;
    cursor: pointer;
  }
  .icon:hover:not(:disabled) {
    border-color: var(--control-line);
  }
  .icon:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .icon.danger {
    color: var(--red);
  }
  .note,
  .bad-text {
    display: block;
    margin: 4px 0 0 26px;
    font-size: 12.5px;
    font-weight: 600;
  }
  .note {
    color: var(--muted);
  }
  .undeclared {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    cursor: pointer;
  }
  .bad-text {
    color: var(--red);
  }
  .add {
    margin-top: 14px;
  }
  .empty {
    margin: 4px 0 0;
  }
  /* Con poco ancho, el texto de la regla baja a su línea y se lee entero. */
  @container agent-editor (max-width: 560px) {
    .rules .row,
    .row.add {
      flex-wrap: wrap;
    }
    .rules .effect,
    .add .effect {
      flex: 1 1 calc(100% - 40px);
    }
  }
  .foot {
    margin-top: 14px;
  }
  .spacer {
    flex: 1;
  }
</style>
