import { fold } from './palette.ts';

export const SETTINGS_SECTIONS = [
  'General',
  'Bots y permisos',
  'Canales',
  'Pasarelas',
  'Motores',
  'Privacidad y seguridad',
  'Avanzado',
] as const;

export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

const TEAM_HINT = 'Crea tu primer equipo con propuestas listas, añade bots y mira quién está disponible';

export const SETTINGS_PAGES = [
  { kind: 'appearance', section: 'General', label: 'Apariencia', keywords: 'Piel, tema, colores, tipografía, idioma de la interfaz, idioma, español, inglés' },
  {
    kind: 'notices', section: 'General', label: 'Avisos de escritorio',
    hint: 'Se activan y se eligen en la bandeja, con el botón Avisos',
    keywords: 'Notificaciones, avisos, aprobaciones, preguntas, PR listos, bots que terminan, errores y tareas fallidas',
  },
  { kind: 'user', section: 'General', label: 'Sobre ti', keywords: 'Perfil, USER.md y propuestas' },
  { kind: 'onboarding', section: 'General', label: 'Retomar la guía', keywords: 'Primer arranque, bienvenida, asistente, nombre y configuración inicial' },
  {
    kind: 'team', section: 'Bots y permisos', label: 'Preparar el equipo',
    hint: TEAM_HINT,
    keywords: `${TEAM_HINT}, crear equipo, añadir compañero, agregar bots`,
  },
  { kind: 'sharing', section: 'Bots y permisos', label: 'Plantillas compartidas', keywords: 'Importar y exportar bots, equipo y plantillas' },
  { kind: 'import', section: 'Bots y permisos', label: 'Traer un agente', hint: 'De OpenClaw o de Hermes, con su personalidad y su memoria', keywords: 'Importar, migrar, OpenClaw, Clawdbot, Hermes, MEMORY.md, memoria, habilidades' },
  { kind: 'gateways', section: 'Pasarelas', label: 'Pasarelas', keywords: 'Telegram, Slack, Discord, OpenAI API local, móvil y emparejamiento' },
  { kind: 'aux-models', section: 'Motores', label: 'Modelos auxiliares', keywords: 'Explicaciones, resúmenes, títulos, memoria y jueces' },
  { kind: 'models', section: 'Motores', label: 'Modelos', keywords: 'Detección, Claude, Codex, Grok, Ollama y API' },
  { kind: 'usage', section: 'Motores', label: 'Uso', keywords: 'Tokens, cuotas, costes y límites de gasto' },
  { kind: 'vault', section: 'Privacidad y seguridad', label: 'Bóveda', keywords: 'Credenciales, contraseñas y permisos de uso' },
  { kind: 'plugins', section: 'Avanzado', label: 'Complementos', keywords: 'Plugins, Google Calendar, calendario, agenda, GitHub, Gitea, Forgejo y tokens', aliases: 'forjas' },
  { kind: 'system', section: 'Avanzado', label: 'Sistema', keywords: 'Disco, limpieza, umbral de espacio y procesos' },
  { kind: 'checks', section: 'Avanzado', label: 'Controles de compilación', keywords: 'Cola, paralelismo, prioridad, Cargo, RAM, memoria, CPU y PSI' },
  { kind: 'compaction', section: 'Avanzado', label: 'Compactación de contexto', keywords: 'Umbral automático por bot' },
] as const satisfies readonly {
  kind: string;
  section: SettingsSection;
  label: string;
  hint?: string;
  keywords: string;
  aliases?: string;
}[];

export type SettingsPage = (typeof SETTINGS_PAGES)[number]['kind'];

/** Adónde lleva una página de Ajustes. «Avisos de escritorio» no tiene vista propia: abre la
 * bandeja, donde están sus ajustes (el mismo nombre de vista, `inbox`, ya es otra ruta). */
export function pageTarget(kind: SettingsPage): { kind: 'inbox' } | { kind: Exclude<SettingsPage, 'notices'> } {
  return kind === 'notices' ? { kind: 'inbox' } : { kind: kind as Exclude<SettingsPage, 'notices'> };
}

export function sectionForSetting(kind: string): SettingsSection | undefined {
  if (kind === 'agent') return 'Bots y permisos';
  if (kind === 'channel') return 'Canales';
  return SETTINGS_PAGES.find((page) => page.kind === kind)?.section;
}

export function settingsNotices({ proposals, lowDisk, gatewayError }: {
  proposals: number; lowDisk: boolean; gatewayError: boolean;
}): Partial<Record<SettingsPage, string>> {
  return {
    user: proposals ? (proposals === 1 ? '1 propuesta pendiente' : `${proposals} propuestas pendientes`) : undefined,
    system: lowDisk ? 'Queda poco disco' : undefined,
    gateways: gatewayError ? 'Error en una pasarela' : undefined,
  };
}

export function groupSettings<T extends { section: SettingsSection }>(items: readonly T[]) {
  return SETTINGS_SECTIONS.map((section) => ({ section, items: items.filter((item) => item.section === section) }));
}

export function sectionAlerts(items: readonly { notice?: string }[]) {
  return items.flatMap((item) => item.notice ? [item.notice] : []);
}

const CHANNEL_FIELDS = 'Nombre, Descripción, Miembros, Quién responde, Modo de respuesta, Respuestas encadenadas entre agentes, Carpeta de trabajo, Instrucciones del canal, CHANNEL.md';
const AGENT_FIELDS = 'Nombre, Posición, Mascota, Forma, Color, Rasgo, Estilo, Ojos, Mirada, Sorpréndeme, Motor, Modelo, Esfuerzo de razonamiento, Motores de respaldo, Contenido externo, Directorio de trabajo, Capacidades, Alma, SOUL.md, Instrucciones, AGENTS.md';

/** Comparte el índice de controles entre las entradas de creación y edición. */
export function channelSetting(name?: string) {
  return {
    section: 'Canales' as const,
    label: name === undefined ? 'Nuevo canal' : `#${name}`,
    hint: 'Miembros, modo de respuesta e instrucciones',
    keywords: `${CHANNEL_FIELDS}, ${name === undefined ? 'Crear canal' : 'Editar canal, Archivar canal'}`,
  };
}

export function agentSetting(name?: string) {
  return {
    section: 'Bots y permisos' as const,
    label: name ?? 'Nuevo agente',
    hint: 'Identidad, motor y capacidades',
    keywords: `${AGENT_FIELDS}, ${name === undefined
      ? 'Crear bot, Plantilla'
      : 'Editar agente, Rutinas, Rondas, RONDA.md, Ficheros, Memoria, MEMORY.md, Skills, Permisos, Secretos, Historial, Retirar agente'}`,
  };
}

export function matchesSetting(query: string, entry: { section: SettingsSection; label: string; keywords: string; aliases?: string }): boolean {
  const searchable = fold(`${entry.section} ${entry.label} ${entry.keywords} ${entry.aliases ?? ''}`);
  return fold(query).trim().split(/\s+/).every((word) => searchable.includes(word));
}
