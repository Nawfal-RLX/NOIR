import '@fontsource-variable/archivo/wdth.css';
import './styles/tokens.css';
import './styles/base.css';
import './styles/ui.css';
import './styles/shell.css';
import './styles/media.css';
import './styles/pages.css';
import './styles/onboarding.css';
import './styles/discoveries.css';
import './styles/settings.css';
import './styles/missing.css';
import './styles/details.css';
import './styles/player.css';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './app/App';
import { stampPlatform } from './services/platform';
import { applyRememberedPalette } from './app/theme';

// before anything is drawn: a few rules in the style sheets are written for one platform only
stampPlatform();
// and the colours last time, until the settings arrive (so a chosen theme does not start as the default one)
applyRememberedPalette();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
