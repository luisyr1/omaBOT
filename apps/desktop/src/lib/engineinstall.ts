// Comando sugerido para instalar o actualizar la CLI de un motor (#230): la lógica sin
// interfaz. omaBOT nunca ejecuta el comando; la persona lo copia a su terminal.

import type { EngineInstallHint } from './types';

/** Nombre para personas de cada origen. */
export const INSTALL_METHOD_LABEL: Record<EngineInstallHint['method'], string> = {
  omarchy: 'Omarchy',
  npm: 'npm',
  pacman: 'pacman',
  official: 'instalador oficial',
};

/** Frase que presenta el comando: «Para actualizarla (npm):». */
export function installLead(hint: EngineInstallHint): string {
  const verb = hint.action === 'install' ? 'Para instalarla' : 'Para actualizarla';
  const method = INSTALL_METHOD_LABEL[hint.method] ?? hint.method;
  return `${verb} (${method}):`;
}

/** Aviso fijo bajo cada comando. */
export const INSTALL_DISCLAIMER = 'omaBOT no lo ejecuta: cópialo y pégalo en una terminal.';
