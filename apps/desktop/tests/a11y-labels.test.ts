import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { STATE_LABELS } from '../src/lib/mascot.ts';

const types = readFileSync(new URL('../src/lib/types.ts', import.meta.url), 'utf8');
const mascot = readFileSync(new URL('../src/lib/Mascot.svelte', import.meta.url), 'utf8');
const chat = readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
const quickChat = readFileSync(new URL('../src/lib/QuickChat.svelte', import.meta.url), 'utf8');
const inbox = readFileSync(new URL('../src/lib/InboxView.svelte', import.meta.url), 'utf8');
const teamSetup = readFileSync(new URL('../src/lib/TeamSetup.svelte', import.meta.url), 'utf8');

const botState = types.match(/^export type BotState =([\s\S]*?);/m)?.[1];
assert.ok(botState, 'BotState debe seguir siendo una unión explícita de estados');
const states = [...botState.matchAll(/'([^']+)'/g)].map(([, state]) => state);

function assertStateLabels(stateNames: string[], labels: Record<string, string>): void {
  assert.deepEqual(Object.keys(labels).sort(), [...stateNames].sort(), 'cada estado BotState debe tener una etiqueta');
  const values = stateNames.map((state) => labels[state]);
  assert.ok(values.every((label) => typeof label === 'string' && label.trim().length > 0), 'las etiquetas no pueden estar vacías');
  assert.equal(new Set(values).size, values.length, 'cada estado debe tener un texto accesible distinto');
}

function iconOnlyButtons(source: string): Array<{ attributes: string; content: string }> {
  const start = source.indexOf('<div class="tools">');
  const end = source.indexOf('</form>', start);
  assert.ok(start >= 0 && end > start, 'el formulario del chat debe conservar su pie .tools');
  const tools = source.slice(start, end);
  const buttons: Array<{ attributes: string; content: string }> = [];
  const opening = /<button\b/g;
  for (let match = opening.exec(tools); match; match = opening.exec(tools)) {
    let endTag = match.index + match[0].length;
    let braces = 0;
    let quote = '';
    let escaped = false;
    for (; endTag < tools.length; endTag += 1) {
      const char = tools[endTag];
      if (quote) {
        if (escaped) escaped = false;
        else if (char === '\\') escaped = true;
        else if (char === quote) quote = '';
      } else if (char === '"' || char === "'" || char === '`') quote = char;
      else if (char === '{') braces += 1;
      else if (char === '}') braces -= 1;
      else if (char === '>' && braces === 0) break;
    }
    assert.ok(endTag < tools.length, 'cada botón debe tener una etiqueta de apertura completa');
    const close = tools.indexOf('</button>', endTag + 1);
    assert.ok(close >= 0, 'cada botón debe tener cierre');
    const attributes = tools.slice(match.index + '<button'.length, endTag);
    const content = tools.slice(endTag + 1, close);
    if (/<svg\b/.test(content) && content.replace(/<svg\b[\s\S]*?<\/svg>/g, '').trim() === '') {
      buttons.push({ attributes, content });
    }
    opening.lastIndex = close + '</button>'.length;
  }
  return buttons;
}

function assertIconButtonsNamed(source: string): void {
  const buttons = iconOnlyButtons(source);
  assert.ok(buttons.length > 0, 'debe comprobarse al menos un botón de icono del pie');
  for (const { attributes } of buttons) {
    const label = attributes.match(/\baria-label\s*=\s*(?:"([^"]*)"|'([^']*)'|\{([^}]*)\})/);
    assert.ok(label, `falta aria-label en botón solo con icono: ${attributes}`);
    const accessibleName = label[1] ?? label[2] ?? label[3] ?? '';
    assert.ok(accessibleName.trim(), `aria-label vacío en botón solo con icono: ${attributes}`);
  }
}

test('cada estado real de la mascota tiene etiqueta accesible no vacía y distinta', () => {
  assertStateLabels(states, STATE_LABELS);
  for (const lang of ['es', 'en']) {
    const dict = JSON.parse(readFileSync(new URL(`../src/locales/${lang}.json`, import.meta.url), 'utf8'));
    assertStateLabels(states, Object.fromEntries(states.map(state => [state, dict[`activity.bot.${state}`]])));
  }
  assert.ok(mascot.includes('t(`activity.bot.${botState}`, {}, $language)'));
  assert.match(mascot, /role="img"[\s\S]*?aria-label=\{label\}/);
});

test('la comprobación detecta una etiqueta de estado quitada en una copia temporal', () => {
  const temporaryLabels = { ...STATE_LABELS };
  delete temporaryLabels.listening;
  assert.throws(() => assertStateLabels(states, temporaryLabels));
});

