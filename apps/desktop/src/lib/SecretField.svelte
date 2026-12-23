<script lang="ts">
  // Campo enmascarado de una petición de secreto (`secret_request`, #340). El valor va directo
  // al llavero del daemon con `provide_secret` y no se guarda en ningún sitio de la app: ni en
  // el store ni en el chat. «No dárselo» responde «No» (la única respuesta de texto que admite).
  //
  // Mientras se envía o sin conexión, los controles no se desactivan (`disabled` les quitaría el
  // foco): el campo queda de solo lectura y los botones, con `aria-disabled`. Si falla, lo escrito
  // sigue en el campo, oculto, para reintentar con Intro; Escape lo borra.
  import DecisionFailure from './DecisionFailure.svelte';
  import { SECRET_OFFLINE, SECRET_TOO_SHORT, secretFailure, secretTooShort } from './secret-entry';
  import { store } from './store.svelte';

  let { questionId, name }: { questionId: string; name: string } = $props();

  /** La misma petición puede verse a la vez en el chat y en «Te necesita». */
  const uid = $props.id();
  const errorId = `secret-error-${uid}`;
  let value = $state('');
  let busy = $state<'save' | 'refuse' | null>(null);
  let error = $state('');
  const unavailable = $derived(!!busy || !store.connected);

  async function send(kind: 'save' | 'refuse') {
    if (busy) return;
    if (!store.connected) return void (error = SECRET_OFFLINE);
    if (kind === 'save' && secretTooShort(value)) return void (error = SECRET_TOO_SHORT);
    busy = kind;
    error = '';
    try {
      await (kind === 'save' ? store.provideSecret(questionId, value) : store.refuseSecret(questionId));
      // Guardado: `busy` sigue puesto hasta que desaparezca la tarjeta.
      value = '';
    } catch (err) {
      error = secretFailure(err, store.connected);
      busy = null;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || e.isComposing || busy || (!value && !error)) return;
    // El primer Escape borra; con el campo vacío, el siguiente cierra el panel como siempre.
    e.preventDefault();
    value = '';
    error = '';
  }
</script>

<form
  class="secret"
  onsubmit={(e) => {
    e.preventDefault();
    void send('save');
  }}
>
  <DecisionFailure text={error} id={errorId} onclose={() => (error = '')} />
  <input
    type="password"
    autocomplete="off"
    spellcheck="false"
    bind:value
    oninput={() => (error = '')}
    onkeydown={onKey}
    placeholder={`Valor de $${name}`}
    aria-label={`Valor del secreto ${name}`}
    aria-describedby={error ? errorId : undefined}
    aria-invalid={error === SECRET_TOO_SHORT ? 'true' : undefined}
    readonly={unavailable}
  />
  <button class="btn primary" type="submit" aria-disabled={unavailable || secretTooShort(value)}>
    Guardar en el llavero
  </button>
  <button class="btn" type="button" aria-disabled={unavailable} onclick={() => void send('refuse')}>No dárselo</button>
</form>
<!-- Siempre presente: una región viva que nace con el texto no se anuncia. -->
<div class="foot">
<p class="progress" role="status">{busy === 'save' ? 'Guardando en el llavero…' : busy === 'refuse' ? 'Respondiendo…' : ''}</p>
<p class="note">
  Va directo al llavero del sistema: ni el bot ni el chat ven el valor. El bot lo recibirá como
  <code>${name}</code> en sus órdenes; puedes revocarlo en su pestaña «Secretos».
</p>
</div>

<style>
  .secret {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  input {
    flex: 1;
    min-width: 12em;
    padding: 8px 12px;
    border-radius: var(--r-2);
    border: 1.5px solid var(--line);
    background: var(--bg-dark);
    color: var(--text);
    font-size: 15px;
    font-family: var(--mono);
    outline: none;
  }
  input:focus {
    border-color: var(--control-line);
  }
  .btn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  .progress {
    margin: 0;
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  /* Ocupa el sitio de la nota: una línea más movería los botones que se acaban de pulsar. */
  .foot {
    position: relative;
  }
  .progress {
    position: absolute;
    inset: 0 0 auto;
  }
  .progress:not(:empty) + .note {
    visibility: hidden;
  }
  .note {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
  }
  code {
    font-family: var(--mono);
  }
</style>
