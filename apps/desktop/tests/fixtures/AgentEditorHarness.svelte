<script lang="ts">
  import AgentEditor from '../../src/lib/AgentEditor.svelte';
  import { api } from '../../src/lib/api';
  import { store } from '../../src/lib/store.svelte';
  import type { Bot, BotSpec, BotTemplate } from '../../src/lib/types';

  const template: BotTemplate = {
    id: 'assistant', name: 'Asistente', group: 'assistant', blurb: 'Asistente de prueba', soul: '', instructions: '', capabilities: [],
    mascot: { kind: 'gota', material: 'mixto', eyes: 'pastillas', gaze: 'frente', color: '#f5a9c8' },
  };
  const engine = (id: string) => ({
    id, display_name: id.toUpperCase(), kind: 'cli' as const, available: true,
    status: { state: 'ready' as const }, models: [], needs_api_key: false, has_api_key: false,
  });

  store.connection = { state: 'connected', socket: 'test' };
  store.engines = { engines: [engine('codex'), engine('ollama'), engine('claude')], default_engine: 'ollama', checked_at_ms: 0 };
  api.createBot = async (spec: BotSpec): Promise<Bot> => {
    Object.assign(window, { __submittedSpec: spec });
    return { id: 'bot-prueba', name: spec.name, engine: spec.engine ?? 'default', mascot_seed: 1, created_at_ms: 0 };
  };
  api.listChannels = async () => [];
</script>

<AgentEditor botId={null} initialTemplate={template} initialEngine="codex" onReturn={() => {}} />
