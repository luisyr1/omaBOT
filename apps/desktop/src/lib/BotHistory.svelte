<!--
  Pestaña «Historial» del editor de agentes (#201): arriba, los cambios de configuración que
  otros agentes proponen para este (`bot_update`), con su diff y los botones Aceptar y
  Rechazar (confirmación aquí mismo); los que tocan `dev` o `coordination` o aflojan los
  permisos van resaltados. Debajo, las versiones de su configuración (alma, instrucciones,
  motor, modelo, capacidades y permisos) con el diff de cada una y «Volver a esta versión», que crea otra.

  Todo va al momento al daemon, no con «Guardar cambios». Vive dentro del <form> del editor:
  ningún botón es de envío.
-->
<script lang="ts">
  import { api } from './api';
  import { fromPhrase } from './bot-edit';
  import { permissionInfo } from './bot-draft';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';
  import { CONFIG_FIELD_LABELS, type Bot, type BotProposal, type BotVersion, type ConfigChange } from './types';

  interface Props {
    botId: string;
    /** Se ha aplicado una configuración nueva (propuesta aceptada o vuelta atrás). */
    onApplied: (bot: Bot) => void | Promise<void>;
    onApplying?: (value: boolean) => void;
    /** ¿Hay cambios sin guardar en el formulario? Se perderían al aplicar otra configuración. */
    dirty: boolean;
  }
  let { botId, onApplied, dirty, onApplying = () => {} }: Props = $props();

  let versions = $state<BotVersion[]>([]);
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** Propuesta pendiente de confirmar el rechazo. */
  let rejecting = $state<string | null>(null);
  let accepting = $state<string | null>(null);
  let edits = $state<string[]>([]);
  /** Versión pendiente de confirmar la vuelta atrás. */
  let reverting = $state<number | null>(null);
  /** Versiones desplegadas (con su diff a la vista). */
  let open = $state<Record<number, boolean>>({});
  let done = $state<string | null>(null);

  const proposals = $derived(store.botProposals.filter((p) => p.bot_id === botId));
  const latest = $derived(versions[0]?.version);

  // Carga al abrir y cada vez que cambia su configuración o sus propuestas.
  $effect(() => {
    void store.botConfigVersion[botId];
    void load();
  });

  async function load() {
    try {
      versions = await api.listBotVersions(botId);
      if (versions.some(v => v.proposal_id) && store.connection.capabilities?.includes('bot_edit')) {
        edits = (await api.listBotProposals(true, botId)).filter(p => fromPhrase(p.proposed_by)).map(p => p.id);
      }
      error = null;
    } catch (err) {
      error = `No se pudo leer su historial: ${err}`;
    }
  }

  function who(id: string): string {
    return store.botById(id)?.name ?? 'Un agente retirado';
  }

  function when(ms: number): string {
    return new Date(ms).toLocaleString('es', { dateStyle: 'medium', timeStyle: 'short' });
  }

  function source(v: BotVersion): string {
    switch (v.source) {
      case 'initial':
        return 'Primera versión registrada';
      case 'manual':
        return 'Cambio tuyo';
      case 'proposal':
        return v.proposal_id && edits.includes(v.proposal_id) ? 'Cambio por frase aceptado' : 'Propuesta aceptada';
      case 'revert':
        return v.reverted_to ? `Vuelta a la versión ${v.reverted_to}` : 'Vuelta atrás';
      case 'approval':
        return 'Regla de «Siempre» en una petición de permiso';
    }
  }

  async function run(op: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = null;
    done = null;
    try {
      await op();
    } catch (err) {
      error = String(err);
      // Puede que ya estuviera decidida o que la configuración haya cambiado: se recarga.
      store.botProposals = await api.listBotProposals().catch(() => store.botProposals);
    } finally {
      busy = false;
      void load();
    }
  }

  const accept = (p: BotProposal) =>
    run(async () => {
      if (dirty || !store.connected) return;
      onApplying(true);
      try {
        const res = await (fromPhrase(p.proposed_by) ? api.acceptBotEdit(p.id) : api.acceptBotProposal(p.id));
        store.botProposals = store.botProposals.filter((x) => x.id !== p.id);
        await onApplied(res.bot);
        done = `Aplicada: ahora está en la versión ${res.proposal.applied_version ?? '—'}.`;
      } finally {
        onApplying(false);
      }
    });

  const reject = (p: BotProposal) =>
    run(async () => {
      await api.rejectBotProposal(p.id);
      store.botProposals = store.botProposals.filter((x) => x.id !== p.id);
      rejecting = null;
      done = 'Rechazada: su configuración no cambia.';
    });

  const revert = (v: BotVersion) =>
    run(async () => {
      if (dirty || !store.connected) return;
      onApplying(true);
      try {
        const res = await api.revertBot(botId, v.version);
        reverting = null;
        await onApplied(res.bot);
        done = `Vuelta a la versión ${v.version}: queda como versión ${res.version.version}.`;
      } finally {
        onApplying(false);
      }
    });
</script>

{#snippet diff(changes: ConfigChange[])}
  {#each changes as c (c.field)}
    <div class="change" class:sensitive={c.sensitive}>
      <span class="field">
        {CONFIG_FIELD_LABELS[c.field] ?? c.field}
        {#if c.sensitive}<span class="pill bad"
            >{c.field === 'permissions' ? 'Sensible: afloja los permisos' : 'Sensible: cambia capacidades'}</span
          >{/if}
      </span>
      <pre class="diff">{#each c.diff as l, i (i)}<span class="l {l.op}"
            >{l.op === 'add' ? '+ ' : l.op === 'remove' ? '- ' : l.op === 'skip' ? '… ' : '  '}{l.text}</span
          >{/each}</pre>
    </div>
  {/each}
{/snippet}

{#if proposals.length}
  <section class="card" aria-labelledby="bp-title">
    <SectionHead id="bp-title" title="Cambios propuestos"
      hint="Un agente no puede cambiar la configuración de otro ni la suya: lo propone y tú decides. Lo que aceptes se aplica y queda como versión; siempre puedes volver atrás.">
      <span class="pill warn">{proposals.length} {proposals.length === 1 ? 'pendiente' : 'pendientes'}</span>
    </SectionHead>
    {#if dirty}
      <p class="result warn" role="status">Guarda o deshaz tus cambios en el formulario antes de aceptar.</p>
    {/if}
    <ul class="list">
      {#each proposals as p (p.id)}
        <li class:sensitive={p.changes.some((c) => c.sensitive)}>
          <div class="meta">
            <span class="who">{fromPhrase(p.proposed_by) ? 'Tu cambio por frase' : who(p.proposed_by)}</span>
            <span>{when(p.created_at_ms)}</span>
            {#if p.proposed_by === p.bot_id}<span class="self">para sí mismo</span>{/if}
          </div>
          <p class="reason"><span>Por qué:</span> {p.reason}</p>
          {@render diff(p.changes)}
          {#if fromPhrase(p.proposed_by)}
            {#each p.changes.filter(c => c.field === 'capabilities') as change}
              {#each change.diff.filter(line => line.op === 'add' || line.op === 'remove') as line}
                <p>{line.op === 'add' ? 'Conceder' : 'Retirar'} · {line.text} — {permissionInfo(line.text, [])?.allows}</p>
              {/each}
            {/each}
          {/if}
          {#if accepting === p.id}
            <div class="row confirm">
              <span>¿Aplicar todos los cambios que ves arriba, incluidos los permisos indicados?</span>
              <button type="button" class="btn" onclick={() => accepting = null}>Cancelar</button>
              <button type="button" class="btn primary" disabled={busy || dirty || !store.connected}
                onclick={() => accept(p)}>Confirmar y aplicar</button>
            </div>
          {:else if rejecting === p.id}
            <div class="row confirm" role="alert">
              <span>¿Rechazar este cambio? Su configuración no cambiará.</span>
              <span class="spacer"></span>
              <button type="button" class="btn" onclick={() => (rejecting = null)}>Cancelar</button>
              <button type="button" class="btn danger armed" disabled={busy || !store.connected} onclick={() => reject(p)}>Rechazar</button>
            </div>
          {:else}
            <div class="row">
              <button
                type="button"
                class="btn primary"
                disabled={busy || dirty || !store.connected}
                onclick={() => fromPhrase(p.proposed_by) ? accepting = p.id : accept(p)}>Aceptar</button
              >
              <span class="spacer"></span>
              <button type="button" class="link danger" onclick={() => (rejecting = p.id)}>Rechazar</button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

<section class="card" aria-labelledby="bv-title">
  <SectionHead id="bv-title" title="Versiones"
    hint="Cada cambio de alma, instrucciones, motor, modelo o capacidades queda aquí. Volver a una versión crea otra nueva; no se borra nada.">
    {#if latest}<span class="pill ok">actual: v{latest}</span>{/if}
  </SectionHead>
  <ul class="list versions">
    {#each versions as v (v.version)}
      <li class:current={v.version === latest}>
        <div class="meta">
          <span class="who">v{v.version}</span>
          <span>{source(v)}</span>
          <span>{when(v.created_at_ms)}</span>
        </div>
        {#if v.changes?.length}
          <div class="row">
            <button type="button" class="link" onclick={() => (open[v.version] = !open[v.version])}>
              {open[v.version] ? 'Ocultar cambios' : `Ver cambios (${v.changes.map((c) => CONFIG_FIELD_LABELS[c.field] ?? c.field).join(', ')})`}
            </button>
          </div>
          {#if open[v.version]}{@render diff(v.changes)}{/if}
        {/if}
        {#if v.version !== latest}
          {#if reverting === v.version}
            <div class="row confirm" role="alert">
              <span>¿Volver a la versión {v.version}? Se creará una versión nueva con esa configuración.</span>
              <span class="spacer"></span>
              <button type="button" class="btn" onclick={() => (reverting = null)}>Cancelar</button>
              <button type="button" class="btn primary" disabled={busy || dirty} onclick={() => revert(v)}>Volver</button>
            </div>
          {:else}
            <div class="row">
              <button type="button" class="link" disabled={!store.connected} onclick={() => (reverting = v.version)}
                >Volver a esta versión</button
              >
            </div>
          {/if}
        {/if}
      </li>
    {:else}
      <li class="blank">Aún no hay versiones.</li>
    {/each}
  </ul>
  {#if error}
    <p class="result bad" role="alert">{error}</p>
  {:else if done}
    <p class="result ok" role="status">{done}</p>
  {/if}
</section>

<style>
  .result.warn {
    color: var(--yellow);
    margin: 10px 0 0;
  }
  .list {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .list li {
    padding: 10px 0;
    border-bottom: 1px solid var(--line);
  }
  /* Las versiones cuelgan de una línea, con la actual marcada. */
  .versions li {
    position: relative;
    padding: 0 0 18px 26px;
    border-bottom: 0;
  }
  .versions li.blank {
    padding: 20px 16px;
  }
  .versions li:not(.blank)::before {
    content: '';
    position: absolute;
    top: 4px;
    left: 0;
    width: 10px;
    height: 10px;
    border: 2px solid var(--control-line);
    border-radius: 50%;
    background: var(--surface);
  }
  .versions li.current::before {
    border-color: var(--green);
    background: var(--green);
  }
  .versions li:not(.blank, :last-child)::after {
    content: '';
    position: absolute;
    top: 18px;
    bottom: -4px;
    left: 4.5px;
    width: 1px;
    background: var(--line);
  }
  .list li:last-child {
    border-bottom: 0;
  }
  .list li.sensitive {
    border-left: 3px solid var(--red);
    padding-left: 10px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
    font-weight: 800;
    color: var(--muted);
  }
  .who {
    color: var(--cyan);
  }
  .self {
    color: var(--yellow);
  }
  .reason {
    margin: 4px 0 0;
    font-size: 13px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .reason span {
    font-weight: 800;
  }
  .change {
    margin-top: 8px;
  }
  .field {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    font-weight: 800;
    color: var(--text);
  }
  .diff {
    margin: 4px 0 0;
    padding: 8px 10px;
    background: var(--bg-dark);
    border-radius: 10px;
    font-family: var(--mono);
    font-size: 12.5px;
    line-height: 1.45;
    max-height: 320px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .l {
    display: block;
  }
  .l.add {
    color: var(--green);
  }
  .l.remove {
    color: var(--red);
  }
  .l.skip {
    color: var(--muted);
    font-style: italic;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 8px;
  }
  .spacer {
    flex: 1;
  }
  .confirm {
    font-weight: 700;
    color: var(--red);
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--blue);
    font-weight: 800;
    cursor: pointer;
    font-size: 13px;
  }
  .link:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .link.danger {
    color: var(--red);
  }
</style>
