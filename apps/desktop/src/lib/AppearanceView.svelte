<script lang="ts">
  import interLicense from '@fontsource-variable/inter/LICENSE?url';
  import spaceLicense from '@fontsource-variable/space-grotesk/LICENSE?url';
  import nunitoLicense from '@fontsource/nunito/LICENSE?url';
  import monoLicense from '@fontsource/jetbrains-mono/LICENSE?url';
  import { setSkin, skinFrom, skinState, SKINS } from './skin';
  import { onMount } from 'svelte';
  import { detectOmarchy } from './omarchyBridge';

  onMount(() => { void detectOmarchy(); });

  function change(event: Event & { currentTarget: HTMLSelectElement }) {
    setSkin(skinFrom(event.currentTarget.value));
  }
</script>

<section class="page" aria-labelledby="appearance-title">
  <div class="page-inner">
    <header>
      <h1 id="appearance-title">Apariencia</h1>
      <p class="lede">La piel se guarda en este cliente y no cambia la disposición.</p>
    </header>
    <div class="card">
      <label class="field">
        <span>Piel</span>
        <select class="select" value={$skinState.choice === 'omarchy' && !$skinState.available ? 'noche' : $skinState.choice} onchange={change}>
          {#each Object.entries(SKINS) as [id, label] (id)}
            <option value={id}>{label}</option>
          {/each}
          {#if $skinState.available}
            <option value="omarchy">Omarchy</option>
          {/if}
        </select>
      </label>
    </div>
    <p class="lede">
      Licencias de las fuentes:
      <a href={nunitoLicense} download="Nunito-OFL.txt">Nunito</a>,
      <a href={interLicense} download="Inter-OFL.txt">Inter</a>,
      <a href={spaceLicense} download="Space-Grotesk-OFL.txt">Space Grotesk</a> y
      <a href={monoLicense} download="JetBrains-Mono-OFL.txt">JetBrains Mono</a>.
    </p>
  </div>
</section>

<style>
  a { color: var(--blue); }
</style>
