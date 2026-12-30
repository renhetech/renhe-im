import './styles/theme.css';
import './styles/global.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { registerServiceWorker } from './lib/pwa.ts';
import { isAndroidShell } from './lib/serverConfig.ts';

const target = document.getElementById('app');
if (!target) {
  throw new Error('Root #app element not found');
}

mount(App, { target });
// Inside the Android WebView shell, static assets are bundled locally in assets/web/.
registerServiceWorker(!import.meta.env.DEV && !isAndroidShell());
