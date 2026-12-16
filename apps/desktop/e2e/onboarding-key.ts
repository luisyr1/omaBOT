import { mount, tick, unmount } from 'svelte';
import Onboarding from '../src/lib/Onboarding.svelte';
import { api } from '../src/lib/api';
import { store } from '../src/lib/store.svelte';
import type { EngineEntry } from '../src/lib/types';

const missing: EngineEntry = {
  id: 'openai', display_name: 'OpenAI', kind: 'api', status: { state: 'needs_api_key' },
  available: false, models: [], needs_api_key: true, has_api_key: false,
  default_base_url: 'https://api.openai.com/v1',
};
const previous: EngineEntry = { ...missing, status: { state: 'unchecked' }, has_api_key: true };
const profile = '/perfil-prueba/omabotd.sock';

export async function checkUnacknowledgedKeySave(target: HTMLElement) {
  store.connection = { state: 'connected', socket: profile };
  store.engines = { engines: [missing], default_engine: missing.id, checked_at_ms: 0 };
  const key = () => target.querySelector<HTMLInputElement>('#guide-key');
  const button = (label: string) => [...target.querySelectorAll('button')]
    .find((entry) => entry.textContent?.trim() === label);
  const checkButton = () => button('Comprobar guardado');
  let saves = 0;
  let checks = 0;
  let sentAttempt: string | undefined;
  let sameAttempt = true;
  api.saveGuideEngineKey = async (_engine, _url, _key, attempt) => {
    saves++;
    sameAttempt &&= !!attempt && attempt !== sentAttempt;
    sentAttempt = attempt;
    if (saves === 2) throw { kind: 'daemon', code: 'conflict' };
    throw { kind: 'transport' };
  };
  api.checkGuideEngineKeySave = async (engine, attempt) => {
    sameAttempt &&= engine === missing.id && attempt === sentAttempt && !!attempt;
    checks++;
    if (checks === 1) throw { kind: 'transport' };
    if (checks === 2) return { type: 'done' };
    if (checks === 3) throw { kind: 'daemon', code: 'bad_request' };
    return { type: 'engine', engine: previous };
  };
  const props = {
      bot: { id: 'coordi', name: 'Coordi', engine: 'default', mascot_seed: 1, created_at_ms: 0 },
      savedEngine: missing.id, onSkip: async () => {}, onComplete: () => {},
  };
  const app = mount(Onboarding, { target, props });
  const settle = async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
    await tick();
  };
  try {
    await tick();
    key()!.value = 'clave-ficticia';
    key()!.form!.requestSubmit();
    await settle();
    const retryAfterFailure = checkButton()?.disabled === false &&
      key()?.disabled === true && key()?.value === 'clave-ficticia' && checks === 1;
    key()!.form!.requestSubmit();
    await settle();
    const pendingCannotResubmit = saves === 1;
    // Al reconectar llega el catálogo con una referencia que ya existía.
    store.engines = { engines: [previous], default_engine: missing.id, checked_at_ms: 1 };
    await tick();
    const stayedAfterCatalog = key()?.value === 'clave-ficticia' && !target.querySelector('#guide-mascot');
    checkButton()!.click();
    await settle();
    const stayedAfterNoReceipt = key()?.value === 'clave-ficticia' &&
      !!target.querySelector('[role="alert"]')?.textContent?.includes('No se puede confirmar el intento anterior');
    const checkedWithoutResending = saves === 1 && checks === 2;
    checkButton()!.click();
    await settle();
    const olderDaemon = !!target.querySelector('[role="alert"]')?.textContent?.includes('no admite comprobar el guardado');
    button('Cambiar la clave')!.click();
    await settle();
    const editableAfterDiscard = key()?.disabled === false && !checkButton() &&
      !!button('Guardar de nuevo');
    key()!.value = 'otra-clave-ficticia';
    const editDoesNotReuseReceipt = checks === 3 && !checkButton() && !target.querySelector('#guide-mascot');
    key()!.form!.requestSubmit();
    await settle();
    const rejectedWithoutOldAttempt = key()?.disabled === false &&
      !checkButton() && !!target.querySelector('[role="alert"]')?.textContent?.includes('Todavía se está guardando');
    key()!.form!.requestSubmit();
    await settle();
    const advancedAfterReceipt = !key() && !!target.querySelector('#guide-mascot') &&
      !!button('Abrir el chat');
    return {
      retryAfterFailure, stayedAfterCatalog, stayedAfterNoReceipt, advancedAfterReceipt,
      olderDaemon, editableAfterDiscard, rejectedWithoutOldAttempt, pendingCannotResubmit,
      checkedWithoutResending, editDoesNotReuseReceipt, sameAttempt, threeSaves: saves === 3, fourChecks: checks === 4,
    };
  } finally {
    await unmount(app);
  }
}

