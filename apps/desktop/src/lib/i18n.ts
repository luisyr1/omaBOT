import { derived, writable } from 'svelte/store';
import { detectLanguage, translate, type Language } from './i18n-core';
export { detectLanguage, formatMessage, translate, type Language } from './i18n-core';

export type LanguagePreference = Language | 'system';
const STORAGE_KEY = 'omabot.language';

function readPreference(): LanguagePreference {
  try {
    const saved = globalThis.localStorage?.getItem(STORAGE_KEY);
    if (saved === 'es' || saved === 'en' || saved === 'system') return saved;
  } catch { /* El almacenamiento puede estar desactivado. */ }
  return 'system';
}

export const languagePreference = writable<LanguagePreference>(readPreference());
export const language = derived(languagePreference, ($preference) => $preference === 'system'
  ? detectLanguage(globalThis.navigator?.language)
  : $preference);

export function setLanguagePreference(preference: LanguagePreference): void {
  languagePreference.set(preference);
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, preference);
  } catch { /* La selección sigue activa hasta cerrar la ventana. */ }
}

export function t(
  key: string,
  params: Record<string, string | number> = {},
  selectedLanguage?: Language,
): string {
  let selected: Language = 'es';
  if (selectedLanguage) selected = selectedLanguage;
  else {
    const unsubscribe = language.subscribe((value) => { selected = value; });
    unsubscribe();
  }
  return translate(key, selected, params);
}

/** Mantiene el atributo accesible del documento sincronizado con el idioma elegido. */
export function initI18n(): void {
  language.subscribe((value) => { document.documentElement.lang = value; });
}
