import type { ForgeGuideState } from './forge-guide';

// Sobrevive al montaje del formulario, sin guardar secretos ni usar almacenamiento local.
export const forgeGuide = $state<ForgeGuideState>({});
