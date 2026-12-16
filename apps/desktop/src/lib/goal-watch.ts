import type { TaskGoal } from './types';

// Los objetivos no emiten TaskUpdated. Otro cliente puede abrir uno incluso
// si la última lectura estaba vacía o mostraba un objetivo terminado.
export function watchGoal(
  read: () => Promise<TaskGoal | null>,
  update: (goal: TaskGoal | null) => void,
  initialError: (error: unknown) => void,
) {
  let active = true;
  let timer: ReturnType<typeof setTimeout>;
  async function refresh(initial = false) {
    try {
      const value = await read();
      if (active) update(value);
    } catch (error) {
      if (active && initial) initialError(error);
    }
    if (active) timer = setTimeout(() => void refresh(), 2500);
  }
  void refresh(true);
  return () => { active = false; clearTimeout(timer); };
}
