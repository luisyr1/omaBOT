/** Ajusta los pases dudosos a la época que acredita una respuesta del daemon. */
export function reconcileLatePasses(
  late: Set<string | undefined>,
  reply: { state: string; pass?: string },
): void {
  if (reply.state === 'off' && reply.pass !== undefined) {
    // Un apagado incrementa la época; solo retira los pases anteriores al que acredita esta respuesta.
    for (const pass of late) if (pass !== reply.pass) late.delete(pass);
  }
}
