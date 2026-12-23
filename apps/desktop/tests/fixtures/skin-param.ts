// `?skin=` elige la piel de una vista de prueba; `claro` es un tema claro de Omarchy, por el camino de la aplicación.
import { omarchyTheme } from '../../src/lib/omarchyTheme';
import { setSkin, updateOmarchyTheme } from '../../src/lib/skin';

const skin = new URLSearchParams(location.search).get('skin');
if (skin === 'claro') {
  const theme = omarchyTheme({ colors: { background: '#faf6ee', foreground: '#2b2722', accent: '#2a5583', red: '#9c2f2a', yellow: '#7a5200', green: '#37601a', cyan: '#1d6268', magenta: '#6b3f8c', orange: '#8a4a10' } });
  if (!theme) throw new Error('El tema de prueba no vale');
  updateOmarchyTheme(theme);
  setSkin('omarchy');
} else if (skin) document.documentElement.dataset.skin = skin;
