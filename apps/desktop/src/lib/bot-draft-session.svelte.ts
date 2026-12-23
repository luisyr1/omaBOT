// Lo que se está pidiendo en «Nuevo agente» (#1605). Vive fuera de la vista: ir a elegir una IA en
// Ajustes o abrir un chat y volver no pierde la frase ni la propuesta. Solo en memoria.

import { api } from './api';
import { draftLook, visibleNeeds } from './bot-draft';
import type { EditedLook } from './mascotEdit';
import type { UnconfirmedCreation } from './team-guide';
import { CAP_SKILLS, type BotDraft, type BotDraftFailure, type BotDraftOutcome, type BotDraftRequest, type Plugin } from './types';

export type DraftWork = 'first' | 'another' | 'change';

interface Proposal {
  draft: BotDraft;
  look: EditedLook;
  /** Cosas que la IA se inventó y omaBOT ha quitado. */
  discarded: number;
}

export class BotDraftSession {
  phrase = $state('');
  /** Lo que se quiere cambiar de la propuesta. */
  change = $state('');
  working = $state<DraftWork>();
  proposal = $state<Proposal>();
  /** La de antes, para ver qué ha cambiado y poder volver. */
  previous = $state.raw<{ proposal: Proposal; work: DraftWork }>();
  /** Permisos marcados por la persona. Una propuesta nunca añade ninguno. */
  granted = $state<string[]>([]);
  failure = $state<{ reason: BotDraftFailure; detail?: string }>();
  /** Se está dando de alta, aunque se haya salido de la vista: no se crea otra vez. */
  creating = $state(false);
  /** Alta enviada sin acuse, para no repetirla al volver. */
  unconfirmed: UnconfirmedCreation | undefined;
  #request: string | undefined;

  /** Una llamada. Devuelve si hay propuesta nueva. */
  async ask(work: DraftWork, expectedEngine: string): Promise<boolean> {
    if (this.working) return false;
    const current = work === 'first' ? undefined : this.current();
    const wish: BotDraftRequest = {
      phrase: this.phrase.trim(),
      expected_engine: expectedEngine,
      ...(current ? { current } : {}),
      ...(work === 'change' ? { change: this.change.trim() } : {}),
    };
    const id = crypto.randomUUID();
    this.#request = id;
    this.working = work;
    this.failure = undefined;
    let outcome: BotDraftOutcome;
    try {
      outcome = await api.draftBot(id, wish);
    } catch (error) {
      const refused = error as { kind?: unknown; message?: unknown } | null;
      outcome = { kind: 'failed', reason: refused?.kind === 'daemon' ? 'rejected' : 'lost', detail: String(refused?.message ?? error) };
    }
    // Cancelada o sustituida: lo que llegue tarde no cambia lo que se ve.
    if (this.#request !== id) return false;
    this.#request = undefined;
    this.working = undefined;
    if (outcome.kind !== 'ready') {
      this.failure = { reason: outcome.reason, detail: outcome.detail };
      return false;
    }
    const { draft, discarded = 0 } = outcome;
    this.previous = current && this.proposal ? { proposal: { ...$state.snapshot(this.proposal), draft: current }, work } : undefined;
    this.#show({ draft, look: draftLook(draft), discarded }, work === 'change');
    if (work === 'change') this.change = '';
    return true;
  }

  cancel() {
    const id = this.#request;
    if (!id) return;
    this.#request = undefined;
    this.working = undefined;
    this.failure = { reason: 'cancelled' };
    void api.cancelBotDraft(id).catch(() => {});
  }

  /** La propuesta con lo que la persona ha retocado. */
  current(): BotDraft | undefined {
    if (!this.proposal) return undefined;
    const { draft, look } = $state.snapshot(this.proposal);
    const { accessory, ...rest } = look;
    return { ...draft, mascot: { ...rest, shape: rest.kind, style: rest.material, accessory: accessory ?? 'none' } };
  }

  /**
   * Cambia la propuesta a la vista. Lo que marcó la persona solo sigue marcado si es lo mismo: con otro
   * agente se empieza de cero, y «Usar habilidades» valía para las que se veían, no para una nueva.
   */
  #show(proposal: Proposal, same: boolean) {
    const seen = this.proposal?.draft.skills ?? [];
    const more = proposal.draft.skills.some((skill) => !seen.includes(skill));
    this.proposal = proposal;
    this.granted = same ? this.granted.filter((cap) =>
      proposal.draft.permissions.some((p) => p.capability === cap) && !(more && cap === CAP_SKILLS)) : [];
  }

  /** Lo que se concede: solo lo marcado que además se está viendo. */
  allowed(plugins: readonly Plugin[]): string[] {
    const { proposal, granted } = this;
    return proposal ? visibleNeeds(proposal.draft, plugins).map((need) => need.capability).filter((cap) => granted.includes(cap)) : [];
  }

  /** Vuelve a la propuesta anterior. */
  undo() {
    if (!this.previous || this.working) return;
    this.#show(this.previous.proposal, this.previous.work === 'change');
    this.previous = undefined;
  }

  toggle(capability: string) {
    this.granted = this.granted.includes(capability) ? this.granted.filter((cap) => cap !== capability) : [...this.granted, capability];
  }

  /** Deja la propuesta y conserva la frase. */
  drop() {
    this.cancel();
    this.proposal = undefined;
    this.previous = undefined;
    this.granted = [];
    this.unconfirmed = undefined;
    this.failure = undefined;
    this.change = '';
  }

  /** Creado: la próxima vez se empieza de cero. */
  reset() {
    this.drop();
    this.phrase = '';
  }
}

export const botDraft = new BotDraftSession();
