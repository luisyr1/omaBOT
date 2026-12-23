<script lang="ts">
  // Pregunta rica de un bot (#380): selección múltiple, varias preguntas por pasos o un
  // formulario. Los valores por defecto ya vienen puestos, así que se responde de un clic si
  // valen. Responde con `answer_form`; lo que la persona no toca vale su valor por defecto.
  import { tick, untrack } from 'svelte';
  import { formClean, formInitial, toggleOption } from './chat';
  import { store } from './store.svelte';
  import type { FormField, Question, QuestionForm } from './types';

  let { question, form }: { question: Question; form: QuestionForm } = $props();

  // El componente va con `{#key question.id}`: el formulario no cambia mientras vive.
  let values = $state(untrack(() => formInitial(form)));
  /** Respuesta propia de los campos que la admiten (`other`). */
  let own = $state<Record<string, string>>({});
  let step = $state(0);
  let busy = $state(false);
  let attempted = $state(false);
  let expired = $state(false);
  const disabled = $derived(busy || !store.connected || question.state !== 'pending' || expired);

  // El evento del chat puede llegar después del vencimiento.
  $effect(() => {
    const deadline = question.expires_at_ms;
    let timer: ReturnType<typeof setTimeout>;
    function checkExpiry() {
      const remaining = deadline == null ? Infinity : deadline - Date.now();
      expired = remaining <= 0;
      if (deadline != null && remaining > 0) timer = setTimeout(checkExpiry, Math.min(remaining, 2_147_483_647));
    }
    checkExpiry();
    return () => clearTimeout(timer);
  });

  const shown = $derived(form.steps ? [form.fields[step]] : form.fields);
  const last = $derived(!form.steps || step === form.fields.length - 1);

  /** Valores con la respuesta propia de cada campo dentro. */
  function withOwn(): Record<string, string[]> {
    const out = { ...values };
    for (const f of form.fields) {
      const extra = (own[f.id] ?? '').trim();
      if (!extra) continue;
      out[f.id] = f.kind === 'multi' ? [...(out[f.id] ?? []), extra] : [extra];
    }
    return formClean(out);
  }

  const answers = $derived(withOwn());
  const missing = $derived(shown.find(f => !f.optional && !answers[f.id]?.length));

  function pick(f: FormField, option: string) {
    if (f.kind === 'multi') values[f.id] = toggleOption(values[f.id] ?? [], option);
    else {
      values[f.id] = [option];
      own[f.id] = '';
    }
  }

  function unavailable() {
    if (question.expires_at_ms != null && Date.now() >= question.expires_at_ms) expired = true;
    return disabled;
  }

  async function submit(e: SubmitEvent & { currentTarget: HTMLFormElement }) {
    e.preventDefault();
    if (unavailable()) return;
    if (missing) {
      attempted = true;
      const element = e.currentTarget;
      await tick();
      element.querySelector<HTMLElement>('fieldset.invalid :is(input, button)')?.focus();
      return;
    }
    attempted = false;
    if (!last) {
      step += 1;
      return;
    }
    await send(answers);
  }
  async function send(values: Record<string, string[]>) {
    if (unavailable()) return;
    busy = true;
    // Tras el acuse, mantener el bloqueo hasta que desaparezca la tarjeta.
    busy = await store.answerForm(question, values);
  }
</script>

<form class="qform" onsubmit={submit}>
  {#if form.steps}
    <span class="progress">Paso {step + 1} de {form.fields.length}</span>
  {/if}
  {#each shown as f (f.id)}
    <fieldset class:invalid={attempted && missing === f}>
      <legend>{f.label}{#if f.optional}<span class="opt"> (opcional)</span>{/if}</legend>
      {#if attempted && missing === f}
        <span role="alert">Falta responder «{f.label}».</span>
      {/if}
      {#if (f.kind ?? 'text') === 'text'}
        <input
          value={values[f.id]?.[0] ?? ''}
          oninput={(e) => (values[f.id] = [(e.target as HTMLInputElement).value])}
          aria-label={f.label}
          {disabled}
        />
      {:else}
        <div class="choices" role={f.kind === 'multi' ? 'group' : 'radiogroup'} aria-label={f.label}>
          {#each f.options ?? [] as o (o)}
            {@const on = (values[f.id] ?? []).includes(o)}
            <button
              type="button"
              class="choice"
              class:on
              role={f.kind === 'multi' ? 'checkbox' : 'radio'}
              aria-checked={on}
              {disabled}
              onclick={() => pick(f, o)}
            >
              <span class="mark" class:round={f.kind !== 'multi'} aria-hidden="true"></span>
              {o}
            </button>
          {/each}
        </div>
        {#if f.other}
          <input
            bind:value={own[f.id]}
            oninput={() => f.kind !== 'multi' && own[f.id]?.trim() && (values[f.id] = [])}
            placeholder={f.kind === 'multi' ? 'Y además…' : 'U otra cosa…'}
            aria-label="Respuesta propia: {f.label}"
            {disabled}
          />
        {/if}
      {/if}
    </fieldset>
  {/each}
  {#if expired}
    <span role="status">La pregunta ha caducado.</span>
  {/if}
  <div class="actions">
    {#if form.skippable}
      <button type="button" class="btn" {disabled} onclick={() => send({})}>Saltar</button>
    {/if}
    {#if form.steps && step > 0}
      <button type="button" class="btn" {disabled} onclick={() => { attempted = false; step -= 1; }}>Atrás</button>
    {/if}
    <button
      class="btn primary"
      type="submit"
      {disabled}
    >
      {last ? (form.skippable ? 'Enviar preferencias' : 'Responder') : 'Siguiente'}
    </button>
  </div>
</form>

<style>
  .qform {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .progress {
    font-size: 13px;
    font-weight: 700;
    color: var(--muted);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  fieldset.invalid [role='alert'] {
    font-size: 13.5px;
    color: var(--red);
  }
  legend {
    padding: 0;
    margin-bottom: 8px;
    font-size: 14px;
    font-weight: 800;
    color: var(--soft);
  }
  .opt {
    margin-left: 0.3em;
    font-weight: 400;
    color: var(--muted);
  }
  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .choice {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    min-height: 40px;
    max-width: 100%;
    padding: 7px 16px 7px 12px;
    border: 1.5px solid var(--line);
    border-radius: var(--r-2);
    background: transparent;
    color: var(--text);
    font-weight: 700;
    font-size: 14.5px;
    text-align: left;
    overflow-wrap: anywhere;
    cursor: pointer;
    transition: border-color var(--t-1), background var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .choice:hover:not(:disabled) {
    border-color: var(--control-line);
  }
  .choice:active:not(:disabled) {
    transform: scale(0.97);
  }
  .choice.on {
    border-color: var(--blue);
    background: var(--neutral-wash);
    color: var(--text-strong);
  }
  .choice:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .mark {
    flex: none;
    width: 16px;
    height: 16px;
    padding: 2.5px;
    border: 1.5px solid var(--control-line);
    border-radius: 5px;
    background-color: transparent;
    background-clip: content-box;
    transition: background-color var(--t-2), border-color var(--t-1);
  }
  .mark.round {
    padding: 0;
    background-clip: border-box;
    border-radius: 50%;
    box-shadow: inset 0 0 0 3px var(--surface-2);
  }
  .on .mark {
    border-color: var(--blue);
    background-color: var(--blue);
  }
  input {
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
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    justify-content: flex-end;
  }
</style>
