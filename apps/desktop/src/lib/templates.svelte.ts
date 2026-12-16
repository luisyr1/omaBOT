// Plantillas de agente. Viven en `prompts/templates/<id>/` (SOUL.md, AGENTS.md y
// template.toml) y las sirve omabotd con `list_templates`: la app no guarda copia, así que
// no se pueden desincronizar del daemon. Solo rellenan el formulario de «Nuevo agente» (alma,
// instrucciones, capacidades sugeridas y mascota); después todo es editable y el daemon solo
// guarda su id en `bot.template` como dato informativo.

import { api } from './api';
import type { BotTemplate, ReviewRuleSet, TemplateGroup } from './types';

class TemplateCatalog {
  list = $state<BotTemplate[]>([]);
  groups = $state<TemplateGroup[]>([]);
  /** Reglas de revisión listas para el revisor (#412); vacío con un omabotd anterior. */
  reviewRules = $state<ReviewRuleSet[]>([]);

  /** Pide el catálogo a omabotd. Uno anterior no lo conoce: solo queda «En blanco». */
  async load() {
    try {
      const { templates, groups, review_rules } = await api.listTemplates();
      this.list = templates;
      this.groups = groups;
      this.reviewRules = review_rules ?? [];
    } catch {
      this.list = [];
      this.groups = [];
      this.reviewRules = [];
    }
  }
}

export const templates = new TemplateCatalog();

export function templateById(id: string | undefined | null): BotTemplate | undefined {
  return id ? templates.list.find((t) => t.id === id) : undefined;
}

/** Etiqueta corta de un bot para listas y cabeceras. */
export function botLabel(bot: { is_front?: boolean; template?: string } | undefined): string {
  if (!bot) return '';
  if (bot.is_front) return 'Principal';
  const t = templateById(bot.template);
  return t?.short ?? t?.name ?? 'Agente';
}
