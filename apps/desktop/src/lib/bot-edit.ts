import { permissionInfo } from './bot-draft.ts';

export interface BotEdit {
  soul?: string | null;
  instructions?: string | null;
  engine?: string | null;
  model?: string | null;
  add: string[];
  remove: string[];
}

export interface EditDraft {
  bot_id: string;
  request_id: string;
  before: BotEdit;
  edit: BotEdit;
}

// El UUID nulo representa a la persona en el cable v1.
export const fromPhrase = (id: string) => id === '00000000-0000-0000-0000-000000000000';
export const editFields = {
  soul: 'Personalidad', instructions: 'Instrucciones', engine: 'Motor', model: 'Modelo',
} as const;
export type EditField = keyof typeof editFields;
export const fields = Object.keys(editFields) as EditField[];

export function initialValues({ before, edit }: EditDraft) {
  return {
    soul: edit.soul ?? before.soul ?? '',
    instructions: edit.instructions ?? before.instructions ?? '',
    engine: edit.engine ?? before.engine ?? '',
    model: edit.model ?? (edit.engine && edit.engine !== before.engine ? '' : before.model ?? ''),
  };
}

export function effectiveEdit(draft: EditDraft, values: Record<EditField, string>, selected: string[]) {
  const chosen = (ids: string[]) => ids.filter(id => selected.includes(id) && permissionInfo(id, []));
  const result: BotEdit = { add: chosen(draft.edit.add), remove: chosen(draft.edit.remove) };
  for (const key of fields) {
    const value = values[key].trim();
    if (value !== (draft.before[key] ?? '') || (key === 'model' && result.engine)) result[key] = value;
  }
  return result;
}

/** Un modelo vacío al cambiar de motor es explícito en el cable, pero solo se
 * muestra como cambio si antes había un modelo elegido. */
export function reviewEdit(draft: EditDraft, values: Record<EditField, string>, selected: string[]) {
  const edit = effectiveEdit(draft, values, selected);
  const changed = fields.filter(key => edit[key] !== undefined && edit[key] !== (draft.before[key] ?? ''));
  return { edit, changed, empty: !changed.length && !edit.add.length && !edit.remove.length };
}
