/**
 * Contrato local para preparar propuestas Docs/Slides desde una plantilla.
 * Este módulo solo opera sobre dobles en memoria: no conoce cuentas, permisos reales,
 * credenciales ni clientes de Google. No forma parte del editor local #1248.
 */

export type ProposalKind = 'docs' | 'slides';
export type TextLocation = 'body' | 'table' | 'slide' | 'notes';
export interface TextRun { text: string; style?: Record<string, string>; }
export interface ImageSlot { alt: string; }
export interface TemplateBlock {
  location: TextLocation;
  slide?: number;
  text: TextRun[];
  images: ImageSlot[];
}
export interface LocalTemplate {
  id: string;
  name: string;
  kind: ProposalKind;
  revision: number;
  blocks: TemplateBlock[];
  permissions: string[];
  aspectRatio?: string;
}
export interface ReplacementValues {
  text: Record<string, string>;
  images: Record<string, string>;
}
export interface ReplacementPreview {
  location: TextLocation;
  slide?: number;
  before: string;
  after: string;
  imageAlt?: string;
  imageValue?: string;
}
export interface ProposalPreview {
  templateId: string;
  revision: number;
  values: ReplacementValues;
  changes: ReplacementPreview[];
}
export interface LocalCopy extends LocalTemplate {
  sourceTemplateId: string;
  sourceRevision: number;
  operationId: string;
  completed: boolean;
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

/** Doble de almacenamiento in-memory, con selección exclusivamente por ID. */
export class MemoryProposalAdapter {
  private readonly templates = new Map<string, LocalTemplate>();
  private readonly copies = new Map<string, LocalCopy>();
  private readonly operationValues = new Map<string, string>();

  constructor(templates: LocalTemplate[]) {
    for (const template of templates) this.templates.set(template.id, clone(template));
  }

  listTemplates(kind?: ProposalKind): LocalTemplate[] {
    return [...this.templates.values()]
      .filter((template) => kind === undefined || template.kind === kind)
      .map(clone);
  }

  getTemplate(id: string): LocalTemplate | undefined {
    const template = this.templates.get(id);
    return template && clone(template);
  }

  preview(id: string, values: ReplacementValues): ProposalPreview {
    const template = this.templates.get(id);
    if (!template) throw new Error(`No existe la plantilla ${id}`);
    this.validateRequiredImages(template, values);
    const changes: ReplacementPreview[] = [];
    for (const block of template.blocks) {
      const before = block.text.map((run) => run.text).join('');
      const after = block.text.map((run) => {
        let text = run.text;
        for (const [key, value] of Object.entries(values.text)) text = text.split(`{{${key}}}`).join(value);
        return text;
      }).join('');
      if (after !== before) changes.push({ location: block.location, slide: block.slide, before, after });
      for (const image of block.images) {
        const imageValue = values.images[image.alt];
        if (imageValue !== undefined) changes.push({
          location: block.location, slide: block.slide, before: '', after: '', imageAlt: image.alt, imageValue,
        });
      }
    }
    for (const key of Object.keys(values.images)) {
      const location = template.blocks.find((block) => block.images.some((image) => image.alt === key));
      if (!location) {
        const slide = template.blocks.find((block) => block.location === 'slide')?.slide;
        throw new Error(`Falta la imagen «${key}»${slide === undefined ? '' : ` en la diapositiva ${slide}`}`);
      }
    }
    return { templateId: id, revision: template.revision, values: clone(values), changes };
  }

  /**
   * Crea/reanuda una copia identificada por operationId. Un fallo de aplicación deja
   * esa copia parcial registrada; reintentar nunca crea otra copia.
   */
  apply(preview: ProposalPreview, operationId: string, failAfterCopy = false): LocalCopy {
    const source = this.templates.get(preview.templateId);
    if (!source) throw new Error('La plantilla ya no existe');
    if (source.revision !== preview.revision) throw new Error('La vista previa quedó invalidada: cambió la plantilla');
    const valuesKey = JSON.stringify(preview.values);
    const existingValues = this.operationValues.get(operationId);
    if (existingValues !== undefined && existingValues !== valuesKey) throw new Error('La operación ya existe con otros datos');
    this.validateRequiredImages(source, preview.values);
    if (failAfterCopy) {
      const existing = this.copies.get(operationId);
      if (existing) {
        if (existing.sourceTemplateId !== source.id) throw new Error('El identificador de operación ya pertenece a otra plantilla');
        return clone(existing);
      }
      const copy: LocalCopy = {
        ...clone(source), id: `copy:${operationId}`, name: `${source.name} (copia)`,
        sourceTemplateId: source.id, sourceRevision: source.revision, operationId, completed: false,
      };
      this.copies.set(operationId, copy);
      this.operationValues.set(operationId, valuesKey);
      throw new Error(`Fallo después de crear la copia local ${copy.id}`);
    }
    let copy = this.copies.get(operationId);
    if (copy && copy.sourceTemplateId !== source.id) throw new Error('El identificador de operación ya pertenece a otra plantilla');
    if (!copy) {
      copy = {
        ...clone(source), id: `copy:${operationId}`, name: `${source.name} (copia)`,
        sourceTemplateId: source.id, sourceRevision: source.revision, operationId, completed: false,
      };
      this.copies.set(operationId, copy);
      this.operationValues.set(operationId, valuesKey);
    }
    if (!copy.completed) {
      for (const block of copy.blocks) {
        for (const run of block.text) {
          for (const [key, value] of Object.entries(preview.values.text)) run.text = run.text.split(`{{${key}}}`).join(value);
        }
        block.images = block.images.map((image) => ({
          ...image, alt: preview.values.images[image.alt] ?? image.alt,
        }));
      }
      copy.completed = true;
    }
    return clone(copy);
  }

  private validateRequiredImages(template: LocalTemplate, values: ReplacementValues): void {
    for (const block of template.blocks) {
      for (const image of block.images) {
        if (values.images[image.alt] === undefined) {
          throw new Error(`Falta la imagen obligatoria «${image.alt}»${block.slide === undefined ? '' : ` en la diapositiva ${block.slide}`}`);
        }
      }
    }
  }

  /** Solo para simular una edición concurrente en el doble; los permisos se preservan. */
  editTemplate(id: string, edit: (template: LocalTemplate) => void): void {
    const template = this.templates.get(id);
    if (!template) throw new Error(`No existe la plantilla ${id}`);
    const changed = clone(template);
    edit(changed);
    changed.revision += 1;
    this.templates.set(id, changed);
  }

  getCopy(operationId: string): LocalCopy | undefined {
    const copy = this.copies.get(operationId);
    return copy && clone(copy);
  }
}
