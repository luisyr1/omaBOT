export function versionWarning(app: string, daemon: string | null | undefined): string | null {
  if (!daemon || daemon === app) return null;
  return `La aplicación es ${app} y el servicio es ${daemon}. Tras terminar los turnos, reinicia el servicio de tu usuario para cargar la versión instalada.`;
}
