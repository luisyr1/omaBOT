import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import { SKINS, skinFrom } from '../src/lib/skin.ts';
import { omarchyTheme } from '../src/lib/omarchyTheme.ts';

const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');

function variables(selector: string) {
  const start = css.indexOf(`${selector} {`);
  assert.notEqual(start, -1, selector);
  const body = css.slice(start, css.indexOf('\n}', start));
  return Object.fromEntries([...body.matchAll(/^  --([\w-]+):\s*([^;]+);/gm)]
    .map(([, name, value]) => [name, value]));
}

type Color = [r: number, g: number, b: number, alpha: number];

function color(tokens: Record<string, string>, value: string): Color {
  assert.ok(value);
  const alias = value.match(/^var\(--([\w-]+)\)$/);
  if (alias) return color(tokens, tokens[alias[1]]);
  if (value === 'transparent') return [0, 0, 0, 0];
  const mix = value.match(/^color-mix\(in srgb, (.+) ([\d.]+)%, (.+)\)$/);
  if (mix) {
    const a = color(tokens, mix[1]);
    const b = color(tokens, mix[3]);
    const w = Number(mix[2]) / 100;
    const alpha = a[3] * w + b[3] * (1 - w);
    const channel = (i: 0 | 1 | 2) => alpha === 0 ? 0
      : (a[i] * a[3] * w + b[i] * b[3] * (1 - w)) / alpha;
    return [channel(0), channel(1), channel(2), alpha];
  }
  assert.match(value, /^#[\da-f]{6}(?:[\da-f]{2})?$/i);
  const byte = (i: number) => parseInt(value.slice(i, i + 2), 16) / 255;
  return [byte(1), byte(3), byte(5), value.length === 9 ? byte(7) : 1];
}

function over(top: Color, base: Color): Color {
  assert.equal(base[3], 1, 'el fondo efectivo debe ser opaco');
  const channel = (i: 0 | 1 | 2) => top[i] * top[3] + base[i] * (1 - top[3]);
  return [channel(0), channel(1), channel(2), 1];
}

function luminance(channels: Color) {
  const [r, g, b] = channels.slice(0, 3).map((s) => s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function verify(tokens: Record<string, string>, fg: string, bg: string, threshold: number) {
  contrast(color(tokens, tokens[fg]), color(tokens, tokens[bg]), threshold, `${fg}/${bg}`);
}

function contrast(fg: Color, bg: Color, threshold: number, label: string) {
  const [dark, light] = [luminance(over(fg, bg)), luminance(bg)].sort((a, b) => a - b);
  const ratio = (light + 0.05) / (dark + 0.05);
  assert.ok(ratio >= threshold, `${label}: ${ratio.toFixed(2)}:1 < ${threshold}:1`);
}

type KnownException = { theme: string; pair: string; measured: number; minimum: number };
const knownAaExceptions: KnownException[] = [];
const checkedKnownAaExceptions = new Set<string>();

function verifyAA(theme: string, pair: string, fg: Color, bg: Color, minimum = 4.5) {
  const [dark, light] = [luminance(over(fg, bg)), luminance(bg)].sort((a, b) => a - b);
  const measured = (light + 0.05) / (dark + 0.05);
  const exception = knownAaExceptions.find((item) => item.theme === theme && item.pair === pair);
  if (exception) {
    checkedKnownAaExceptions.add(`${theme}\0${pair}`);
    assert.equal(exception.minimum, minimum, `${theme} · ${pair}: mínimo de la excepción`);
    assert.ok(measured < minimum, `${theme} · ${pair}: excepción obsoleta; ahora da ${measured.toFixed(2)}:1`);
    assert.ok(Math.abs(measured - exception.measured) < 0.01,
      `${theme} · ${pair}: la excepción medía ${exception.measured.toFixed(2)}:1 y ahora ${measured.toFixed(2)}:1`);
    return;
  }
  assert.ok(measured >= minimum, `${theme} · ${pair}: ${measured.toFixed(2)}:1 < ${minimum}:1`);
}

function rule(file: string, selector: string, property: string) {
  const style = readFileSync(new URL(`../src/lib/${file}.svelte`, import.meta.url), 'utf8');
  const start = style.indexOf(`\n  ${selector} {`);
  assert.notEqual(start, -1, selector);
  const body = style.slice(start, style.indexOf('\n  }', start));
  const found = body.match(new RegExp(`^    ${property}: ([^;]+);`, 'm'));
  assert.ok(found, `${file} ${selector}: ${property}`);
  return found[1];
}

function appRule(selector: string, property: string) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const block = css.match(new RegExp(`${escaped}\\s*\\{([^}]*)\\}`));
  assert.ok(block, selector);
  const found = block[1].match(new RegExp(`\\b${property}: ([^;]+);`));
  assert.ok(found, `${selector}: ${property}`);
  return found[1];
}

function chatFlashWash() {
  const style = readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
  assert.match(style, /\.flash\s*\{[^}]*animation:\s*flash\b/s);
  const frame = style.match(/@keyframes flash\s*\{\s*0%,\s*35%\s*\{([^}]*)\}/);
  assert.ok(frame, 'fotogramas visibles del destello');
  const found = frame[1].match(/\bbackground:\s*([^;]+);/);
  assert.ok(found, 'fondo del destello');
  return found[1];
}

const adjustedOmarchy = {
  colors: {
    background: '#101010', foreground: '#f0f0f0', accent: '#202020',
    muted: '#111111', dark_background: '#eeeeee', lighter_background: '#fafafa',
    green: '#121212', yellow: '#131313', red: '#141414', cyan: '#151515',
    magenta: '#161616', orange: '#171717',
  },
};

const samples = [
  ...Object.entries(SKINS).map(([id, label]) => ({
    label,
    override: id === 'noche' ? {} : variables(`:root[data-skin='${id}']`),
  })),
  ...[
    ['Omarchy claro marginal', '#757575', '#000000'],
    ['Omarchy oscuro', '#171823', '#eeeeff'],
    ['Omarchy claro', '#f4f4f5', '#18181b', '#7c3aed'],
    ['Omarchy cálido', '#252018', '#f6e8d2', '#be6d32'],
    ['Omarchy verde', '#17412f', '#f7fff9', '#52c878'],
  ].map(([label, background, foreground, accent = foreground]) => {
    const theme = omarchyTheme({ colors: { background, foreground, accent } });
    assert.ok(theme);
    return { label, override: theme.tokens };
  }),
  (() => {
    const theme = omarchyTheme(adjustedOmarchy);
    assert.ok(theme);
    return { label: 'Omarchy con tokens explícitos', override: theme.tokens };
  })(),
];

test('los fondos principales de las pieles puras son exactos', () => {
  for (const [skin, expected] of [['negro', '#000000'], ['blanco', '#ffffff']]) {
    const tokens = variables(`:root[data-skin='${skin}']`);
    assert.equal(tokens.bg, expected);
    assert.equal(tokens['bg-dark'], expected);
  }
});

test('Omarchy ajusta los fondos, el tono apagado y los colores semánticos explícitos', () => {
  const theme = omarchyTheme(adjustedOmarchy);
  assert.ok(theme);
  const tokens = { ...variables(':root'), ...theme.tokens };
  assert.notEqual(tokens.muted, adjustedOmarchy.colors.muted);
  assert.notEqual(tokens['bg-dark'], adjustedOmarchy.colors.dark_background);
  assert.notEqual(tokens.surface, adjustedOmarchy.colors.lighter_background);
  for (const [token, input] of [['green', 'green'], ['yellow', 'yellow'], ['red', 'red'],
    ['cyan', 'cyan'], ['purple', 'magenta'], ['orange', 'orange']] as const) {
    assert.notEqual(tokens[token], adjustedOmarchy.colors[input], token);
  }
});

for (const { label, override } of samples) {
  test(`contraste AA de ${label} en las parejas de la interfaz`, () => {
    const tokens = {
      ...variables(':root'),
      ...override,
    };
    const veil = color(tokens, rule('Attachments', '.zoom[open]', 'background'));
    const caption = color(tokens, rule('Attachments', '.caption', 'color'));
    const focus = color(tokens, rule('Attachments', '.zoom .btn:focus-visible', 'outline-color'));
    for (const base of ['bg', 'paper']) {
      contrast(caption, over(veil, color(tokens, tokens[base])), 4.5, `Adjunto ampliado sobre ${base}`);
      contrast(focus, over(veil, color(tokens, tokens[base])), 3, `Foco del adjunto ampliado sobre ${base}`);
    }
    for (const bg of ['bg', 'bg-dark', 'surface', 'surface-2']) {
      for (const fg of ['text', 'text-strong', 'muted', 'soft', 'blue', 'cyan',
        'green', 'yellow', 'red', 'purple', 'orange', 'teal']) {
        verify(tokens, fg, bg, 4.5);
      }
      for (const fg of ['cyan', 'control-line']) verify(tokens, fg, bg, 3);
    }
    for (const bg of ['blue', 'red', 'green', 'yellow']) verify(tokens, 'on-accent', bg, 4.5);
    verify(tokens, 'on-user', 'user', 4.5);
    verify(tokens, 'error-text', 'error-bg', 4.5);
    verify(tokens, 'text-strong', 'selection', 4.5);

    const get = (name: string) => color(tokens, tokens[name]);
    const draw = (file: string, selector: string, base: Color) =>
      over(color(tokens, rule(file, selector, 'background')), base);
    // Los spans de diff cubren el <pre>; las cabeceras son alternativas, no reciben lavado.
    const pre = color(tokens, rule('Chat', '.md :global(pre)', 'background'));
    const inheritedInk = color(tokens, rule('Chat', '.bot', 'color'));
    for (const [kind, selector] of [['añadida', '.md-diff-added'], ['eliminada', '.md-diff-removed']] as const) {
      const diff = over(color(tokens, appRule(selector, 'background')), pre);
      verifyAA(label, `diff Markdown ${kind}: tinta heredada/fondo`, inheritedInk, diff);
    }
    const metaInk = color(tokens, appRule('.md-diff-meta', 'color'));
    verifyAA(label, 'diff Markdown metadatos: --soft/pre sin lavado', metaInk, pre);
    // El destello usa el fondo y los colores declarados en Chat.svelte.
    const flashWash = color(tokens, chatFlashWash());
    const chatBackground = color(tokens, rule('Chat', 'main', 'background'));
    const flashedChat = over(flashWash, chatBackground);
    verifyAA(label, 'destello sistema: .system-msg sobre main + lavado',
      color(tokens, rule('Chat', '.system-msg', 'color')), flashedChat);
    verifyAA(label, 'destello autor: .author sobre main + lavado',
      color(tokens, rule('Chat', '.author', 'color')), flashedChat);
    // El destello queda detrás de las burbujas; el <pre> conserva su fondo interior.
    const botBubble = color(tokens, rule('Chat', '.bot', 'background'));
    const flashedBotBubble = over(botBubble, flashedChat);
    verifyAA(label, 'destello bot: tinta sobre burbuja',
      color(tokens, rule('Chat', '.bot', 'color')), flashedBotBubble);
    const botPre = over(pre, flashedBotBubble);
    for (const selector of ['.md-code-keyword', '.md-code-string', '.md-code-comment', '.md-code-name', '.md-code-number']) {
      const ink = color(tokens, appRule(selector, 'color'));
      verifyAA(label, `destello bot: ${selector} sobre pre`, ink, botPre);
    }
    const userBubble = color(tokens, rule('Chat', '.user', 'background'));
    const flashedUserBubble = over(userBubble, flashedChat);
    verifyAA(label, 'destello persona: .user sobre burbuja',
      color(tokens, rule('Chat', '.user', 'color')), flashedUserBubble);
    contrast(color(tokens, rule('Chat', '.bubble blockquote', 'color')), userBubble, 4.5, 'Cita dentro del mensaje propio');
    const waiting = draw('Chat', '.waiting-bar', get('bg'));
    contrast(color(tokens, rule('Chat', '.waiting-bar', 'color')), waiting, 4.5, 'Esperando respuestas');
    contrast(color(tokens, rule('Chat', '.waiting-bar strong', 'color')), waiting, 4.5, 'Barra: título');
    const orient = draw('Chat', '.waiting-bar button', waiting);
    contrast(color(tokens, rule('Chat', '.waiting-bar button', 'color')), orient, 4.5, 'Orientar');
    contrast(get('cyan'), orient, 3, 'Foco de Orientar');
    const rail = draw('Sidebar', '.rail', get('bg'));
    const railActive = draw('Sidebar', ".rail-item[aria-current='page']", rail);
    contrast(color(tokens, rule('Sidebar', '.rail-item', 'color')), rail, 4.5, 'Carril');
    contrast(color(tokens, rule('Sidebar', ".rail-item[aria-current='page']", 'color')), railActive, 4.5, 'Carril seleccionado');
    contrast(get('blue'), rail, 3, 'Foco del carril');
    contrast(get('blue'), railActive, 3, 'Foco del carril seleccionado');
    const railCount = draw('Sidebar', '.rail-count', rail);
    contrast(color(tokens, rule('Sidebar', '.rail-count', 'color')), railCount, 4.5, 'Contadores del carril');
    for (const bg of ['bg-dark', 'surface', 'surface-2']) {
      contrast(color(tokens, rule('Sidebar', '.channel-unread', 'color')), get(bg), 4.5, 'No leídos de canal');
    }
    const palette = draw('CommandPalette', '.panel', get('bg'));
    const selected = draw('CommandPalette', '.row.active', palette);
    for (const [state, base] of [['normal', palette], ['activo', selected]] as const) {
      const mark = draw('CommandPalette', 'mark', base);
      contrast(color(tokens, rule('CommandPalette', 'mark', 'color')), mark, 4.5, `Búsqueda ${state}`);
    }
    const quote = draw('ActivityPanel', '.msg.human', get('surface'));
    for (const fg of ['text', 'text-strong', 'muted', 'soft']) contrast(get(fg), quote, 4.5, `Mensaje humano: ${fg}`);
    const error = draw('ActivityPanel', '.err', get('surface-2'));
    for (const fg of ['text', 'red']) contrast(get(fg), error, 4.5, `Error de actividad: ${fg}`);
    for (const [kind, fg] of [['add', 'green'], ['del', 'red']] as const) {
      const diff = draw('DiffPanel', `.line.${kind}`, get('bg-dark'));
      for (const ink of [fg, 'muted']) contrast(get(ink), diff, 4.5, `Diff ${kind}: ${ink}`);
      contrast(get('blue'), diff, 3, `Diff ${kind} seleccionado`);
    }
    const logoInk = color(tokens, rule('PluginsView', '.logo', 'color'));
    const logoBackground = color(tokens, rule('PluginsView', '.logo', 'background'));
    verifyAA(label, 'logo genérico de plugin: on-accent/text', logoInk, logoBackground);
    for (const file of ['ApprovalExplain', 'QuestionCard']) {
      const background = draw(file, '.hidden-char', get('surface'));
      contrast(color(tokens, rule(file, '.hidden-char', 'color')), background, 4.5, file);
    }
    for (const base of ['bg', 'surface', 'user', 'paper']) {
      const overlay = draw('Chat', '.dropzone', get(base));
      contrast(get('text-strong'), overlay, 4.5, `Zona de soltar sobre ${base}`);
      contrast(get('blue'), overlay, 3, `Borde de zona de soltar sobre ${base}`);
    }
  });
}

test('cada excepción AA documentada corresponde a un par que sigue incumpliendo', () => {
  for (const exception of knownAaExceptions) {
    assert.ok(checkedKnownAaExceptions.has(`${exception.theme}\0${exception.pair}`),
      `${exception.theme} · ${exception.pair}: excepción sin una aserción correspondiente`);
  }
});

test('solo restaura identificadores conocidos y vuelve a Noche si el dato no sirve', () => {
  for (const skin of Object.keys(SKINS)) assert.equal(skinFrom(skin), skin);
  for (const bad of [null, 'sepia', 'constructor', { skin: 'calido' }]) {
    assert.equal(skinFrom(bad), 'noche');
  }
});

test('el documento restaura la piel con la entrada principal aún sin ejecutar', () => {
  const html = readFileSync(new URL('../index.html', import.meta.url), 'utf8');
  const early = html.match(/<script src="(\/skin-start\.js)"><\/script>/);
  assert.ok(early);
  assert.ok(early.index! < html.indexOf('<link rel="stylesheet"'));
  assert.ok(early.index! < html.indexOf('<script type="module"'));
  const script = readFileSync(new URL(`../public${early[1]}`, import.meta.url), 'utf8');
  const cases = [['grafito', 'grafito'], ['calido', 'calido'], ['negro', 'negro'], ['blanco', 'blanco'], ['noche', 'noche'],
    ['corrupta', 'noche'], [null, 'noche'], [new Error('almacenamiento bloqueado'), 'noche']] as const;
  for (const [value, expected] of cases) {
    const dataset: Record<string, string> = {};
    runInNewContext(script, {
      document: { documentElement: { dataset } },
      localStorage: { getItem(key: string) {
        assert.equal(key, 'omabot.skin');
        if (value instanceof Error) throw value;
        return value;
      } },
    });
    assert.equal(dataset.skin, expected);
  }
});
