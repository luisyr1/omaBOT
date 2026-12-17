/** El daemon anterior ignora el parámetro y solo devuelve el contenido de SKILL.md. */
export function checkSkillFileReply<T extends { file?: string; file_content?: string }>(
  reply: T,
  file: string,
): T {
  if (reply.file !== file || typeof reply.file_content !== 'string') {
    throw new Error('Actualiza el servicio de omaBOT para leer los ficheros de apoyo.');
  }
  return reply;
}