// WCAG 2.5.3: el nombre accesible debe contener el texto visible del botón.
function assertProposalButtonNamed(source: string): void {
  const match = source.match(/aria-label="([^"]*)"[^\n]*>Cambiar la propuesta<\/button>/);
  assert.ok(match, 'el botón «Cambiar la propuesta» debe conservar su texto visible');
  assert.ok(match[1].includes('Cambiar la propuesta'), `el nombre accesible debe contener el texto visible: "${match[1]}"`);
}

test('el botón «Cambiar la propuesta» del equipo incluye su texto visible en el nombre accesible', () => {
  assertProposalButtonNamed(teamSetup);
});

test('la comprobación detecta un nombre accesible que no contiene el texto visible en una copia temporal', () => {
  const temporaryTeamSetup = teamSetup.replace('aria-label="Cambiar la propuesta de {entry.name}"', 'aria-label="Cambiar propuesta de {entry.name}"');
  assert.notEqual(temporaryTeamSetup, teamSetup, 'la etiqueta ficticia debe ser modificada');
  assert.throws(() => assertProposalButtonNamed(temporaryTeamSetup));
});

test('los botones del pie del chat que solo llevan icono tienen aria-label', () => {
  assertIconButtonsNamed(chat);
});

test('la comprobación detecta un aria-label quitado en una copia temporal', () => {
  const temporaryChat = chat.replace('aria-label="Adjuntar ficheros"', '');
  assert.notEqual(temporaryChat, chat, 'el botón ficticio debe ser modificado');
  assert.throws(() => assertIconButtonsNamed(temporaryChat));
});

test('el autocompletado de menciones conserva el textbox y relaciona opciones con IDs por instancia', () => {
  assert.match(chat, /const mentionListId = `chat-\$\{\+\+nextChatInstanceId\}-mention-list`/);
  assert.doesNotMatch(chat, /role="combobox"/);
  assert.doesNotMatch(chat, /aria-expanded=\{mentionOptions\.length > 0\}/);
  assert.match(chat, /aria-controls=\{mentionOptions\.length \? mentionListId : undefined\}/);
  assert.match(chat, /aria-activedescendant=\{mentionOptions\.length \? activeMentionOption\?\.id : undefined\}/);
  assert.match(chat, /id: `\$\{mentionListId\}-bot-\$\{encodeURIComponent\(b\.id\)\}`/);
  assert.match(chat, /id: `\$\{mentionListId\}-skill-\$\{encodeURIComponent\(k\.name\)\}`/);
  assert.match(chat, /<ul class="mentions" id=\{mentionListId\} role="listbox"/);
  assert.match(chat, /<li id=\{o\.id\} role="option" aria-selected=\{o\.id === activeMentionOption\?\.id\}>/);
});

test('las instrucciones de teclado solo se exponen como descripción de la lista Pendientes', () => {
  assert.match(inbox, /<p class="keys" aria-hidden="true">/);
  assert.match(inbox, /<span class="sr" id=\{keyboardHelpId\} hidden>/);
  assert.match(inbox, /<ul class="list"[^>]*aria-label="Pendientes" aria-describedby=\{keyboardHelpId\}>/);
});

test('Chat rápido publica el anuncio del ciclo en una región viva separada del texto incremental', () => {
  assert.match(quickChat, /<p bind:this=\{liveRegion\} class="sr" role="status" aria-live="polite" aria-atomic="true"><\/p>/);
  assert.match(quickChat, /createLiveAnnouncementQueue\(\(\) => liveRegion\)/);
  assert.match(quickChat, /\(revision, responseId, text, terminal\) => liveQueue\.enqueue\(revision, responseId, text, terminal\)/);
  assert.doesNotMatch(quickChat, /\{#key liveAnnouncement\.notice\?\.sequence/);
  assert.doesNotMatch(quickChat, /<div class="lines"[^>]*aria-live/);
});

test('QuickChat inicia la correlación antes de esperar el acuse y entrega la respuesta al módulo', () => {
  const start = quickChat.indexOf('const requestId = announcements.begin(ch.id, to?.id ?? \'\');');
  const send = quickChat.indexOf('const acc = await api.sendMessage');
  const applyEvent = quickChat.indexOf('announcements.event(e);');
  const confirm = quickChat.indexOf('announcements.accepted(ch.id, acc, requestId);');
  assert.ok(start >= 0 && start < send);
  assert.ok(applyEvent >= 0);
  assert.ok(confirm > send);
  assert.equal(quickChat.match(/announcements\.syncContext\(/g)?.length, 1);
  assert.match(quickChat, /function openInApp\([^)]*\) \{\n\s+announcementVisible = false;/);
  assert.match(quickChat, /function hide\(\) \{[\s\S]*?announcementVisible = false;/);
  assert.ok(quickChat.indexOf('announcements.stopRequested(requestId);') < quickChat.indexOf('const stopped = await api.stop(bot.id);'));
});
