import type { CheckSettings, CheckSettingsValues } from './types';

const keys = ['check_where', 'parallel', 'jobs', 'low_priority', 'min_mem_mb', 'pressure', 'memory_avg10', 'cpu_avg10'] as const;
type Draft = Partial<CheckSettingsValues>;

/** Un daemon antiguo no habilita edición. Solo se validan y envían cambios editables. */
export function prepareCheckSettings(settings: CheckSettings | undefined, draft: Draft) {
  if (!settings?.limits) return null;
  const entries = [];
  for (const key of keys) {
    if (settings.environment.includes(key) || (key === 'low_priority' && !settings.linux)) continue;
    const value = draft[key];
    if (value === settings[key]) continue;
    if (key === 'check_where') {
      if (settings.check_where === undefined) continue;
      if (value !== 'local' && !(value === 'ci' && settings.ci_available)) return { invalid: key, patch: {} };
    } else if (key === 'low_priority' || key === 'pressure') {
      if (typeof value !== 'boolean') return { invalid: key, patch: {} };
    } else {
      const integer = key === 'parallel' || key === 'jobs' || key === 'min_mem_mb';
      const min = key === 'parallel' ? 1 : 0;
      const max = integer ? settings.limits[key] : 100;
      if (typeof value !== 'number' || !Number.isFinite(value)
        || (integer && !Number.isSafeInteger(value)) || value < min || value > max) {
        return { invalid: key, patch: {} };
      }
    }
    entries.push([key, value]);
  }
  return { invalid: null, patch: Object.fromEntries(entries) as Draft };
}
