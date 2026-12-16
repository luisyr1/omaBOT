/** Evita que dos vistas de la misma ventana envíen una decisión a la vez. */
export class ActionGate {
  #running = new Set<string>();

  async run<T>(keys: string[], action: () => Promise<T>): Promise<T> {
    if (keys.some((key) => this.#running.has(key))) {
      throw new Error('Esta acción ya está en curso.');
    }
    for (const key of keys) this.#running.add(key);
    try {
      return await action();
    } finally {
      for (const key of keys) this.#running.delete(key);
    }
  }
}
