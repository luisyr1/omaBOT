// Miniaturas de las pieles: copian las variables de verdad de `app.css`, así que una piel que
// cambie allí cambia también aquí. En `:root` no se pueden heredar dos pieles a la vez; por eso
// se declaran todas en el propio elemento de la miniatura.

import { reducedMotion } from './anim.ts';

type Rule = Pick<CSSRule, never> & { selectorText?: string; style?: CSSStyleDeclaration };

/** Variables de una piel como texto para `style`: las de la base y, encima, las suyas. */
export function skinVariables(skin: string, sheets: Iterable<{ cssRules: Iterable<Rule> }> = document.styleSheets as never): string {
  const base = new Map<string, string>();
  const own = new Map<string, string>();
  for (const sheet of sheets) {
    let rules: Iterable<Rule>;
    try { rules = sheet.cssRules; } catch { continue; /* Hoja de otro origen. */ }
    for (const rule of rules) {
      const selector = rule.selectorText?.replaceAll('"', "'");
      const target = selector === ':root' ? base : selector === `:root[data-skin='${skin}']` ? own : undefined;
      if (!target || !rule.style) continue;
      for (const name of rule.style) {
        if (name.startsWith('--')) target.set(name, rule.style.getPropertyValue(name).trim());
      }
    }
  }
  return [...base, ...own].map(([name, value]) => `${name}:${value}`).join(';');
}

let fading: ReturnType<typeof setTimeout> | undefined;

/**
 * Cambia la piel fundiendo sus colores, si la persona no lo evita. Sin `startViewTransition`: en
 * WebKitGTK sin aceleración gráfica cierra de golpe el proceso de la ventana.
 */
export function withSkinFade(change: () => void): void {
  const root = document.documentElement;
  if (!reducedMotion?.matches && !document.hidden) {
    clearTimeout(fading);
    root.classList.add('skin-fade');
    // Los colores de partida quedan fijados antes de cambiar las variables.
    void getComputedStyle(root).backgroundColor;
    fading = setTimeout(() => root.classList.remove('skin-fade'), 360);
  }
  change();
}
