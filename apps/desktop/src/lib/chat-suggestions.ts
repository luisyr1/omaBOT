export interface SuggestionDraft {
  text: string;
  replyTo?: string;
  attachments: readonly unknown[];
  uploading: boolean;
}

/** En vacío despacha una sugerencia; con trabajo preparado pide una elección. */
export function requestSuggestion(
  suggestion: string,
  draft: SuggestionDraft,
  send: (suggestion: string) => void,
  confirm: (suggestion: string) => void,
): void {
  if (draft.text.trim() || draft.replyTo || draft.attachments.length || draft.uploading) {
    confirm(suggestion);
    return;
  }
  send(suggestion);
}

/** Sustituye solo el texto y la cita tras la confirmación; conserva adjuntos/subidas. */
export function replaceSuggestionText(
  draft: SuggestionDraft,
  suggestion: string,
): SuggestionDraft {
  return { ...draft, text: suggestion, replyTo: undefined };
}

/** Primeras frases según el oficio del bot. Se envían tal cual: piden algo útil y sin riesgo. */
const BY_TEMPLATE: Record<string, readonly string[]> = {
  analyst: ['¿Qué puedes sacar de una hoja de cálculo?', 'Explícame cómo comparar dos meses de ventas', '¿Qué datos necesitas para empezar?'],
  assistant: ['Ayúdame a ordenar lo que tengo pendiente', 'Prepara una lista para mañana', '¿En qué me puedes quitar trabajo?'],
  campaigns: ['Prepara una campaña pequeña para mi negocio', '¿Qué necesitas saber para empezar?', 'Ayúdame a entender si una campaña funcionó'],
  companion: ['Quiero crear un hábito pequeño', 'Quiero que me avises cada día a una hora', 'Llevo unos días sin cumplir lo que me propuse'],
  developer: ['Preséntate en una frase', '¿Qué necesitas para arreglar un fallo?', '¿Cómo compruebas que un cambio funciona?'],
  home: ['Propón un menú sencillo para la semana', 'Hazme una lista de la compra básica', 'Reparte las tareas de casa'],
  mailing: ['Escribe un correo de bienvenida para clientes nuevos', 'Prepara una secuencia de tres correos', '¿Qué hace que un correo se abra?'],
  organizer: ['Ayúdame a planificar la semana', 'Redacta un correo para mover una reunión', '¿Cómo ordeno una bandeja de entrada llena?'],
  planner: ['Divide un proyecto grande en pasos', '¿Qué preguntas haces antes de planificar?', 'Prepara un plan para una semana'],
  researcher: ['Investiga cómo elegir una silla de trabajo', '¿Cómo compruebas una fuente?', 'Resume un tema en cinco ideas'],
  reviewer: ['¿En qué te fijas al revisar?', 'Dame una lista para repasar un informe', '¿Cuáles son tus reglas de trabajo?'],
  social: ['Dame cinco ideas para publicar esta semana', 'Ayúdame a contestar un comentario malo', 'Prepara un calendario que pueda mantener'],
  tutor: ['Explícame un tema desde cero', 'Hazme tres preguntas para saber mi nivel', 'Prepara un plan de estudio corto'],
  writer: ['Redacta un correo breve y amable', 'Dame tres títulos para un informe', '¿Qué necesitas saber antes de escribir?'],
};

const FRONT = ['Explícame omaBOT con un ejemplo', 'Investiga una forma sencilla de organizar la semana', 'Redacta un mensaje breve para mi equipo'];
const ANY = ['Preséntate en una frase', '¿Qué sabes hacer?', '¿Cuáles son tus reglas de trabajo?'];

export function suggestionsFor(front: boolean, template: string | undefined): readonly string[] {
  return front ? FRONT : (template && BY_TEMPLATE[template]) || ANY;
}
