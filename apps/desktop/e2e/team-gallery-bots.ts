/** Ajustes se carga bajo demanda. WebDriver ya limita la espera de galleryReady. */
export function openGalleryBots(target: HTMLElement, page = window) {
  const observer = new page.MutationObserver(open);
  function stop() {
    observer.disconnect();
    page.removeEventListener('pagehide', stop);
  }
  function open() {
    const buttons = target.querySelectorAll<HTMLButtonElement>('nav[aria-label="Secciones de Ajustes"] button');
    const button = [...buttons].find((item) => item.textContent?.trim().startsWith('Bots y permisos'));
    if (!button) return;
    stop();
    button.click();
    page.document.documentElement.dataset.galleryReady = 'true';
  }

  page.addEventListener('pagehide', stop);
  observer.observe(target, { childList: true, subtree: true, characterData: true });
  open();
}
