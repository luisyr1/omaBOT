const CACHE_KEY = 'omabot.startup.v1';
const MAX_ROWS = 8;

interface StartupSnapshot {
  v: 1;
  bots: number;
  channels: number;
}

export function decodeStartup(raw: string | null): StartupSnapshot | null {
  if (!raw || raw.length > 128) return null;
  try {
    const snapshot = JSON.parse(raw);
    if (snapshot?.v !== 1 || ![snapshot.bots, snapshot.channels].every((n) =>
      Number.isInteger(n) && n >= 0 && n <= MAX_ROWS)) return null;
    return { v: 1, bots: snapshot.bots, channels: snapshot.channels };
  } catch {
    return null;
  }
}

export function readStartup(): StartupSnapshot | null {
  try {
    return decodeStartup(localStorage.getItem(CACHE_KEY));
  } catch {
    return null;
  }
}

/** Solo se guarda la forma de la lista, nunca nombres, identificadores ni mensajes. */
export function rememberStartup(bots: number, channels: number): void {
  const raw = JSON.stringify({ v: 1, bots: Math.min(bots, MAX_ROWS), channels: Math.min(channels, MAX_ROWS) });
  try {
    if (raw !== localStorage.getItem(CACHE_KEY)) localStorage.setItem(CACHE_KEY, raw);
  } catch {
    // El almacenamiento puede estar bloqueado o lleno.
  }
}

export function renderStartup(target: HTMLElement, quick: boolean): boolean {
  const snapshot = quick ? null : readStartup();
  const shell = document.createElement('div');
  shell.className = 'startup-shell';
  const title = document.createElement('strong');
  title.textContent = 'omaBOT';
  const status = document.createElement('p');
  status.setAttribute('role', 'status');
  status.textContent = 'Abriendo omaBOT…';
  if (!quick) {
    const nav = document.createElement('div');
    nav.className = 'startup-nav';
    nav.setAttribute('aria-hidden', 'true');
    for (const [label, rows] of [['Equipo', snapshot?.bots ?? 0], ['Canales', snapshot?.channels ?? 0]] as const) {
      const group = document.createElement('section');
      const heading = document.createElement('span');
      heading.textContent = label;
      group.append(heading);
      for (let i = 0; i < rows; i++) group.append(document.createElement('i'));
      nav.append(group);
    }
    shell.append(nav);
  }
  const chat = document.createElement('div');
  chat.className = 'startup-content';
  chat.append(title, status);
  shell.append(chat);
  target.append(shell);
  return snapshot !== null;
}

/** Con la ventana en otro escritorio no hay fotogramas: pasado este plazo, se sigue igual. */
const HIDDEN_WAIT_MS = 1_000;

/**
 * El segundo callback ocurre después de la primera oportunidad de pintar el esqueleto. Una
 * ventana oculta no pinta, pero tiene que conectarse para avisar de lo que pase.
 */
export function afterStartupFrame(schedule = requestAnimationFrame, hiddenWaitMs = HIDDEN_WAIT_MS): Promise<'frame' | 'timeout'> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve('timeout'), hiddenWaitMs);
    schedule(() => schedule(() => {
      clearTimeout(timer);
      resolve('frame');
    }));
  });
}
