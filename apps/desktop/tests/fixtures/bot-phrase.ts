import './skin-param';
import { mount } from 'svelte';
import { setLanguagePreference } from '../../src/lib/i18n';
import BotPhraseHarness from './BotPhraseHarness.svelte';

setLanguagePreference('es');
mount(BotPhraseHarness, { target: document.getElementById('app')! });
