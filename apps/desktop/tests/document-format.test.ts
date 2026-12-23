import assert from 'node:assert/strict';
import test from 'node:test';
import { characterStep, findAll, formatAt, formatLines, readFormat, inlineFormat, linkAt, newLine, setHeading, setLink, toggleEmphasis, toggleList, wordChanges, wordStep, type TextEdit } from '../src/lib/document-format.ts';
import { acceptHunk, addAsk, addComment, changeRequest, createDraft, editDraft, editHunk, extractFragment, loadAskReply, loadProposal, replyForAsk } from '../src/lib/document-draft.ts';
import { changeScope, formatNotes, type TextChange } from '../src/lib/format-changes.ts';
import { lookalikeNotes, revealAddress, revealHidden } from '../src/lib/hidden-text.ts';
import { renderMarkdown } from '../src/lib/markdown.ts';

/** Azar repetible: un fallo se puede volver a ver. */
function random(seed: number) {
  return () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 2 ** 32;
  };
}
const HARD = [
  '', '\n', '\n\n\n', 'sin salto final', 'final\n', '\r\nmixto\r\n\nfin\r', 'cr\rsuelto', '# \n#\n#sin espacio', '######## ocho', '\t- tab\n  1. dos\n    * tres',
  '**sin cerrar', '***a*b**', '_a_ __b__ *c*', '`x`` ` ``', '```\ncódigo **no**\n', '``` js\r\nlet a = 1;\r\n```\r\n', '|a|b|\n|---|:-:|\n|1|2|\nfuera', '| a \\| b | c |\n| --- | --- |\n| | |\n',
  '> cita\n>> dos\n>', '---\n***\n_ _ _', '![img](https://a.test/x.png) [t](https://a.test/_b_) [mal](javascript:alert(1)) https://a.test/fin).', '<script>alert(1)</script> &amp; &nbsp;',
  'emoji 👩‍👩‍👧‍👦 y é y ‮al revés‬ ​﻿   \u0000', 'sola \ud83d alta y \ude00 baja', '    cuatro espacios\n\t\n  ', '- \n- a\n-\n1. \n10) diez', '[^1]: https://ejemplo.test/fuente\n',
];
const PIECES = ['*', '**', '***', '_', '`', '```', '\n', '\r\n', ' ', '  ', '#', '# ', '- ', '1. ', '> ', '|', '---', '[', '](', ')', 'https://a.test/x', '!', '\\', 'hola', 'ñandú', '👍🏽', '\t', '.', 'a_b', '<b>', '́'];
const DOC = '# T\n\nuno **dos**\n- a\n  - b\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nx\n```\nfin';
const mixes = (count: number, size: number, seed: number, pieces = PIECES) => {
  const next = random(seed);
  return Array.from({ length: count }, () => Array.from({ length: Math.floor(next() * size) }, () => pieces[Math.floor(next() * pieces.length)]).join(''));
};

test('las líneas con formato suman el texto original, byte a byte, y sus tramos no se salen', () => {
  for (const source of [...HARD, ...mixes(4000, 40, 7)]) {
    const lines = formatLines(source);
    assert.equal(lines.map((line) => line.text + line.eol).join(''), source);
    for (const line of lines) {
      assert.equal(source.slice(line.start, line.start + line.text.length), line.text);
      for (const { from, to } of line.spans) assert.ok(from >= 0 && from <= to && to <= line.text.length, JSON.stringify([source, line]));
      if (line.cells.length) assert.equal(line.cells.map(({ from, to }) => line.text.slice(from, to)).join(''), line.text);
    }
  }
});

test('releer solo lo cambiado da lo mismo que leerlo entero', () => {
  const next = random(5);
  const shape = (source: string) => {
    let group = 0;
    let last = -1;
    return formatLines(source).map((line) => {
      if (line.group !== last) group += 1;
      last = line.group;
      return { ...line, group };
    });
  };
  const starts = ['', DOC, ...HARD, ...mixes(40, 60, 9)];
  for (const start of starts) {
    let text = start;
    for (let i = 0; i < 40; i++) {
      const from = Math.floor(next() * (text.length + 1));
      const to = next() < 0.6 ? from : Math.min(text.length, from + Math.floor(next() * 12));
      text = text.slice(0, from) + (next() < 0.75 ? PIECES[Math.floor(next() * PIECES.length)] : '') + text.slice(to);
      formatLines(text.slice(0, from) + text.slice(to));
      const again = shape(text);
      // Un texto sin nada en común obliga a leer de cero.
      formatLines('\u0001');
      assert.deepEqual(again, shape(text), JSON.stringify(text));
      formatLines(text);
    }
  }
});

