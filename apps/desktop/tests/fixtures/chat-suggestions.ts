import ChatSuggestionsHarness from './ChatSuggestionsHarness.svelte';
import PermissionsTab from '../../src/lib/PermissionsTab.svelte';
import { mount } from 'svelte';

mount(ChatSuggestionsHarness, { target: document.getElementById('app')! });

export function mountPermissions() {
  return mount(PermissionsTab, {
    target: document.getElementById('app')!,
    props: { botId: 'bot-prueba', botName: 'Bot de prueba', developer: false },
  });
}
