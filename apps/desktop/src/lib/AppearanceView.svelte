<script lang="ts">
  import interLicense from '@fontsource-variable/inter/LICENSE?url';
  import spaceLicense from '@fontsource-variable/space-grotesk/LICENSE?url';
  import nunitoLicense from '@fontsource/nunito/LICENSE?url';
  import monoLicense from '@fontsource/jetbrains-mono/LICENSE?url';
  import { mascotThemeFor, setSkin, skinFrom, skinState, SKINS } from './skin';
  import { skinVariables, withSkinFade } from './skinPreview';
  import { onMount } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { lookFor } from './look';
  import { store } from './store.svelte';
  import { detectOmarchy } from './omarchyBridge';
  import { language, languagePreference, setLanguagePreference, t, type LanguagePreference } from './i18n';

  let variables = $state<Record<string, string>>({});
  onMount(() => {
    void detectOmarchy();
    variables = Object.fromEntries(Object.keys(SKINS).map((id) => [id, skinVariables(id)]));
  });

  const chosen = $derived($skinState.choice === 'omarchy' && !$skinState.available ? 'noche' : $skinState.choice);
  const options = $derived([
    ...Object.keys(SKINS).map((id) => ({ id, name: t(`appearance.skin.${id}`, {}, $language) })),
    ...($skinState.available ? [{ id: 'omarchy', name: 'Omarchy' }] : []),
  ]);
  // Tu propio equipo en la miniatura; sin bots todavía, la mascota por defecto.
  const cast = $derived(store.bots.length ? store.botOrder.slice(0, 3).map(lookFor) : [lookFor(undefined)]);

  function change(id: string) {
    withSkinFade(() => setSkin(skinFrom(id)));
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
    <fieldset>
      <legend>{t('appearance.skin', {}, $language)}</legend>
      <div class="skins">
        {#each options as { id, name } (id)}
          <label class="skin" data-option={id}>
            <input type="radio" name="skin" value={id} checked={chosen === id} onchange={() => change(id)} />
            <!-- Miniatura de la app con las variables de cada piel; Omarchy solo se conoce al usarlo. -->
            <span class="mini" class:unknown={id === 'omarchy' && chosen !== 'omarchy'} style={id === 'omarchy' && chosen !== 'omarchy' ? variables.noche : variables[id]} aria-hidden="true">
              <span class="m-rail"><i></i><i></i><i></i></span>
              <span class="m-side">
                {#each cast as look, i (i)}
                  <span class="m-bot" class:on={i === 0}><Mascot {...look} size={20} pad={1} still mascotTheme={mascotThemeFor(skinFrom(id), $skinState.theme)} /><i></i></span>
                {/each}
              </span>
              <span class="m-chat">
                <b>omaBOT</b>
                <span class="m-line"></span><span class="m-line short"></span>
                <span class="m-user"></span>
                <span class="m-box"><i></i></span>
              </span>
            </span>
            <span class="skin-name"><span class="dot" aria-hidden="true"></span>{name}</span>
          </label>
        {/each}
      </div>
    </fieldset>
    <label class="field language">
      <span>{t('language.label', {}, $language)}</span>
      <select class="select" value={$languagePreference} onchange={changeLanguage}>
        <option value="system">{t('language.system', {}, $language)}</option>
        <option value="es">{t('language.spanish', {}, $language)}</option>
        <option value="en">{t('language.english', {}, $language)}</option>
      </select>
    </label>
    <p class="licenses">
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
  fieldset { min-width: 0; margin: 0; padding: 0; border: 0; }
  legend { margin-bottom: 12px; padding: 0; color: var(--text-strong); font-size: 17px; font-weight: 800; }
  .skins { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 190px), 1fr)); gap: 18px; }
  .skin { position: relative; display: grid; gap: 10px; cursor: pointer; }
  /* El control nativo cubre la tarjeta, transparente: recibe el clic, el foco y las flechas. */
  .skin input { position: absolute; inset: 0; z-index: 1; width: 100%; height: 100%; margin: 0; opacity: 0; cursor: pointer; }
  .mini {
    display: grid;
    grid-template-columns: 16px 62px minmax(0, 1fr);
    height: 158px;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--r-3);
    background: var(--bg);
    font-family: var(--sans);
    box-shadow: var(--lift-1);
    transition: transform var(--t-2) var(--ease-out);
  }
  .mini.unknown { filter: saturate(0.35); }
  .skin:hover .mini { transform: translateY(-3px); }
  .skin:active .mini { transform: scale(0.98); }
  .skin:has(input:checked) .mini { outline: 3px solid var(--text-strong); outline-offset: 3px; }
  .skin:has(input:focus-visible) .skin-name { outline: 2px solid var(--cyan); outline-offset: 3px; }
  .m-rail { display: flex; flex-direction: column; align-items: center; gap: 7px; padding-top: 12px; border-right: 1px solid var(--line); }
  .m-rail i { width: 6px; height: 6px; border-radius: 2px; background: var(--muted); }
  .m-rail i:first-child { background: var(--blue); }
  .m-side { display: flex; flex-direction: column; gap: 4px; padding: 10px 5px; background: var(--bg-dark); border-right: 1px solid var(--line); }
  .m-bot { display: flex; align-items: center; gap: 4px; padding: 2px; border-radius: 7px; }
  .m-bot.on { background: var(--surface); }
  .m-bot i { flex: 1; height: 4px; margin-right: 4px; border-radius: 4px; background: var(--muted); opacity: 0.7; }
  .m-chat { display: flex; flex-direction: column; gap: 7px; min-width: 0; padding: 10px 12px; }
  .m-chat b { margin-bottom: 4px; color: var(--text-strong); font-family: var(--heading); font-size: 13px; }
  .m-line { width: 86%; height: 5px; border-radius: 5px; background: var(--text); opacity: 0.75; }
  .m-line.short { width: 58%; }
  .m-user { align-self: flex-end; width: 52%; height: 20px; border-radius: 9px 9px 3px 9px; background: var(--user); }
  .m-box { display: flex; justify-content: flex-end; align-items: center; height: 22px; margin-top: auto; padding: 4px; border: 1px solid var(--control-line); border-radius: 9px; background: var(--surface); }
  .m-box i { width: 14px; height: 12px; border-radius: 5px; background: var(--blue); }
  .skin-name { display: inline-flex; align-items: center; justify-self: start; gap: 9px; padding: 2px 6px 2px 2px; border-radius: var(--r-1); color: var(--muted); font-weight: 800; }
  .skin:has(input:checked) .skin-name { color: var(--text-strong); }
  .dot { width: 16px; height: 16px; border: 2px solid var(--control-line); border-radius: 50%; transition: border-width var(--t-2) var(--ease-spring); }
  .skin:has(input:checked) .dot { border-width: 5px; border-color: var(--blue); }
  .language { max-width: 340px; }
  .licenses { margin: 0; color: var(--muted); font-size: 13px; line-height: 1.5; }
  @media (prefers-reduced-motion: reduce) {
    .skin:hover .mini, .skin:active .mini { transform: none; }
  }
</style>
