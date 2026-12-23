import '@fontsource/nunito/500.css';
import '@fontsource/nunito/700.css';
import { mount } from 'svelte';
import { omarchyTheme } from '../../src/lib/omarchyTheme';
import { initSkin, setSkin, updateOmarchyTheme } from '../../src/lib/skin';
import ContactsReviewHarness from './ContactsReviewHarness.svelte';

/** `piel`: noche, grafito, calido u omarchy (tema claro). Sin ella no se toca el almacenamiento. */
const skin = new URLSearchParams(location.search).get('piel');
if (skin) {
  localStorage.setItem('omabot.skin', skin);
  if (skin === 'omarchy') {
    updateOmarchyTheme(omarchyTheme({ colors: {
      background: '#f4f4f5', foreground: '#18181b', accent: '#6d28d9', muted: '#52525b', lighter_background: '#ffffff', dark_background: '#e9e9ec',
    } }));
  }
  initSkin();
  setSkin(skin as Parameters<typeof setSkin>[0]);
}
mount(ContactsReviewHarness, { target: document.getElementById('app')! });
