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
