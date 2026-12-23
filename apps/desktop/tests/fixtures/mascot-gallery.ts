import '../../src/app.css';
import { mount } from 'svelte';
import MascotGalleryHarness from './MascotGalleryHarness.svelte';

mount(MascotGalleryHarness, { target: document.getElementById('app')! });