/** Cada letra visible del HTML con las etiquetas que la envuelven. */
function letters(html: string): string[] {
  const out: string[] = [];
  const open: string[] = [];
  for (const [piece, close, tag, attributes] of html.matchAll(/<(\/?)(\w+)([^>]*)>|&(?:amp|lt|gt|quot);|[^<]/gs)) {
    if (!tag) { out.push(`${{ '&amp;': '&', '&lt;': '<', '&gt;': '>', '&quot;': '"' }[piece] ?? piece}:${[...open].sort().join()}`); continue; }
    if (close) open.pop();
    else open.push(tag === 'a' ? `a ${/href="([^"]*)"/.exec(attributes)![1].replaceAll('&amp;', '&')}` : tag);
  }
  return out;
}

test('el énfasis, el código y los enlaces son los mismos que en el chat (markdown.ts)', () => {
  const inline = PIECES.filter((piece) => !/[\n\r]|```/.test(piece) && piece !== '|').concat('[texto](https://a.test/b)', '[*b*](https://a.test)', '*https://a.test/c*', '&');
  let compared = 0;
  for (const source of [...mixes(6000, 14, 21, inline), '*a* **b** ***c*** _d_ `e`', '[a [b](https://a.test) c](https://a.test/d)',
    ...[1000, 1001].map((size) => `[${'a'.repeat(size)}](https://a.test)`), ...[2048, 2049].map((size) => `[a](https://${'b'.repeat(size)})`), '**[t](https://a.test)**, *https://a.test/x*.']) {
    // Empieza por una palabra para que siempre sea un párrafo: los bloques van en otra prueba.
    const text = `x ${source}`;
    const { spans } = inlineFormat(text);
    const mine = [...text].length === text.length ? text.split('').flatMap((char, i) => {
      const inside = spans.filter((span) => span.from <= i && span.to > i);
      if (inside.some((span) => span.kind === 'mark')) return [];
      const tags = inside.map((span) => ({ strong: 'strong', em: 'em', code: 'code', link: `a ${span.url}`, mark: '' })[span.kind]);
      return [`${char}:${['p', ...new Set(tags)].sort().join()}`];
    }) : null;
    if (!mine) continue;
    compared += 1;
    assert.deepEqual(mine, letters(renderMarkdown(text)).map((item) => {
      const [char, tags] = [item[0], item.slice(2)];
      return `${char}:${[...new Set(tags.split(','))].sort().join()}`;
    }), JSON.stringify(text));
  }
  assert.ok(compared > 3000);
});

test('reconoce títulos, listas, citas, reglas, código y tablas donde los hay', () => {
  const blocks = (source: string) => formatLines(source).map((line) => line.block).join(' ');
  assert.equal(blocks('# T\n\ntexto\n### tres\n#no'), 'h1 blank p h3 p');
  assert.equal(blocks('- a\n  1. b\n> c\n---\n- - -'), 'ul ol quote rule rule');
  assert.equal(blocks('```md\n# no es título\n```\nfin'), 'fence code fence p');
  assert.equal(blocks('```\nsin cerrar\n- a'), 'fence code code');
  assert.equal(blocks('| a | b |\n| --- | --- |\n| 1 | 2 |\n\na | b'), 'thead tsep trow blank p');
  assert.equal(formatLines('| a \\| b | c |\n|---|---|')[0].cells.length, 2);
});

/** Aplica una orden y devuelve el texto con la selección entre corchetes dobles. */
function applied(marked: string, command: (text: string, start: number, end: number) => TextEdit | null): string {
  const start = marked.indexOf('⟦');
  const end = marked.indexOf('⟧') - 1;
  const text = marked.replace(/[⟦⟧]/g, '');
  const edit = command(text, start, end);
  if (!edit) return marked;
  const next = text.slice(0, edit.from) + edit.insert + text.slice(edit.to);
  return `${next.slice(0, edit.start)}⟦${next.slice(edit.start, edit.end)}⟧${next.slice(edit.end)}`;
}
const bold = (text: string, a: number, b: number) => toggleEmphasis(text, a, b, 'strong');
const italic = (text: string, a: number, b: number) => toggleEmphasis(text, a, b, 'em');

test('negrita y cursiva se ponen, se quitan y no rompen bloques', () => {
  assert.equal(applied('uno ⟦dos⟧ tres', bold), 'uno **⟦dos⟧** tres');
  assert.equal(applied('uno **⟦dos⟧** tres', bold), 'uno ⟦dos⟧ tres');
  assert.equal(applied('uno ⟦**dos**⟧ tres', bold), 'uno ⟦dos⟧ tres');
  assert.equal(applied('uno ⟦ dos ⟧tres', bold), 'uno  **⟦dos⟧** tres', 'los espacios quedan fuera de los signos');
  assert.equal(applied('pal⟦⟧abra', italic), '*pal⟦⟧abra*');
  assert.equal(applied('**⟦a⟧**', italic), '***⟦a⟧***');
  assert.equal(applied('***⟦a⟧***', bold), '*⟦a⟧*');
  assert.equal(applied('a ⟦⟧ b', bold), 'a **⟦⟧** b');
  assert.equal(applied('# ⟦Uno\n\n- dos⟧', bold), '# ⟦**Uno**\n\n- **dos**⟧', 'cada línea lleva sus signos, detrás de la marca del bloque');
  assert.equal(applied('```\n⟦a⟧\n```', bold), '```\n⟦a⟧\n```', 'el código no se toca');
});

test('título, lista, enlace e Intro editan solo la marca de su línea', () => {
  const h2 = (text: string, a: number, b: number) => setHeading(text, a, b, 2);
  assert.equal(applied('a\n- ⟦b⟧\nc', h2), 'a\n## ⟦b⟧\nc');
  assert.equal(applied('### ⟦b⟧', (text, a, b) => setHeading(text, a, b, 0)), '⟦b⟧');
  assert.equal(applied('⟦a\n\nb\n⟧c', toggleList), '- ⟦a\n\n- b\n⟧c');
  assert.equal(applied('- ⟦a\n- b⟧', toggleList), '⟦a\nb⟧');
  assert.equal(applied('ver ⟦la web⟧', (text, a, b) => setLink(text, a, b, 'https://a.test/x')), 'ver [⟦la web⟧](https://a.test/x)');
  assert.equal(applied('ver [la ⟦web⟧](https://a.test)', (text, a, b) => setLink(text, a, b, '')), 'ver ⟦la web⟧');
  for (const bad of ['javascript:alert(1)', 'ftp://a.test', 'https://a.test/con espacio', 'a.test']) assert.equal(setLink('x', 0, 1, bad), null, bad);
  assert.deepEqual(linkAt('ver [la web](https://a.test)', 6, 8)?.url, 'https://a.test');
  assert.equal(applied('- a⟦⟧', newLine), '- a\n- ⟦⟧');
  assert.equal(applied('9. a⟦⟧b', newLine), '9. a\n10. ⟦⟧b');
  assert.equal(applied('- a\n- ⟦⟧', newLine), '- a\n⟦⟧', 'en un elemento vacío, sale de la lista');
  assert.equal(applied('a⟦⟧\r\nb', newLine), 'a\r\n⟦⟧\r\nb', 'conserva el tipo de salto del documento');
  assert.deepEqual(formatAt('# **a** b', 4, 5), { block: 'h1', strong: true, em: false, link: false });
});

test('buscar no distingue tildes ni mayúsculas y borrar respeta letras compuestas', () => {
  assert.deepEqual(findAll('Información y informacion', 'INFORMACIÓN'), [{ start: 0, end: 11 }, { start: 14, end: 25 }]);
  assert.deepEqual(findAll('aaaa', 'aa'), [{ start: 0, end: 2 }, { start: 2, end: 4 }]);
  assert.deepEqual(findAll('a', ''), []);
  const text = 'a👩‍👩‍👧‍👦é\r\n';
  assert.equal(characterStep(text, text.length, true), text.length - 2);
  assert.equal(characterStep(text, text.length - 2, true), text.length - 4);
  assert.equal(characterStep(text, 1, false), text.length - 4);
});

test('borrar una palabra se queda en su línea y separa letras de signos', () => {
  const cut = (text: string, at: number, back: boolean) => { const to = wordStep(text, at, back); return back ? text.slice(0, to) + text.slice(at) : text.slice(0, at) + text.slice(to); };
  assert.equal(cut('uno dos  ', 9, true), 'uno ');
  assert.equal(cut('uno **dos**', 11, true), 'uno **dos');
  assert.equal(cut('uno\n# ', 6, true), 'uno\n');
  assert.equal(cut('uno\n', 4, true), 'uno');
  assert.equal(cut('uno\r\n', 5, true), 'uno');
  assert.equal(cut('a ñandú 👍🏽', 1, false), 'a 👍🏽');
  assert.equal(cut('👍🏽', 0, false), '');
  assert.equal(wordStep('', 0, true), 0);
});

test('los cambios palabra a palabra reconstruyen lo nuevo y no se mezclan textos distintos', () => {
  const rebuild = (before: string, after: string) => {
    const changes = wordChanges(before, after);
    if (!changes) return null;
    let at = 0;
    let out = '';
    for (const change of changes) { out += before.slice(at, change.at) + change.inserted; at = change.at + change.removed; }
    return out + before.slice(at);
  };
  assert.deepEqual(wordChanges('Las ventas subieron en marzo.', 'Las ventas subieron un 12 % en marzo.'), [{ at: 20, removed: 0, inserted: 'un 12 % ' }]);
  assert.deepEqual(wordChanges('un plan anual caro', 'un proyecto mensual caro'), [{ at: 3, removed: 10, inserted: 'proyecto mensual' }]);
  assert.equal(wordChanges('nada que ver aquí', 'otra frase totalmente distinta'), null);
  assert.equal(wordChanges('uno dos tres', 'uno dos\ncuatro tres'), null, 'con líneas nuevas se enseña entero');
  let seen = 0;
  const next = random(3);
  for (const before of mixes(1500, 24, 31, ['uno', 'dos', ' ', ' ', ',', '**', '\n', 'ñ', '👍🏽'])) {
    const after = before.replace(/uno|dos/g, (word) => next() < 0.2 ? 'tres' : word);
    const built = rebuild(before, after);
    if (built !== null) { seen += 1; assert.equal(built, after); }
  }
  assert.ok(seen > 500);
});

const ASK = { code: 'D-TEST1', request: 'más breve' };
const asking = (markdown: string, quote: string) => {
  const draft = createDraft({ id: 'p', version: 3, markdown }, 1);
  const start = markdown.indexOf(quote);
  return addAsk(draft, { ...ASK, start, end: start + quote.length });
};

test('la petición al bot cita el fragmento entero, lleva su referencia y dice que no se publique', () => {
  const message = changeRequest({ pageTitle: 'Informe', baseVersion: 3, code: ASK.code }, 'uno\n\ndos ', ' más breve ');
  assert.match(message, /«Informe» \(versión 3\)[\s\S]*\n> uno\n>\n> dos\n\nQué quiero: más breve\n[\s\S]*no modifiques la página publicada[\s\S]*Referencia D-TEST1/);
});

const REF = 'x\n\n(Referencia D-TEST1: déjala.)';
const human = (id: string, text: string) => ({ id, author: { kind: 'human' }, text });
const bot = (id: string, to: string, text = 'respuesta', by = 'redactor') => ({ id, author: { kind: 'bot', bot_id: by }, text, in_reply_to: to });
type Seen = { state: string; answers?: { reply: { id: string }; shared: boolean }[] };
const replies = (messages: (ReturnType<typeof human> | ReturnType<typeof bot>)[], botOf?: (text: string) => string | undefined) => {
  const found: Seen = replyForAsk(messages, ASK.code, botOf);
  return found.answers ? found.answers.map(({ reply, shared }) => (shared ? `${reply.id} (varios)` : reply.id)) : found.state;
};

test('la respuesta a una petición es solo la del bot al mensaje que lleva su referencia', () => {
  assert.equal(replies([human('1', 'hola'), bot('2', '1', `cito ${REF}`)]), 'unsent');
  const waiting = [human('1', REF), human('3', 'otra cosa'), bot('4', '3', 'respuesta a otra cosa'), bot('5', '1', '  ')];
  assert.equal(replies(waiting), 'waiting');
  assert.deepEqual(replies([...waiting, bot('6', '1', 'primera'), human('7', `retocada ${REF}`), bot('8', '7', 'segunda')]), ['8', '6'], 'enviada dos veces, se ofrecen las dos');
});

test('citar la petición en otro mensaje no hace pasar su respuesta por la buena', () => {
  const quoting = `${REF.split('\n').map((line) => `> ${line}`).join('\n')}\n\n¿Qué te parece esta idea?`;
  assert.equal(replies([human('1', quoting), bot('2', '1', 'Me parece bien')]), 'unsent');
  assert.deepEqual(replies([human('1', REF), bot('2', '1', 'buena'), human('3', quoting), bot('4', '3', 'Me parece bien')]), ['2']);
  assert.equal(replies([human('1', 'hablemos de D-TEST1'), bot('2', '1', 'vale')]), 'unsent', 'nombrarla de pasada tampoco cuenta');
});

test('en un grupo solo vale el bot al que se pidió, y si no se sabe se ofrecen todos', () => {
  const group = [human('1', `@Redactor ${REF}`), bot('2', '1', 'del revisor', 'revisor'), bot('3', '1', 'del redactor')];
  assert.deepEqual(replies(group, () => 'redactor'), ['3']);
  assert.deepEqual(replies(group), ['2', '3']);
  assert.equal(replies(group.slice(0, 2), () => 'redactor'), 'waiting', 'que conteste otro no basta');
});

test('en un grupo, sin mención y con mensajes juntos, no se da por buena la respuesta', () => {
  const asked = (messages: Parameters<typeof replies>[0], botOf?: (text: string) => string | undefined) => {
    const found = replyForAsk(messages, ASK.code, botOf);
    return found.state === 'ready' && found.answers.map(({ shared, addressed }) => [shared, addressed]);
  };
  const joined = [human('1', REF), human('2', '@Revisor, ¿qué hora es?'), bot('3', '2', 'Las cinco', 'revisor')];
  assert.deepEqual(asked(joined), [[true, false]], 'puede ser de otro bot a otra pregunta');
  assert.deepEqual(asked(joined, () => 'revisor'), [[true, true]]);
});
test('si el bot juntó varios mensajes en la cola, su única respuesta vale para todos y se avisa', () => {
  const system = { id: 's', author: { kind: 'system' }, text: 'El turno falló', in_reply_to: '1' };
  const mine = human('1', REF);
  // Como lo guarda omabotd: los mensajes juntados, seguidos, y la respuesta enlazada al último.
  assert.deepEqual(replies([bot('0', 'a'), mine, human('2', 'y'), human('3', 'z'), bot('4', '3')]), ['4 (varios)']);
  assert.deepEqual(replies([human('0', 'antes'), mine, bot('4', '1')]), ['4']);
  // Si en medio falló su turno o contestó a otra cosa, lo que viene después no es suyo.
  assert.equal(replies([mine, system, human('2', 'y'), bot('3', '2')]), 'waiting');
  assert.equal(replies([mine, bot('9', 'a'), human('2', 'y'), bot('3', '2')]), 'waiting');
  assert.equal(replies([mine, human('2', 'y')]), 'waiting');
});

test('del mensaje del bot se toma su bloque; sin bloque, o si queda más detrás, se avisa', () => {
  const fragment = (text: string) => { const { text: found, loose, more } = extractFragment(text); return [found, loose, more]; };
  assert.deepEqual(fragment('Claro:\n```markdown\nnuevo\n```'), ['nuevo\n', false, false]);
  assert.deepEqual(fragment('Claro:\n```markdown\nnuevo\n```\nDime.'), ['nuevo\n', false, true]);
  assert.deepEqual(fragment('```\nnuevo\n```'), ['nuevo\n', false, false]);
  assert.deepEqual(fragment('````md\n```sh\nls\n```\n````'), ['```sh\nls\n```\n', false, false]);
  // El bot no alargó las comillas: el bloque de dentro cierra el de fuera y falta la mitad.
  assert.deepEqual(fragment('```markdown\nAntes\n```sh\nls\n```\nDespués\n```'), ['Antes\n```sh\nls\n', false, true]);
  assert.deepEqual(fragment('```markdown\nuno\n```\n\n```markdown\ndos\n```'), ['uno\n', false, true]);
  assert.deepEqual(fragment('nuevo'), ['nuevo', true, false]);
});

test('con textos repetidos, el comentario sigue al suyo aunque se escriba uno igual delante', () => {
  const draft = addComment(createDraft({ id: 'p', version: 1, markdown: 'uno uno' }, 1), 4, 7, 'el segundo');
  const change = { from: 0, to: 0, insert: 'uno ' };
  assert.equal(editDraft(draft, 'uno uno uno', change).comments[0].start, 8);
  // Un cambio que no cuadra con el texto no se cree: se deduce, como antes.
  assert.equal(editDraft(draft, 'uno unos', change).comments[0].start, 4);
});

test('una propuesta con saltos simples no cambia todo un documento con saltos de Windows', () => {
  const base = 'uno\r\ndos\r\n\r\ntres\ncuatro\r\n';
  const draft = loadProposal(createDraft({ id: 'p', version: 1, markdown: base }, 1), 'uno\ndos y pico\n\ntres\ncuatro\ncinco\n');
  assert.deepEqual(draft.proposal?.hunks.map(({ start, removed, inserted }) => [start, removed, inserted]), [[5, 'dos\r\n', 'dos y pico\r\n'], [base.length, '', 'cinco\r\n']]);
  const done = acceptHunk(editHunk(draft, 1, 'dos\ny pico\n'), 1);
  assert.equal(done.markdown, base.replace('dos', 'dos\r\ny pico'), 'lo retocado entra con los saltos del documento');
  assert.equal(loadProposal(createDraft({ id: 'p', version: 1, markdown: base }, 1), base.replaceAll('\r\n', '\n')).proposal?.hunks.length, 0);
  assert.equal(loadProposal(createDraft({ id: 'p', version: 1, markdown: 'a\nb\n' }, 1), 'a\r\nb\r\n').proposal?.hunks.length, 0);
});

test('lo que no se ve sale escrito, y lo legítimo se respeta', () => {
  assert.equal(revealHidden('a\u200bb \u202eal revés\u202c'), 'a⟦U+200B⟧b ⟦U+202E⟧al revés⟦U+202C⟧');
  assert.equal(revealHidden('p\u0430ypal'), 'p\u0430⟦U+0430⟧ypal');
  for (const fine of ['áéñ ü ¿?', '👨‍👩‍👧 ❤️ 1️⃣ 👍🏽', 'Привет Ελλάδα', '🏴\u{e0067}\u{e0062}\u{e007f}', 'می\u200cخواهم']) assert.equal(revealHidden(fine), fine);
});

test('textos hostiles de 50 KB se leen sin atascarse', () => {
  const size = 50_000;
  const fill = (piece: string) => piece.repeat(Math.ceil(size / piece.length));
  for (const piece of ['[', '](', '[a](http', '](https://a', '*a* ', '**', '_a', '`', 'https://a.*b* ', 'https://a....', '| ', '|a ', '- ', '> ', ' \\|', '\t', '[[a]', 'http://']) {
    const text = fill(piece);
    for (const source of [text, `|${text}|\n|---|\n|${text} x|`, `- ${text}x`]) {
      const begin = performance.now();
      formatLines(source);
      formatLines('');
      const spent = performance.now() - begin;
      assert.ok(spent < 1500, `«${piece}» repetido: ${Math.round(spent)} ms`);
    }
  }
});

test('la respuesta entra como cambio por decidir en su fragmento y no toca el texto', () => {
  const text = 'Antes.\n\nUna frase larga y pesada. Otra.\n';
  let draft = asking(text, 'frase larga y pesada');
  // Escribir antes del fragmento lo mueve, no lo invalida.
  draft = editDraft(draft, `# T\n\n${text}`);
  const { draft: loaded, outcome, first } = loadAskReply(draft, ASK.code, '\nfrase breve\n');
  assert.equal(outcome, 'loaded');
  assert.equal(loaded.markdown, `# T\n\n${text}`);
  assert.deepEqual(loaded.asks, []);
  assert.equal(loaded.proposal?.hunks[0].status, 'pending');
  assert.equal(acceptHunk(loaded, first!).markdown, '# T\n\nAntes.\n\nUna frase breve. Otra.\n', 'conserva lo que rodea al fragmento');
  assert.equal(loadAskReply(draft, ASK.code, 'frase larga y pesada').outcome, 'same');
});

test('si el fragmento cambió después de pedirlo, la respuesta no se puede aplicar', () => {
  const draft = editDraft(asking('Una frase larga. Fin', 'frase larga'), 'Una frase muy larga. Fin');
  assert.equal(draft.asks?.[0].stale, true);
  const { draft: loaded, outcome, first } = loadAskReply(draft, ASK.code, 'frase breve');
  assert.equal(outcome, 'stale');
  assert.equal(loaded.proposal?.hunks[0].status, 'conflict');
  assert.equal(acceptHunk(loaded, first!).markdown, 'Una frase muy larga. Fin');
});

test('dos peticiones conviven, y sobre el mismo sitio espera la segunda', () => {
  let draft = asking('uno dos tres cuatro', 'uno');
  draft = addAsk(draft, { code: 'D-B', start: 8, end: 12, request: 'b' });
  draft = addAsk(draft, { code: 'D-C', start: 0, end: 7, request: 'c' });
  draft = loadAskReply(draft, ASK.code, 'UNO').draft;
  draft = loadAskReply(draft, 'D-B', 'TRES').draft;
  assert.deepEqual(draft.proposal?.hunks.map(({ id, start, inserted }) => [id, start, inserted]), [[1, 0, 'UNO'], [2, 8, 'TRES']]);
  const third = loadAskReply(draft, 'D-C', 'otra');
  assert.equal(third.outcome, 'overlap');
  assert.equal(third.draft, draft, 'la petición sigue ahí para más tarde');
  assert.equal(acceptHunk(acceptHunk(draft, 1), 2).markdown, 'UNO dos TRES cuatro');
});

// --- Propuestas con su aspecto: lo que un signo cambia y no se ve se dice con palabras (#1248) ---

/** Cambios de `before` a `after` como los propone el bot, y lo que se avisa de cada uno. */
const proposal = (before: string, after: string): TextChange[] => loadProposal(createDraft({ id: 'p', version: 1, markdown: before }, 1), after).proposal!.hunks;
const told = (before: string, after: string) => proposal(before, after).flatMap((change) => formatNotes(change, changeScope(change, before)));

test('cambiar solo el formato se dice con palabras, y cambiar el texto no avisa de más', () => {
  assert.deepEqual(told('Un **mantenimiento anual** caro.', 'Un **mantenimiento de doce meses** caro.'), []);
  assert.deepEqual(told('- uno\n- dos\n', '- uno\n- dos\n- tres\n'), []);
  assert.deepEqual(told('Fin.', 'Un cierre **nuevo**.'), [], 'la negrita nueva ya se ve');
  assert.deepEqual(told('Un mantenimiento anual caro.', 'Un **mantenimiento anual** caro.'), ['Pasa a negrita: «mantenimiento anual»']);
  assert.deepEqual(told('Un *plan* y `x`.', 'Un plan y x.'), ['Deja de ir en cursiva: «plan»', 'Deja de ir en código: «x»']);
  assert.deepEqual(told('# Uno dos\n', '### Uno dos\n'), ['Pasa de título 1 a título 3: «Uno dos»']);
  assert.deepEqual(told('uno\n\ndos\n', 'uno\n\n- dos\n'), ['Pasa de texto normal a lista con viñetas: «dos»']);
  assert.deepEqual(told('- uno\n- dos\n', '- uno\n  - dos\n'), ['Cambia de nivel: «dos»', 'Solo cambian espacios o saltos de línea.']);
  assert.deepEqual(told('> uno\n', '> > uno\n'), ['Cambia de nivel: «uno»']);
  assert.deepEqual(told('Un _plan_ hoy.', 'Un *plan* mañana.'), ['Cambian los signos de Markdown, aunque se vea igual: * en lugar de _']);
  assert.deepEqual(told('* a\n', '- a\n'), ['Cambian los signos de Markdown, aunque se vea igual: - en lugar de *']);
  assert.equal(told('a\n\n***\n\nb', 'a\n\n---\n\nb').length, 1);
});

test('una línea en blanco que se añade o se quita se dice, también con otro cambio a la vez', () => {
  const scoped = (text: string, start: number, removed: string, inserted: string) => { const change = { start, removed, inserted }; return formatNotes(change, changeScope(change, text)); };
  assert.deepEqual(told('Uno\nDos\n', 'Uno\n\nDos\n'), ['Se añade una línea en blanco']);
  assert.deepEqual(told('Uno\n\nDos\n', 'Uno\nDos\n'), ['Se quita una línea en blanco']);
  assert.deepEqual(told('Uno\n\n\n\nDos\n', 'Uno\n\nDos\n'), ['Se quitan 2 líneas en blanco']);
  assert.deepEqual(told('Uno\r\n\r\nDos', 'Uno\r\nDos'), ['Se quita una línea en blanco']);
  assert.deepEqual(scoped('Uno\n\nDos sigue\n', 4, '\nDos sigue', 'Dos sigue bien'), ['Se quita una línea en blanco'], 'con una palabra nueva');
  assert.deepEqual(told('Uno\n\nDos sigue\n', 'Uno\nDos sigue bien\n').filter((note) => /blanco/.test(note)), ['Se quita una línea en blanco']);
  assert.deepEqual(told('Uno\n', 'Uno\n\nDos\n'), [], 'un párrafo nuevo ya se ve entero');
  assert.deepEqual(scoped('Uno dos', 7, '', '\n'), ['Solo cambian espacios o saltos de línea.']);
});

test('avisa de lo que se ve igual y no lo es, y no de quien escribe en otro alfabeto', () => {
  const [fake] = lookalikeNotes('Un caso claro.', 'Un \u0441\u0430\u0455\u043e claro.');
  assert.match(fake, /^«\u0441\u0430\u0455\u043e» se ve igual que «caso», pero no es la misma palabra/);
  assert.equal(told('Un caso claro.', 'Un \u0441\u0430\u0455\u043e claro.').length, 1, 'llega a la propuesta');
  assert.match(told('Un caso claro.', 'Un \u0441\u0430\u0441\u043e claro.')[0], /letras de otro alfabeto/, 'casi igual, pero toda en cirílico');
  assert.match(lookalikeNotes('un café', 'un cafe\u0301')[0], /otros caracteres/);
  assert.equal(lookalikeNotes('\u0441\u0430\u0455\u043e', 'caso').length, 1);
  for (const [before, after] of [['Voy a casa y vuelvo.', 'Я иду домой, а она у окна.'], ['Он и она у окна.', 'Он с ней у окна.'], ['Он у окна.', 'Y a casa.'], ['Ο λόγος', 'Η αρχή'], ['Un caso.', 'Un plan.'], ['año', 'años']]) {
    assert.deepEqual(lookalikeNotes(before, after), [], `${before} → ${after}`);
  }
});

test('un dominio con letras no latinas se enseña también como lo usa el navegador', () => {
  const url = 'https://\u0441\u0430\u0441\u043e.test/x';
  assert.equal(revealAddress(url), `${url} (dominio: ${new URL(url).hostname})`);
  assert.match(new URL(url).hostname, /^xn--/);
  assert.match(revealAddress('https://f\u0131rma.test/'), /dominio: xn--/, 'i sin punto');
  assert.match(revealAddress('https://%D1%81%D0%B0%D1%81%D0%BE.test/'), /dominio: xn--/);
  for (const plain of ['https://caso.test/x', 'https://españa.test/', 'https://camión.test/', 'https://a.test/дом', 'https://%', 'nada']) assert.equal(revealAddress(plain), plain);
  assert.ok(told('[x](https://caso.test/x).', `[x](${url}).`).some((note) => note.startsWith('Enlace nuevo') && note.includes('xn--')));
});

test('de un enlace se dice siempre a dónde lleva, aunque el texto se vea igual', () => {
  const [a, b] = ['https://a.test/1', 'https://b.test/2'];
  assert.deepEqual(told(`[x](${a}).`, `[x](${b}).`), [`Enlace nuevo: ${b}`, `Enlace que se quita: ${a}`]);
  assert.deepEqual(told(`[x](${a}) y [y](${b}).`, `[x](${b}) y [y](${a}).`), [`El enlace «x» lleva a ${b}`, `El enlace «y» lleva a ${a}`], 'dos destinos intercambiados');
  assert.deepEqual(told(`[x](${a}) [x](${b})`, `[x](${b}) [x](${a})`), [`El enlace «x» lleva a ${b}`, `El enlace «x» lleva a ${a}`]);
  assert.deepEqual(told(`[x](${a}) [y](${a})`, `[x](${a}) y`), [`Deja de ser un enlace: «y», que llevaba a ${a}`]);
  assert.ok(told('| a | b |\n|---|---|\n| 1 | 2 |\n', `| a | b |\n|---|---|\n| 1 | 2 |\n| [3](${a}) | 4 |\n`).includes(`Enlace nuevo: ${a}`), 'también en una fila nueva');
});

test('azar: ningún cambio de formato, de enlace o de signos se queda sin decir', () => {
  // Leído aparte: cada letra a la vista con su bloque y su formato, y el texto sin los signos.
  const open = (line: ReturnType<typeof readFormat>[number], i: number) => line.spans.filter((span) => span.from <= i && span.to > i).map((span) => span.kind);
  const marked = (line: ReturnType<typeof readFormat>[number], i: number) => !['fence', 'tsep'].includes(line.block) && !(line.block === 'ol' && i < line.prefix) && open(line, i).includes('mark');
  const letters = (source: string) => readFormat(source).flatMap((line) => line.text.split('').flatMap((char, i) => (marked(line, i) || !/[\p{L}\p{N}]/u.test(char) ? []
    : `${char}:${line.block}:${open(line, i).filter((kind) => kind !== 'link').sort()}`))).join();
  const shown = (source: string) => readFormat(source).map((line) => line.text.split('').filter((_, i) => !marked(line, i)).join('')).join('\n');
  const words = (source: string) => shown(source).match(/[\p{L}\p{N}]+/gu)?.join(' ');
  const pieces = ['*', '**', '_', '`', '# ', '- ', '* ', '> ', '1. ', '\n', '\n\n', ' ', 'uno', 'dos', 'tres', '[a](https://a.test)', '[a](https://b.test)', 'https://c.test', '\n```\n', '\n| a | b |\n|---|---|\n| 1 | 2 |\n'];
  let compared = 0;
  const texts = mixes(4000, 14, 77, pieces);
  const next = random(8);
  for (const before of texts) {
    // Un retoque pequeño: quitar, poner o cambiar un trozo.
    const at = Math.floor(next() * (before.length + 1));
    const after = before.slice(0, at) + (next() < 0.7 ? pieces[Math.floor(next() * pieces.length)] : '') + before.slice(at + Math.floor(next() * 4));
    for (const change of proposal(before, after)) {
      const notes = formatNotes(change, changeScope(change, before)).join('\n');
      // Aceptado solo este, sin los demás.
      const done = before.slice(0, change.start) + change.inserted + before.slice(change.start + change.removed.length);
      const urls = (source: string) => readFormat(source).flatMap((line) => line.spans.flatMap(({ url }) => url ?? []));
      for (const url of urls(done)) if (!urls(before).includes(url)) assert.ok(notes.includes(url), JSON.stringify([before, done, notes]));
      // Con otras palabras, lo nuevo se enseña entero con su formato.
      if (words(before) !== words(done)) continue;
      compared += 1;
      if (letters(before) !== letters(done)) assert.ok(notes, `formato: ${JSON.stringify([before, done])}`);
      if (shown(before) === shown(done)) assert.ok(notes || !change.removed.trim() && !change.inserted.trim(), `signos: ${JSON.stringify([before, done])}`);
    }
  }
  assert.ok(compared > 300, String(compared));
});
