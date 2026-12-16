export interface LiveAnnouncementQueue {
  setContext(revision: number): void;
  enqueue(revision: number, responseId: string, text: string, terminal: boolean): void;
  destroy(): void;
}

export interface AnnouncementClock {
  setTimeout(callback: () => void, delayMs: number): ReturnType<typeof setTimeout>;
  clearTimeout(timer: ReturnType<typeof setTimeout>): void;
}

interface QueuedNotice {
  responseId: string;
  text: string;
  terminal: boolean;
}

/** Encola avisos en orden y los invalida al cambiar el contexto anunciado. */
export function createLiveAnnouncementQueue(
  region: () => Pick<HTMLElement, 'textContent'> | undefined,
  clock: AnnouncementClock = { setTimeout, clearTimeout },
): LiveAnnouncementQueue {
  let contextRevision: number | null = null;
  let messages: QueuedNotice[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;
  let writing = false;

  function clearTimer() {
    if (timer !== undefined) clock.clearTimeout(timer);
    timer = undefined;
  }

  function writeNext() {
    if (writing || !messages.length) return;
    const target = region();
    if (!target) return;
    writing = true;
    target.textContent = '';
    timer = clock.setTimeout(() => {
      timer = undefined;
      if (!messages.length) {
        writing = false;
        return;
      }
      target.textContent = messages.shift()?.text ?? '';
      timer = clock.setTimeout(() => {
        timer = undefined;
        writing = false;
        writeNext();
      }, 500);
    }, 60);
  }

  return {
    setContext(revision) {
      if (contextRevision === revision) return;
      contextRevision = revision;
      messages = [];
      writing = false;
      clearTimer();
      const target = region();
      if (target) target.textContent = '';
    },
    enqueue(revision, responseId, text, terminal) {
      if (contextRevision !== revision) this.setContext(revision);
      if (terminal) {
        messages = messages.filter((message) => message.responseId !== responseId);
      } else if (messages.some((message) => message.responseId === responseId && message.terminal)) {
        return;
      }
      messages.push({ responseId, text, terminal });
      writeNext();
    },
    destroy() {
      messages = [];
      writing = false;
      clearTimer();
    },
  };
}
