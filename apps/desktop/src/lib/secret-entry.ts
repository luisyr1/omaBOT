// Textos del campo de un secreto (`SecretField`, #340). Todos son fijos: el motivo de un fallo solo
// sirve para elegir uno y nunca se cita, porque podría traer el valor que se acaba de escribir.

/** Largo mínimo que acepta el daemon: con menos no podría taparlo si el bot lo repite. */
export const MIN_SECRET_CHARS = 8;

export const SECRET_TOO_SHORT = `Escribe al menos ${MIN_SECRET_CHARS} caracteres: uno más corto no se podría ocultar si el bot lo repite.`;
export const SECRET_OFFLINE = 'Sin conexión con omabotd: no se ha enviado nada. Podrás intentarlo al reconectar.';

/** El daemon cuenta caracteres Unicode sin los espacios de los extremos. */
export function secretTooShort(value: string): boolean {
  return [...value.trim()].length < MIN_SECRET_CHARS;
}

/** Qué ha pasado y qué hacer cuando falla la entrega o el «No dárselo». */
export function secretFailure(reason: unknown, connected: boolean): string {
  const text = String(reason);
  if (/ya está en curso/i.test(text)) return 'Ya se está respondiendo a esta petición en otra parte de la ventana.';
  if (/ya no está pendiente|no existe la pregunta/i.test(text)) return 'Esta petición ya no está pendiente: se respondió o caducó.';
  if (!connected || /conexión|no responde/i.test(text)) {
    return 'Se cortó la conexión y no se sabe si llegó. Si la petición sigue aquí al reconectar, vuelve a intentarlo.';
  }
  if (/ya tiene \d+ secretos/i.test(text)) return 'El bot ya tiene el máximo de secretos: revoca alguno en su pestaña «Secretos» y vuelve a intentarlo.';
  if (/no puede pasar de/i.test(text)) return 'El valor es demasiado largo para el llavero.';
  if (/llavero/i.test(text)) return 'El llavero del sistema no respondió bien. Comprueba que está desbloqueado y vuelve a intentarlo.';
  return 'No se pudo completar. La petición sigue pendiente; puedes volver a intentarlo.';
}
