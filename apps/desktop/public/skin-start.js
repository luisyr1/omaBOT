// Script clásico local: el documento lo ejecuta antes de cargar el módulo de la app.
(() => {
  let skin;
  try {
    skin = localStorage.getItem('omabot.skin');
  } catch {
    // El almacenamiento puede estar bloqueado.
  }
  document.documentElement.dataset.skin = ['grafito', 'calido', 'negro', 'blanco'].includes(skin) ? skin : 'noche';
})();