export async function checkReopenedKeySave() {
  const target = document.createElement('div');
  document.body.append(target);
  const result: Record<string, boolean> = {};
  try {
    for (const received of [false, true]) {
      store.connection = { state: 'connected', socket: profile };
      const bot = { id: `reopen-${received}`, name: 'Coordi', engine: 'default', mascot_seed: 1, created_at_ms: 0 };
      const props = { bot, savedEngine: missing.id, onSkip: async () => {}, onComplete: () => {} };
      const storageKey = `omabot:guide-key-attempt:${JSON.stringify([profile, bot.id])}`;
      const field = () => target.querySelector<HTMLInputElement>('#guide-key');
      const button = (label: string) => [...target.querySelectorAll('button')]
        .find((entry) => entry.textContent?.trim() === label);
      let sends = 0;
      let checks = 0;
      let attemptId: string | undefined;
      let checkedCorrectAttempt = false;
      store.engines = { engines: [missing], default_engine: missing.id, checked_at_ms: 0 };
      api.saveGuideEngineKey = (_engine, _url, _key, id) => {
        sends++;
        if (received) attemptId = id;
        return new Promise(() => {});
      };
      api.checkGuideEngineKeySave = async (engine, id) => {
        checks++;
        checkedCorrectAttempt = engine === missing.id && id === reference.id;
        return id === attemptId ? { type: 'engine', engine: previous } : { type: 'done' };
      };
      let view = mount(Onboarding, { target, props });
      await tick();
      field()!.value = 'secreto-de-prueba';
      field()!.form!.requestSubmit();
      await tick();
      const reference = JSON.parse(localStorage.getItem(storageKey) ?? '{}');
      await unmount(view);
      // Otro bot del mismo perfil nunca hereda el intento.
      view = mount(Onboarding, { target, props: { ...props, bot: { ...bot, id: 'otro-bot' } } });
      await tick();
      const isolated = !button('Comprobar guardado');
      await unmount(view);
      // Una copia del mismo bot y motor en otro perfil no puede consultar ni olvidar el intento.
      store.connection = { state: 'connected', socket: '/perfil-copia/omabotd.sock' };
      view = mount(Onboarding, { target, props });
      await tick();
      const isolatedProfile = !button('Comprobar guardado') && !button('Cambiar la clave') &&
        JSON.parse(localStorage.getItem(storageKey) ?? '{}').id === reference.id;
      await unmount(view);
      store.connection = { state: 'connected', socket: profile };
      if (received) store.engines = { engines: [previous], default_engine: previous.id, checked_at_ms: 1 };
      view = mount(Onboarding, { target, props });
      await tick();
      try {
        const reopened = field()?.value === '' && field()?.disabled &&
          target.textContent!.includes('Guardado sin confirmar');
        button('Comprobar guardado')!.click();
        await new Promise((resolve) => setTimeout(resolve, 0));
        await tick();
        const outcome = received
          ? !!target.querySelector('#guide-mascot') && localStorage.getItem(storageKey) === null
          : !!target.querySelector('[role="alert"]')?.textContent?.includes('No se puede confirmar el intento anterior')
            && !!button('Cambiar la clave');
        result[received ? 'reopenedAfterReceipt' : 'reopenedBeforeReceipt'] = !!reopened && isolated && isolatedProfile &&
          sends === 1 && checks === 1 && checkedCorrectAttempt && outcome &&
          reference.engineId === missing.id && Object.keys(reference).sort().join(',') === 'engineId,id';
      } finally {
        await unmount(view);
        localStorage.removeItem(storageKey);
      }
    }
    return result;
  } finally {
    target.remove();
  }
}
