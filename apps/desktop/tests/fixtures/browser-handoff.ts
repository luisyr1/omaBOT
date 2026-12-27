import '@fontsource/nunito/latin-500.css';
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-500.css';
import '../../src/app.css';
import './skin-param';
import { mount } from 'svelte';
import HandoffHarness from './HandoffHarness.svelte';

mount(HandoffHarness, { target: document.getElementById('app')! });
