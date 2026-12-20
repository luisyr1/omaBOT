<script lang="ts">
  import interLicense from '@fontsource-variable/inter/LICENSE?url';
  import spaceLicense from '@fontsource-variable/space-grotesk/LICENSE?url';
  import nunitoLicense from '@fontsource/nunito/LICENSE?url';
  import monoLicense from '@fontsource/jetbrains-mono/LICENSE?url';
  import { setSkin, skinFrom, skinState, SKINS } from './skin';
  import { onMount } from 'svelte';
  import { detectOmarchy } from './omarchyBridge';
  import { language, languagePreference, setLanguagePreference, t, type LanguagePreference } from './i18n';

  onMount(() => { void detectOmarchy(); });

  function change(event: Event & { currentTarget: HTMLSelectElement }) {
    setSkin(skinFrom(event.currentTarget.value));
  }

  function changeLanguage(event: Event & { currentTarget: HTMLSelectElement }) {
    setLanguagePreference(event.currentTarget.value as LanguagePreference);
  }
</script>

<section class="page" aria-labelledby="appearance-title">
  <div class="page-inner">
    <header>
      <h1 id="appearance-title">{t('appearance.title', {}, $language)}</h1>
      <p class="lede">{t('appearance.description', {}, $language)}</p>
    </header>
    <div class="card">
      <label class="field">
        <span>{t('language.label', {}, $language)}</span>
        <select class="select" value={$languagePreference} onchange={changeLanguage}>
          <option value="system">{t('language.system', {}, $language)}</option>
          <option value="es">{t('language.spanish', {}, $language)}</option>
          <option value="en">{t('language.english', {}, $language)}</option>
        </select>
      </label>
      <label class="field">
        <span>{t('appearance.skin', {}, $language)}</span>
        <select class="select" value={$skinState.choice === 'omarchy' && !$skinState.available ? 'noche' : $skinState.choice} onchange={change}>
          {#each Object.keys(SKINS) as id (id)}
            <option value={id}>{t(`appearance.skin.${id}`, {}, $language)}</option>
          {/each}
          {#if $skinState.available}
            <option value="omarchy">Omarchy</option>
          {/if}
        </select>
      </label>
    </div>
    <p class="lede">
      {t('appearance.fontLicenses', {}, $language)}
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
