import type { OmarchyTheme } from './omarchyTheme.ts';

export const SKINS = {
  noche: 'Noche',
  grafito: 'Grafito',
  calido: 'Cálido',
} as const;

export type Skin = keyof typeof SKINS | 'omarchy';
const KEY = 'omabot.skin';
let theme: OmarchyTheme | null = null;
let choice: Skin = 'noche';
let applied: string[] = [];
const subscribers = new Set<(value: { choice: Skin; available: boolean; theme: OmarchyTheme | null }) => void>();

export function skinFrom(value: unknown): Skin {
  return value === 'omarchy' || (typeof value === 'string' && Object.hasOwn(SKINS, value))
    ? value as Skin : 'noche';
}

export function currentSkin(): Skin {
  try {
    return skinFrom(document.documentElement.dataset.skin ?? localStorage.getItem(KEY));
  } catch {
    return 'noche';
  }
}

export function setSkin(skin: Skin): void {
  if (skin === 'omarchy' && !theme) return;
  choice = skin;
  try {
    localStorage.setItem(KEY, skin);
  } catch {
    // La piel se aplica en esta ventana aunque el almacenamiento no esté disponible.
  }
  render();
}

export function updateOmarchyTheme(next: OmarchyTheme | null): void {
  theme = next;
  render();
}

function snapshot() {
  return { choice, available: theme !== null, theme: choice === 'omarchy' ? theme : null };
}

export const skinState = {
  subscribe(fn: (value: ReturnType<typeof snapshot>) => void) {
    subscribers.add(fn);
    fn(snapshot());
    return () => { subscribers.delete(fn); };
  },
};

function render() {
  const root = document.documentElement;
  for (const token of applied) root.style.removeProperty(`--${token}`);
  applied = [];
  const state = snapshot();
  if (state.theme) root.dataset.omarchyScheme = state.theme.scheme;
  else delete root.dataset.omarchyScheme;
  for (const [token, value] of Object.entries(state.theme?.tokens ?? {})) {
    root.style.setProperty(`--${token}`, value);
    applied.push(token);
  }
  root.dataset.skin = choice === 'omarchy' && !theme ? 'noche' : choice;
  for (const fn of subscribers) fn(state);
}

export function initSkin(): void {
  choice = currentSkin();
  try {
    choice = skinFrom(localStorage.getItem(KEY) ?? choice);
  } catch {
    // Conserva la piel aplicada por el script de arranque.
  }
  render();
  window.addEventListener('storage', (event) => {
    if (event.key === KEY || event.key === null) {
      choice = skinFrom(event.newValue);
      render();
    }
  });
}
