import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import '@fontsource-variable/bricolage-grotesque/index.css';
import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/500.css';
import '@fontsource/jetbrains-mono/700.css';
import './styles.css';
import './onboarding.css';

const docEl = document.documentElement;
docEl.dataset.tauri = '__TAURI_INTERNALS__' in window ? 'true' : 'false';
const hash = (window.location.hash || '').toLowerCase();
docEl.dataset.route = hash.startsWith('#settings')
  ? 'settings'
  : hash.startsWith('#card')
    ? 'card'
    : hash.startsWith('#lasso')
      ? 'lasso'
      : 'hud';

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>
);
