const XML_10_INVALID = /[^\u0009\u000A\u000D\u0020-\uD7FF\uE000-\uFFFD\u{10000}-\u{10FFFF}]/gu;

/** Escapa texto para XML 1.0 y elimina puntos de código no permitidos. */
export function escapeXml10(value: string): string {
  return value.replace(XML_10_INVALID, '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&apos;');
}

/** Cuenta caracteres que `escapeXml10` eliminaría. */
export function countInvalidXml10Characters(value: string): number {
  return Array.from(value).filter((character) => /[^\u0009\u000A\u000D\u0020-\uD7FF\uE000-\uFFFD\u{10000}-\u{10FFFF}]/u.test(character)).length;
}
