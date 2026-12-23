import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import { mount } from 'svelte';
import SearchReportHarness from './SearchReportHarness.svelte';

mount(SearchReportHarness, { target: document.getElementById('app')! });
