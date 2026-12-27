import type { StepId } from './google';

/**
 * Por dónde va el recorrido y lo que se ha copiado. Sobrevive a ir a otra pantalla y volver, porque Google
 * solo enseña el secreto una vez. Vive en la memoria de esta ventana, nunca en disco, y se borra al conectar
 * o al dejarlo.
 */
export const googleSession = $state({ step: null as StepId | null, id: '', secret: '', walking: false });

export function forgetGoogleSession() {
  Object.assign(googleSession, { step: null, id: '', secret: '', walking: false });
}
