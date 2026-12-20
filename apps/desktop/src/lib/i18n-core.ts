import es from '../locales/es.json' with { type: 'json' };
import en from '../locales/en.json' with { type: 'json' };

export type Language = 'es' | 'en';
type Dictionary = Record<string, string>;

const dictionaries: Record<Language, Dictionary> = { es, en };

export function detectLanguage(systemLanguage: string | undefined): Language {
  return systemLanguage?.toLowerCase().startsWith('en') ? 'en' : 'es';
}

export function translate(key: string, selected: Language, params: Record<string, string | number> = {}): string {
  const template = dictionaries[selected][key] ?? dictionaries.es[key] ?? key;
  return formatMessage(template, params);
}

export function formatMessage(template: string, params: Record<string, string | number> = {}): string {
  return template.replace(/\{([^{}]+)\}/g, (match, name: string) =>
    Object.hasOwn(params, name) ? String(params[name]) : match);
}
