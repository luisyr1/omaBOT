// Complemento de la barra de Omarchy (#90). Con Node basta: el modelo y el dibujo son
// JavaScript puro. La reconexión del servicio se prueba además con Quickshell, sin pantalla,
// donde esté instalado.
//
// Uso: node --test scripts/test_barra_omarchy.mjs
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const raiz = fileURLToPath(new URL('../integrations/omarchy/omabot.coordi/', import.meta.url));
const lee = (f) => readFileSync(join(raiz, f), 'utf8');

/** Una biblioteca de QML, sin sus directivas y con lo que importe ya cargado. */
function biblioteca(fichero, importa = {}) {
  const ctx = vm.createContext({ ...importa });
  vm.runInContext(lee(fichero).replace(/^\.(pragma|import) .*$/gm, ''), ctx);
  return ctx;
}
const Modelo = biblioteca('modelo.js');
const Formas = biblioteca('formas.js');
const Dibujo = biblioteca('mascota.js', { Formas });
const COORDI = Dibujo.figura(Modelo.COORDI, 28, 21);
/** Fuera del contexto de vm, para que deepEqual no compare prototipos ajenos. */
const plano = (v) => JSON.parse(JSON.stringify(v));

const marco = (estado = {}) =>
  JSON.stringify({
    version: 1,
    connected: true,
    state: {
      bots: [
        { id: 'a', name: 'Coordi', state: 'idle' },
        { id: 'b', name: 'Lince', state: 'working' },
      ],
      questions: { count: 0, items: [] },
      approvals: { count: 0, items: [] },
      front_bot_id: 'a',
      last_message: 'Hola',
      ...estado,
    },
  });

test('lee el estado, quién trabaja y lo que espera', () => {
  const v = plano(Modelo.leer(marco()));
  assert.equal(v.conectado, true);
  assert.equal(v.postura, 'reposo');
  assert.equal(v.nombre, 'Coordi');
  assert.deepEqual(v.activos, [{ nombre: 'Lince', postura: 'trabajando' }]);

  const espera = plano(
    Modelo.leer(marco({
      approvals: { count: 2, items: [{ id: '1', bot_id: 'b', title: 'x' }, { id: '2', bot_id: null, title: 'x' }] },
      questions: { count: 1, items: [{ id: '3', bot_id: 'a', title: 'x' }] },
    })),
  );
  assert.equal(espera.total, 3);
  assert.equal(espera.postura, 'espera');
  assert.deepEqual(espera.pendientes, [
    { tipo: 'aprobacion', nombre: 'Lince' },
    { tipo: 'aprobacion', nombre: '' },
    { tipo: 'pregunta', nombre: 'Coordi' },
  ]);
});

test('cada estado del daemon tiene su postura, y uno futuro se ve en reposo', () => {
  const rust = readFileSync(new URL('../crates/omabot-proto/src/lib.rs', import.meta.url), 'utf8');
  const cuerpo = rust.match(/pub enum BotState \{([^}]*)\}/)[1];
  const estados = [...cuerpo.matchAll(/^\s*([A-Z]\w+),/gm)].map((m) => m[1].replace(/\B[A-Z]/g, '_$&').toLowerCase());
  assert.ok(estados.length >= 10);
  for (const e of estados) assert.ok(Object.hasOwn(Modelo.POSTURAS, e), e);
  assert.equal(Modelo.postura('futuro'), 'reposo');
  assert.equal(Modelo.postura('constructor'), 'reposo');
  for (const p of Object.values(Modelo.POSTURAS)) assert.ok(Dibujo.POSTURAS[p], p);
});

test('sin daemon, con otra versión o con basura no se rompe', () => {
  assert.equal(Modelo.leer('{"version":1,"connected":false,"state":null}').postura, 'apagada');
  const otra = Modelo.leer('{"version":2,"connected":true,"state":{}}');
  assert.equal(otra.conectado, false);
  assert.equal(otra.incompatible, true);
  for (const mala of ['', 'null', '[]', '3', '{"version":1', 'x'.repeat(2 * 1024 * 1024), undefined]) {
    assert.equal(Modelo.leer(mala), null);
  }
  for (const raro of [
    { bots: 'no' }, { bots: [null, 3, {}] }, { approvals: null }, { questions: { count: 'x', items: {} } },
    { approvals: { count: -4 } }, { last_message: { a: 1 } }, { front_bot_id: '__proto__' },
  ]) {
    const v = Modelo.leer(marco(raro));
    assert.equal(v.conectado, true);
    assert.equal(v.total, 0);
  }
});

test('los textos hostiles quedan en una línea, sin marcas ocultas y con tope', () => {
  const rlo = String.fromCodePoint(0x202e);
  const cero = String.fromCodePoint(0x200b);
  const v = Modelo.leer(
    marco({
      bots: [{ id: 'a', name: `<b>Mal</b>${rlo}${cero}\n\u0007${'M'.repeat(5000)}`, state: 'idle' }],
      last_message: `<img src="http://x.invalid/a">\r\n${rlo}$(id) ${'😀'.repeat(5000)}`,
    }),
  );
  for (const [texto, tope] of [[v.nombre, Modelo.MAX_NOMBRE], [v.mensaje, Modelo.MAX_MENSAJE]]) {
    assert.ok(Array.from(texto).length <= tope);
    assert.doesNotMatch(texto, /[\p{Cc}\p{Cf}\p{Cs}]/u);
    assert.ok(texto.endsWith('…'));
  }
  // El marcado no se borra: se enseña tal cual, y quien lo pinta es texto plano.
  assert.ok(v.nombre.startsWith('<b>Mal</b>'));
  assert.equal(Modelo.contador(100), '99+');
  assert.equal(Modelo.leer(marco({ approvals: { count: 1e300, items: [] } })).total, 9999);
});

test('la espera entre intentos crece y tiene tope', () => {
  const serie = [1, 2, 3, 4, 5, 6, 7, 8, 500].map((n) => Modelo.espera(n, 1));
  assert.deepEqual(serie, [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000, 60000]);
  assert.equal(Modelo.espera(50, 127), 300000);
  // Dar un estado no basta para empezar de cero: hay que aguantar vivo.
  assert.equal(Modelo.fallosTras(4, 200), 5);
  assert.equal(Modelo.fallosTras(4, Modelo.ASENTADO), 1);
});

test('el código de `omabot say` dice en qué ha quedado el mensaje', () => {
  const rust = readFileSync(new URL('../crates/omabot-cli/src/main.rs', import.meta.url), 'utf8');
  const incierto = Number(rust.match(/SAY_UNCONFIRMED: u8 = (\d+)/)[1]);
  const limite = Number(rust.match(/SAY_NO_WAIT_LIMIT: Duration = Duration::from_secs\((\d+)\)/)[1]);
  assert.equal(Modelo.resultado(0, true, 0), 'entregado');
  assert.equal(Modelo.resultado(incierto, true, 0), 'incierto');
  assert.equal(Modelo.resultado(1, true, 9000), 'rechazado');
  assert.equal(Modelo.resultado(1, false, 100), 'rechazado');
  assert.equal(Modelo.resultado(1, false, 9000), 'fallido');
  // El panel espera a que se rinda la CLI, que sabe más.
  assert.ok(Modelo.MAX_ENVIANDO > limite * 1000);
});

// ── Decidir ──

const uuid = (n) => `018f0000-0000-7000-8000-${String(n).padStart(12, '0')}`;
const LINCE = uuid(2);
/** Una tarjeta como las de `omabot watch --json --detalle`. */
const carta = (n, mas = {}) => ({
  id: uuid(100 + n), bot_id: LINCE, kind: 'approval', can: 'decide', action: `ls docs/${n}`, clipped: false,
  summary: 'Enumera el contenido de «docs».', risk: 'low', effect: 'read', why: 'ninguna regla lo permite',
  view: String(n).padStart(64, '0'), ...mas,
});
const conCartas = (cards, mas = {}) => marco({
  bots: [{ id: uuid(1), name: 'Coordi', state: 'idle' }, { id: LINCE, name: 'Lince', state: 'working' }],
  front_bot_id: uuid(1), front_mascot: null,
  approvals: { count: cards.filter((c) => c.kind === 'approval').length, items: [] },
  questions: { count: cards.filter((c) => c.kind !== 'approval').length, items: [] },
  cards, recent_messages: [], ...mas,
});
const una = (mas) => plano(Modelo.leer(conCartas([carta(1, mas)])).tarjetas[0]);

test('qué se puede decidir lo dice el daemon, y aquí solo se puede quitar', () => {
  assert.equal(una().puede, 'decide');
  assert.equal(una({ risk: 'medium' }).puede, 'decide');
  assert.equal(una({ can: 'deny' }).puede, 'deny');
  for (const mas of [
    { can: 'open' }, { can: 'siempre' }, { can: undefined }, { risk: undefined }, { risk: 'enorme' },
    { kind: 'merge' }, { can: true },
  ]) assert.equal(una(mas).puede, 'open', JSON.stringify(mas));
  // Riesgo alto: denegar no es peligroso; permitirlo, nunca, aunque el daemon dijera que sí.
  assert.equal(una({ risk: 'high' }).puede, 'deny');
  assert.equal(una({ risk: 'high', can: 'open' }).puede, 'open');
  // Recortada, vacía, con algo escondido o sin decir si está entera: como mucho, denegar.
  for (const mas of [
    { clipped: true }, { clipped: undefined }, { action: '' }, { action: ' \n' }, { action: 7 }, { action: 'x'.repeat(1301) },
    { action: `rm ${String.fromCodePoint(0x202e)}txt` }, { why: `a${String.fromCodePoint(0x200b)}` }, { warnings: ['y'.repeat(400)] },
    { action: 'ls \u05d0\u05d1' }, { action: 'ls\u00a0docs' }, { warnings: Array(13).fill('a') },
  ]) assert.deepEqual([una(mas).puede, una(mas).incompleta], ['deny', true], JSON.stringify(mas));
  // Las preguntas de los bots se leen aquí y se contestan en la app, diga lo que diga el campo.
  for (const can of ['decide', 'deny', 'open'])
    for (const risk of [undefined, 'low']) assert.equal(una({ kind: 'question', can, risk, options: ['Permitir'] }).puede, 'open');
  // Sin un id y una huella como es debido no hay tarjeta.
  for (const mas of [{ id: '--siempre' }, { view: 'x' }, { id: undefined }]) assert.equal(Modelo.leer(conCartas([carta(1, mas)])).tarjetas.length, 0);
  assert.equal(una({ bot_id: '../x' }).bot, '');
});

test('la acción sale entera, con sus líneas, y lo escondido a la vista', () => {
  const ve = (t) => plano(Modelo.aLaVista(t, 100));
  assert.deepEqual(ve('a\n\tb <b>c</b> && $(id)'), { texto: 'a\n    b <b>c</b> && $(id)', oculto: false, corto: false });
  for (const c of [0x202e, 0x2066, 0x200b, 0x200d, 0xfeff, 0xad, 0x0d, 0x1b, 0x2028, 0x3164, 0xa0, 0x3000, 0xe0041, 0xfe0f]) {
    const v = ve(`a${String.fromCodePoint(c)}b`);
    assert.deepEqual([v.texto, v.oculto], [`a⟦U+${c.toString(16).toUpperCase().padStart(4, '0')}⟧b`, true]);
  }
  for (const bueno of ['❤️ ñ', '👩‍💻', '1️⃣']) assert.equal(ve(bueno).oculto, false, bueno);
  assert.equal(ve('😀'.repeat(100)).corto, false);
  assert.equal(ve('😀'.repeat(101)).corto, true);
});

test('una pulsación vale si lo que se veía lleva medio segundo quieto', () => {
  const g = new Modelo.Guardia();
  assert.equal(g.vale(1e6, false), false);
  g.cambia('a', 1000);
  assert.equal(g.vale(1499, false), false);
  assert.equal(g.vale(1500, false), true);
  // Con el ratón, tiene que haber empezado sobre lo mismo y cuando ya valía.
  g.aprieta(1400);
  assert.equal(g.vale(1600, true), false);
  g.aprieta(1700);
  g.cambia('b', 1750);
  assert.equal(g.vale(9000, true), false);
  g.aprieta(9000);
  assert.equal(g.vale(9050, true), true);
  assert.equal(g.vale(9060, true), false, 'una pulsación no vale dos veces');
  g.cambia('b', 9100);
  assert.equal(g.vale(9101, false), true, 'lo mismo no es un cambio');
});

test('con un omabot anterior no hay tarjetas, y una respuesta rara es «no se sabe»', () => {
  const v = Modelo.leer(marco({ approvals: { count: 1, items: [{ id: '1', bot_id: 'b' }] } }));
  assert.deepEqual(plano([v.decide, v.tarjetas, v.total, v.recientes]), [false, [], 1, []]);
  assert.equal(Modelo.leer(conCartas([])).decide, true);
  for (const s of ['', 'hola', 'null', '[]', '{"result":"otra"}', undefined]) assert.equal(Modelo.desenlace(s).que, 'unknown');
  assert.deepEqual(plano(Modelo.desenlace('{"result":"gone","answer":"Denegar\\u202e"}')), { que: 'gone', respuesta: 'Denegar' });
});

test('los últimos mensajes van sin repetir el que ya se ve, planos y con tope', () => {
  const m = (text, created_at_ms = 1) => ({ text, created_at_ms });
  const de = (recent_messages) => plano(Modelo.leer(marco({ last_message: 'fin', recent_messages })).recientes).map((r) => r.texto);
  assert.deepEqual(de([m('uno'), m('dos\ntres'), m('fin')]), ['uno', 'dos tres']);
  assert.deepEqual(de([m('a'), m('b'), m('c')]), ['b', 'c']);
  assert.deepEqual(de([null, 3, m('  '), { text: 'sin fecha' }, m('x'.repeat(900))]), [`${'x'.repeat(199)}…`]);
  assert.deepEqual(de('no'), []);
});

// ── Movimiento ──

/** Avanza a 30 fps hasta que se asienta. Devuelve los segundos. */
function asienta(c, tope = 5) {
  let t = 0;
  while (t < tope) {
    c.paso(1 / 30);
    t += 1 / 30;
    if (c.quieta()) return t;
  }
  return Infinity;
}

test('todas las posturas se asientan y dejan parar el reloj', () => {
  for (const p of Object.keys(Dibujo.POSTURAS)) {
    const c = new Dibujo.Cuerpo(p === 'reposo' ? 'espera' : 'reposo');
    assert.equal(c.pon(p), true);
    assert.ok(asienta(c) < 2, `${p} no se asienta`);
  }
});

test('en reposo, con un fallo, contenta o apagada no queda nada pendiente', () => {
  for (const p of ['reposo', 'fallo', 'contenta', 'apagada', 'atenta']) assert.equal(new Dibujo.Cuerpo(p).pausa(), -1, p);
});

test('pensando y trabajando descansan entre golpes; «te espera» avisa tres veces y calla', () => {
  for (const p of ['pensando', 'trabajando']) {
    const c = new Dibujo.Cuerpo(p);
    for (let i = 0; i < 12; i++) {
      c.late();
      assert.ok(asienta(c) < 1.6, p);
      assert.ok(c.pausa() > 1);
    }
  }
  const c = new Dibujo.Cuerpo('espera');
  let avisos = 0;
  while (c.pausa() > 0) {
    c.late();
    asienta(c);
    avisos++;
  }
  assert.equal(avisos, 3);
});

test('al resolver algo suspira, vuelve a su postura y no deja nada en marcha', () => {
  for (const p of ['espera', 'reposo', 'trabajando']) {
    const c = new Dibujo.Cuerpo(p);
    asienta(c);
    const pausa = c.pausa();
    c.alivia();
    let arco = 0;
    for (let i = 0; i < 20; i++) { c.paso(1 / 30); arco = Math.max(arco, c.pose.joy); }
    assert.ok(arco > 0.8, p);
    assert.ok(asienta(c) < 2, p);
    assert.ok(Math.abs(c.pose.joy) < 0.05, p);
    assert.equal(c.pausa(), pausa);
  }
  const c = new Dibujo.Cuerpo('apagada');
  c.alivia();
  assert.equal(c.quieta(), true);
});

test('al abrir el panel lo mira, se asienta, sigue lo que se escribe y al cerrar vuelve', () => {
  for (const p of ['reposo', 'pensando', 'trabajando'])
    for (const foco of [[0, 1], [0.5, -1], [1, 0], [-1, 0.25]]) {
      const c = new Dibujo.Cuerpo(p);
      assert.equal(c.atiende(foco), true);
      c.paso(1 / 30);
      c.paso(1 / 30);
      assert.ok(c.pose.blink > 0.5, 'no parpadea');
      let lejos = 0;
      const mira = () => c.pose.ex * foco[0] + c.pose.ey * foco[1];
      for (let i = 0; i < 12; i++) { c.paso(1 / 30); lejos = Math.max(lejos, mira()); }
      assert.ok(asienta(c) < 1.6, p);
      assert.ok(lejos > mira() + 0.5, 'la mirada no se asienta');
      assert.ok(Math.sign(Math.round(c.pose.ex)) === Math.sign(foco[0]) && Math.sign(Math.round(c.pose.ey)) === Math.sign(foco[1]), `${p} ${foco}`);
      assert.equal(c.pausa(), -1, 'atenta no deja ningún temporizador');
      // Escribir solo mueve los ojos, y repetir el mismo sitio no despierta a nadie.
      const antes = c.parpadeo;
      assert.equal(c.atiende([...foco]), false);
      assert.equal(c.atiende([0.25, foco[1]]), true);
      assert.equal(c.parpadeo, antes);
      asienta(c);
      assert.equal(c.atiende(null), true);
      asienta(c);
      const vuelta = new Dibujo.Cuerpo(p);
      vuelta.pon(p);
      asienta(vuelta);
      if (p === 'reposo') assert.ok(Math.abs(c.pose.ex) < 0.2 && Math.abs(c.pose.ey) < 0.2);
      assert.equal(c.pausa(), vuelta.pausa());
    }
});

test('mirar el panel no tapa un aviso, un fallo, una alegría ni que omaBOT esté parado', () => {
  for (const p of ['espera', 'fallo', 'contenta', 'apagada']) {
    const c = new Dibujo.Cuerpo(p);
    const pausa = c.pausa();
    c.atiende([0, 1]);
    assert.ok(asienta(c) < 1.6, p);
    const suya = Dibujo.reposo(p);
    for (const canal of ['round', 'brow', 'browTilt', 'tilt', 'joy', 'shut', 'roll', 'stretch', 'perk'])
      assert.ok(Math.abs(c.pose[canal] - suya[canal]) < 0.16, `${p} ${canal}`);
    assert.equal(c.pausa(), pausa, p);
    if (p === 'apagada') assert.ok(Math.abs(c.pose.ey - suya.ey) < 0.16);
  }
  // Un aviso que llega con el panel abierto se ve.
  const c = new Dibujo.Cuerpo('reposo');
  c.atiende([0, 1]);
  asienta(c);
  c.pon('espera');
  asienta(c);
  assert.ok(c.pose.round > 0.95 && c.pausa() > 0);
});

test('la dirección depende de dónde esté la barra y de lo que se escribe', () => {
  const de = (...a) => plano(Modelo.direccion(...a));
  assert.deepEqual(de('top', [900, 13], [900, 200]), [0, 1]);
  assert.deepEqual(de('top', [1500, 13], [1200, 200]), [-1, 1]);
  assert.deepEqual(de('bottom', [900, 1000], [980, 800]), [0.5, -1]);
  assert.deepEqual(de('left', [13, 500], [300, 480]), [1, -0.125]);
  assert.deepEqual(de('right', [1900, 500], [1700, 900]), [-1, 1]);
});

test('los textos usan el nombre del bot, sea cual sea', () => {
  for (const nombre of ['Doña Bruma 🦊', '$& %1 $1']) {
    assert.equal(Modelo.conNombre('Escribe a %1…', nombre), `Escribe a ${nombre}…`);
    assert.equal(Modelo.leer(marco({ bots: [{ id: 'a', name: nombre, state: 'idle' }] })).nombre, nombre);
  }
  for (const f of ['i18n/es.json', 'i18n/en.json', 'manifest.json', ...readdirSync(raiz).filter((f) => f.endsWith('.qml'))])
    assert.doesNotMatch(lee(f).replace(/^\s*\/\/.*$/gm, ''), /\bCoordi\b/, f);
});

test('el dibujo no da números rotos y se lee sobre cualquier fondo', () => {
  for (const p of Object.keys(Dibujo.POSTURAS)) {
    const c = new Dibujo.Cuerpo('reposo');
    c.pon(p);
    for (let i = 0; i < 60; i++) {
      c.paso(1 / 30);
      const cara = Dibujo.cara(COORDI, c.pose);
      assert.doesNotMatch(cara.ojos + cara.cejas + Dibujo.matriz(COORDI, c.pose), /NaN|Infinity|undefined/);
    }
  }
  for (const color of ['#7aa2f7', '#f5a9c8', '#000000', '#ffffff', 'javascript:x'])
    for (const fondo of ['#1a1b26', '#000000', '#eff1f5', '#ffffff', '#6a6a6a']) {
      const cuerpo = Dibujo.sobreFondo(color, fondo);
      assert.ok(Dibujo.contraste(cuerpo, fondo) >= 3, `${color} sobre ${fondo}`);
    }
});

// ── Aspecto ──

test('el aspecto del bot principal se valida campo a campo', () => {
  const de = (front_mascot) => plano(Modelo.leer(marco({ front_mascot })).aspecto);
  const serie = plano(Modelo.COORDI);
  assert.deepEqual(serie, { forma: 'nube', estilo: 'solido', ojos: 'pastillas', mirada: 'frente', accesorio: 'headset', color: '#7aa2f7' });
  // Como lo manda la CLI: los nombres nuevos mandan sobre los de clientes antiguos.
  assert.deepEqual(
    de({ kind: 'pixel', material: 'gummy', shape: 'rombo', style: 'mixto', color: '#9ECE6B', accessory: 'none', eyes: 'uno', gaze: 'lado' }),
    { forma: 'rombo', estilo: 'mixto', ojos: 'uno', mirada: 'lado', accesorio: 'none', color: '#9ece6a' },
  );
  for (const nada of [undefined, null, 'nube', 7, []]) assert.deepEqual(de(nada), serie);
  const raro = de({ shape: 'constructor', style: '__proto__', eyes: 3, gaze: {}, accessory: 'corona', color: 'url(http://x.invalid)' });
  assert.deepEqual(raro, { ...serie, accesorio: 'none' });
  // Un `omabot` anterior no manda el campo, y tampoco sabe enviar sin esperar.
  assert.equal(Modelo.leer(marco()).sinEsperar, false);
  assert.equal(Modelo.leer(marco({ front_mascot: null })).sinEsperar, true);
});

test('la nube de serie es la de la plantilla del Coordinador', () => {
  const toml = readFileSync(new URL('../prompts/templates/coordinator/template.toml', import.meta.url), 'utf8');
  const de = (c) => toml.match(new RegExp(`^${c} = "(.*)"$`, 'm'))[1];
  assert.deepEqual(plano(Modelo.COORDI), {
    forma: de('mascot'), estilo: de('material'), ojos: de('eyes'), mirada: de('gaze'), accesorio: de('accessory'), color: de('color'),
  });
});

test('los catálogos son los del protocolo', () => {
  const rust = readFileSync(new URL('../crates/omabot-proto/src/lib.rs', import.meta.url), 'utf8');
  const lista = (n) => [...rust.match(new RegExp(`MASCOT_${n}: \\[&str; \\d+\\] =\\s*\\[([^\\]]*)\\]`))[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(plano(Modelo.FORMAS), lista('KINDS'));
  assert.deepEqual(plano(Modelo.ESTILOS), lista('MATERIALS'));
  assert.deepEqual(plano(Modelo.OJOS), lista('EYES'));
  assert.deepEqual(plano(Modelo.MIRADAS), lista('GAZES'));
  assert.deepEqual(plano(Modelo.ACCESORIOS), lista('ACCESSORIES'));
});

test('todas las formas, con todo lo que pueden llevar, caben y se dibujan', () => {
  for (const [ancho, alto] of [[28, 21], [23, 21], [92, 68]])
    for (const forma of Modelo.FORMAS)
      for (const accesorio of Modelo.ACCESORIOS)
        for (const ojos of Modelo.OJOS) {
          const f = Dibujo.figura({ ...Modelo.COORDI, forma, accesorio, ojos }, ancho, alto);
          const que = `${forma} ${accesorio} ${ojos}`;
          assert.ok(f.k > 0.15 && (f.x1 - f.x0) * f.k <= ancho + 0.01, que);
          assert.ok((f.suelo - f.y0) * f.k <= alto, que);
          for (const p of Object.keys(Dibujo.POSTURAS)) {
            const pose = Dibujo.reposo(p);
            const cara = Dibujo.cara(f, pose);
            const trazos = f.partes.flatMap((q) => [...q.trazos.map((t) => t.d), ...Dibujo.parte(q, pose)]);
            assert.doesNotMatch(cara.ojos + cara.cejas + Dibujo.matriz(f, pose) + trazos, /NaN|Infinity|undefined/, que);
          }
        }
});

test('en la barra se ven los cascos y el gorro; gafas, pajarita y rasgo de serie, solo en el panel', () => {
  const partes = (accesorio, alto) => Dibujo.figura({ ...Modelo.COORDI, accesorio }, alto * 1.35, alto).partes.length;
  assert.deepEqual(plano(Modelo.ACCESORIOS.map((a) => partes(a, 21) > 0)), [false, true, true, false, false]);
  assert.ok(Modelo.ACCESORIOS.every((a) => partes(a, 68) > 0));
});

// La app puede ir por detrás: el diseño nuevo de las mascotas trae `foot` en cada forma.
const app = new URL('../apps/desktop/src/lib/', import.meta.url);
const alDia = /foot:/.test(readFileSync(new URL('mascotArt.ts', app), 'utf8'));

test('las formas y los rasgos son los de la app', { skip: !alDia && 'la app aún no tiene el diseño nuevo' }, async () => {
  const arte = await import(new URL('mascotArt.ts', app));
  const rasgos = await import(new URL('mascotTraits.ts', app));
  const paleta = await import(new URL('mascotPalette.ts', app));
  assert.deepEqual(plano(Modelo.COLORES), paleta.MASCOT_COLORS.map((c) => c.hex));
  for (const [forma, s] of Object.entries(arte.SHAPES)) {
    const f = Formas.FORMAS[forma];
    assert.deepEqual(plano([f.d, f.ojo, f.sep, f.suelo, f.alto]), [s.d, s.eye, s.gap, s.foot, [...s.top]], forma);
    for (const accesorio of Modelo.ACCESORIOS)
      for (const sep of [0, s.gap]) {
        const nombre = Formas.PUESTO[accesorio] || f.rasgo;
        assert.equal(nombre, rasgos.traitFor(forma, accesorio));
        assert.equal(Formas.cima(f, nombre), rasgos.traitTop(nombre, forma));
        const tonos = { body: 'cuerpo', eye: 'ojos', cut: 'corte', gear: 'prenda', pad: 'almohadilla', cloth: 'tela' };
        const suyas = rasgos.traitParts(nombre, forma, s.eye, sep).map((q) => ({
          pivote: q.pivot, junta: q.root, vaiven: q.sway, caida: q.droop, delante: q.front, cara: q.face,
          trazos: q.strokes.map((t) => ({
            d: t.d, relleno: tonos[t.fill], trazo: tonos[t.stroke], grosor: t.width, piel: t.skin, fino: t.fine,
          })),
        }));
        const llano = (partes) => partes.map((q) => ({
          pivote: q.pivote, junta: q.junta, vaiven: q.vaiven, caida: q.caida, delante: q.delante, cara: q.cara,
          trazos: q.trazos.map((t) => ({ d: t.d, relleno: t.relleno, trazo: t.trazo, grosor: t.grosor, piel: t.piel, fino: t.fino })),
        }));
        assert.deepEqual(plano(llano([...Formas.rasgo(nombre, forma, s.eye, sep)])), plano(suyas), `${forma} ${nombre}`);
      }
  }
});

// ── Seguridad e idiomas ──

const qml = readdirSync(raiz).filter((f) => f.endsWith('.qml'));

test('sin shell, sin red, sin rutas personales y con todo el texto plano', () => {
  for (const f of qml) {
    const s = lee(f);
    assert.doesNotMatch(s, /https?:|XMLHttpRequest|WebSocket|\/home\/|bash|"sh"|bar\.run|execArgv|openUrlExternally/, f);
    assert.doesNotMatch(s, /RichText|StyledText|MarkdownText|AutoText/, f);
    // Un `Text` suelto sería AutoText: solo Texto.qml lo usa, y fija PlainText.
    if (f !== 'Texto.qml') assert.doesNotMatch(s, /(^|[^\w.])Text \{/m, f);
  }
  assert.match(lee('Texto.qml'), /textFormat: Text\.PlainText/);
  // El texto de ayuda de un campo de Qt admite HTML y no se puede cambiar: aquí no se usa.
  for (const f of qml) assert.doesNotMatch(lee(f), /placeholderText:/, f);
  // Lo que escribe la persona nunca es un argumento.
  assert.deepEqual(plano(Modelo.argumentos({ id: 'i', huella: 'h' }, 'denegar')), ['decidir', 'i', '--vista', 'h', 'denegar']);
  // Ni en el registro del shell ni en disco.
  // Mantener una tecla repite la pulsación: no puede decidir.
  assert.equal(lee('Tarjeta.qml').match(/isAutoRepeat/g).length, 1);
  for (const f of [...qml, 'modelo.js']) assert.doesNotMatch(lee(f), /console\.|FileView|setText|LocalStorage|Settings/, f);
  assert.match(lee('Service.qml'), /orden\.concat\(sinEsperar \? \["say", "--sin-esperar"\] : \["say"\]\)/);
});

test('los idiomas tienen las mismas claves, y están todas las que se usan', () => {
  const es = JSON.parse(lee('i18n/es.json'));
  const en = JSON.parse(lee('i18n/en.json'));
  assert.deepEqual(Object.keys(es), Object.keys(en));
  const fuente = qml.map(lee).join('\n');
  for (const [, clave] of fuente.matchAll(/\btn?\("([\w.]+)"[,)]/g)) assert.ok(es[clave], clave);
  for (const p of Object.values(Modelo.POSTURAS)) assert.ok(es[`estado.${p}`], p);
  for (const r of ['low', 'medium', 'high', 'sin']) assert.ok(es[`riesgo.${r}`], r);
  for (const e of Modelo.EFECTOS) assert.ok(es[`efecto.${e}`], e);
  for (const f of ['permitir', 'denegar', 'otroCon', 'gone', 'expired', 'unknown']) assert.ok(es[`fin.${f}`], f);
  for (const a of ['pronto', 'cambiada', 'changed', 'app', 'offline']) assert.ok(es[`tarjeta.aviso.${a}`], a);
  for (const a of ['enviando', 'enviado', 'lleno', 'rechazado', 'incierto', 'fallido']) assert.ok(es[`aviso.${a}`], a);
});

test('el manifiesto apunta a ficheros que existen', () => {
  const m = JSON.parse(lee('manifest.json'));
  assert.equal(m.schemaVersion, 1);
  assert.equal(m.id, 'omabot.coordi');
  for (const f of Object.values(m.entryPoints)) assert.ok(qml.includes(f), f);
});

// ── El servicio de verdad, con un `omabot` de mentira ──

const hayQuickshell = spawnSync('quickshell', ['--version']).status === 0;

const conQuickshell = { skip: !hayQuickshell && 'sin Quickshell', timeout: 40000 };

/**
 * Service.qml con un `omabot` de mentira: `ordenes` son los casos de su `case "$1"` y `cuerpo`, lo
 * que se añade al servicio. `mira` recibe la salida y la carpeta (el HOME del `omabot`).
 */
async function conServicio(ordenes, cuerpo, mira, limite = 30000) {
  const dir = mkdtempSync('/tmp/ob-barra-');
  let qs;
  try {
    mkdirSync(join(dir, 'bin'));
    mkdirSync(join(dir, 'run'), { mode: 0o700 });
    cpSync(raiz, join(dir, 'shell'), { recursive: true });
    writeFileSync(join(dir, 'bin/omabot'), `#!/bin/sh\ncase "$1" in\n${ordenes}\nesac\n`);
    chmodSync(join(dir, 'bin/omabot'), 0o755);
    writeFileSync(join(dir, 'shell/shell.qml'), `import QtQuick
import Quickshell
ShellRoot {
  Service {
    id: s
    ${cuerpo}
  }
}
`);
    qs = spawn('quickshell', ['-p', join(dir, 'shell'), '--no-color'], {
      env: { PATH: `${dir}/bin:/usr/bin:/bin`, HOME: dir, XDG_RUNTIME_DIR: join(dir, 'run'), QT_QPA_PLATFORM: 'offscreen', LANG: 'C.UTF-8' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let log = '';
    qs.stdout.on('data', (d) => (log += d));
    qs.stderr.on('data', (d) => (log += d));
    await new Promise((fin) => {
      qs.on('close', fin);
      setTimeout(() => qs.kill(), limite).unref();
    });
    await mira(log, dir);
  } finally {
    qs?.kill();
    rmSync(dir, { recursive: true, force: true });
  }
}

for (const [que, extra, args] of [
  ['un omabot actual', { front_mascot: { shape: 'hoja', style: 'mixto', color: '#9ece6a' } }, '--sin-esperar'],
  ['un omabot antiguo', {}, ''],
]) test(`con ${que}, el servicio reconecta, envía por la entrada estándar y no deja procesos`, conQuickshell, async () => {
  const hostil = `-c x $(touch "$HOME/mal") \`id\`; "ñ" 'fin'`;
  // Primera vez: un estado y se cae. Segunda: un estado y se queda.
  await conServicio(`watch)
  echo "$$" >> "$HOME/vigias"
  printf '%s\\n' '${marco(extra)}'
  [ "$(wc -l < "$HOME/vigias")" = 1 ] && exit 1
  exec sleep 60 ;;
say) shift; printf '%s:' "$*" > "$HOME/dicho"; cat >> "$HOME/dicho" ;;`, `
    property int altas: 0
    property bool antes: false
    onVistaChanged: {
      console.log("VISTA " + vista.postura)
      if (vista.conectado && !antes && ++altas === 2) console.log("ENVIA " + s.envia(${JSON.stringify(hostil)}))
      antes = vista.conectado
    }
    onEntregado: { console.log("ENTREGADO " + aspecto.forma); fin.start() }
    property Timer fin: Timer { interval: 300; onTriggered: Qt.quit() }`, async (log, dir) => {
    const pasos = [...log.matchAll(/(?:VISTA|ENVIA|ENTREGADO) \w*/g)].map((m) => m[0]);
    assert.deepEqual(pasos, ['VISTA apagada', 'VISTA reposo', 'VISTA apagada', 'VISTA reposo', 'ENVIA enviando', `ENTREGADO ${extra.front_mascot ? 'hoja' : 'nube'}`], log);
    assert.equal(readFileSync(join(dir, 'dicho'), 'utf8'), `${args}:${hostil}`);
    assert.ok(!readdirSync(dir).includes('mal'));
    // El segundo vigía muere con el shell.
    const ultimo = Number(readFileSync(join(dir, 'vigias'), 'utf8').trim().split('\n').at(-1));
    await new Promise((f) => setTimeout(f, 300));
    assert.throws(() => process.kill(ultimo, 0));
  });
});

const kit = '/usr/share/omarchy/shell';

for (const [que, tarjeta] of [
  ['un nombre o un mensaje', null],
  ['una petición', (mal) => ({ action: mal('accion'), summary: mal('resumen'), why: mal('porque'), said: mal('dice'), task: mal('tarea'), warnings: [mal('aviso')] })],
  ['una pregunta', (mal) => ({ kind: 'question', action: mal('pregunta'), options: [mal('opcion')] })],
]) test(`${que} con HTML no se interpretan ni piden nada a la red`, {
  skip: !(hayQuickshell && existsSync(join(kit, 'Ui/TextField.qml'))) && 'sin Quickshell o sin el shell de Omarchy', timeout: 40000,
}, async () => {
  const pedidas = [];
  const servidor = createServer((q, r) => { pedidas.push(q.url); r.end(); });
  await new Promise((f) => servidor.listen(0, '127.0.0.1', f));
  const dir = mkdtempSync('/tmp/ob-barra-');
  let qs;
  try {
    const mal = (que) => `<b>Ana</b><img src="http://127.0.0.1:${servidor.address().port}/${que}">`;
    for (const d of ['Commons', 'Ui', 'services']) if (existsSync(join(kit, d))) cpSync(join(kit, d), join(dir, 'shell', d), { recursive: true });
    cpSync(raiz, join(dir, 'shell/barra'), { recursive: true });
    mkdirSync(join(dir, 'run'), { mode: 0o700 });
    // `testigo` comprueba que, si algo se interpretara, la petición llegaría.
    writeFileSync(join(dir, 'shell/shell.qml'), `import QtQuick
import QtQuick.Controls as Qqc
import Quickshell
import qs.Commons
import "barra"
import "barra/modelo.js" as Modelo
ShellRoot {
  FloatingWindow {
    implicitWidth: 400
    implicitHeight: 500
    visible: true
    Translations { id: textos; directory: Qt.resolvedUrl("barra/i18n") }
    Qqc.TextField { placeholderText: ${JSON.stringify(mal('testigo'))} }
    Contenido {
      id: panel
      anchors.fill: parent
      vista: Modelo.leer(${JSON.stringify(marco({
        bots: [{ id: 'a', name: 'x', state: 'idle' }, { id: 'b', name: mal('fila'), state: 'working' }],
        approvals: { count: 1, items: [{ id: '1', bot_id: 'b' }] }, last_message: mal('mensaje'),
        cards: tarjeta ? [carta(1, { bot_id: 'b', ...tarjeta(mal) })] : undefined,
      }))})
      strings: textos
      nombre: ${JSON.stringify(mal('titulo'))}
      nombreEnFrase: ${JSON.stringify(mal('campo'))}
      aviso: "fallido"
      abierto: true
      viva: false
      aspecto: Modelo.COORDI
      fondo: "#101315"
      Component.onCompleted: console.log("CAMPO " + campo.Accessible.name)
    }
  }
  Timer { interval: 2500; running: true; onTriggered: Qt.quit() }
}
`);
    qs = spawn('quickshell', ['-p', join(dir, 'shell'), '--no-color'], {
      env: { PATH: '/usr/bin:/bin', HOME: dir, XDG_RUNTIME_DIR: join(dir, 'run'), QT_QPA_PLATFORM: 'offscreen', LANG: 'C.UTF-8' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let log = '';
    qs.stdout.on('data', (d) => (log += d));
    qs.stderr.on('data', (d) => (log += d));
    await new Promise((f) => { qs.on('close', f); setTimeout(() => qs.kill(), 20000).unref(); });
    assert.deepEqual(pedidas, ['/testigo'], log);
    assert.ok(log.includes(`CAMPO Write to ${mal('campo')}…`), log);
  } finally {
    qs?.kill();
    servidor.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

/**
 * El panel de verdad con pulsaciones de verdad (QtTest), sin pantalla, y un servicio de mentira que
 * apunta lo que se decide. `guion` es JavaScript asíncrono por pasos: [ms, código].
 */
async function conPanel(cards, guion, alto = 900) {
  const dir = mkdtempSync('/tmp/ob-barra-');
  let qs;
  try {
    for (const d of ['Commons', 'Ui', 'services']) if (existsSync(join(kit, d))) cpSync(join(kit, d), join(dir, 'shell', d), { recursive: true });
    cpSync(raiz, join(dir, 'shell/barra'), { recursive: true });
    mkdirSync(join(dir, 'run'), { mode: 0o700 });
    writeFileSync(join(dir, 'idioma'), 'es\n');
    writeFileSync(join(dir, 'shell/shell.qml'), `import QtQuick
import QtTest
import Quickshell
import qs.Commons
import "barra"
import "barra/modelo.js" as Modelo
ShellRoot {
  FloatingWindow {
    id: ventana
    implicitWidth: 340
    implicitHeight: ${alto}
    visible: true
    Translations { id: textos; directory: Qt.resolvedUrl("barra/i18n") }
    QtObject {
      id: servicio
      property string decidiendo: ""
      property bool sinInstalar: false
      signal decidido(string id, var fin)
      signal entregado()
      signal noEntregado(string que, string texto)
      function decide(t, que) { console.log("DECIDE " + [t.accion, que].join("/")); decidiendo = t.id; return true }
      function envia(texto) { return "" }
      function abre(bot) { console.log("ABRE " + bot) }
    }
    Contenido {
      id: panel
      width: 340
      height: Math.min(implicitHeight, ${alto})
      altoMaximo: ${alto}
      servicio: servicio
      strings: textos
      abierto: true
      viva: false
      aspecto: Modelo.COORDI
      fondo: "#101315"
      vista: Modelo.leer(${JSON.stringify(conCartas(cards))})
    }
    TestCase { id: qt; when: false }
  }
  function todos(i, lista) {
    if (!i.visible) return lista
    lista.push(i)
    for (var n = 0; n < i.children.length; n++) todos(i.children[n], lista)
    return lista
  }
  function boton(texto) { return todos(panel, []).filter(function(i) { return i.decisivo !== undefined && i.text === texto })[0] }
  function dice() { return todos(panel, []).filter(function(i) { return i.textFormat !== undefined && i.text }).map(function(i) { return i.text }).join(" | ") }
  function pulsa(texto) { var b = boton(texto); if (b) qt.mouseClick(b); else console.log("NO HAY " + texto) }
  function pon(linea) { panel.vista = Modelo.leer(linea) }
  function termina(id, que, respuesta) { servicio.decidiendo = ""; servicio.decidido(id, { que: que, respuesta: respuesta || "" }) }
  property var pasos: [${guion.map(([ms, js]) => `[${ms}, function() { ${js} }]`).join(', ')}]
  Timer {
    id: reloj
    interval: pasos[0][0]
    running: true
    onTriggered: {
      pasos.shift()[1]()
      if (!pasos.length) return Qt.quit()
      interval = pasos[0][0]
      start()
    }
  }
}
`);
    qs = spawn('quickshell', ['-p', join(dir, 'shell'), '--no-color'], {
      env: { PATH: '/usr/bin:/bin', HOME: dir, XDG_RUNTIME_DIR: join(dir, 'run'), QT_QPA_PLATFORM: 'offscreen', LANG: 'C.UTF-8', OMARCHY_LANGUAGE_FILE: join(dir, 'idioma') },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let log = '';
    qs.stdout.on('data', (d) => (log += d));
    qs.stderr.on('data', (d) => (log += d));
    await new Promise((f) => { qs.on('close', f); setTimeout(() => qs.kill(), 25000).unref(); });
    assert.doesNotMatch(log, /TypeError|ReferenceError|Binding loop|NO HAY/, log);
    return { log, hechos: [...log.matchAll(/(?:DECIDE|ABRE|VE) .*/g)].map((m) => m[0].trim()) };
  } finally {
    qs?.kill();
    rmSync(dir, { recursive: true, force: true });
  }
}
const linea = (cards) => JSON.stringify(conCartas(cards));
const conKit = {
  skip: !(hayQuickshell && existsSync(join(kit, 'Ui/TextField.qml')) && existsSync('/usr/lib/qt6/qml/QtTest')) && 'sin Quickshell, sin el shell de Omarchy o sin QtTest',
  timeout: 40000,
};

test('una pulsación decide una vez, sobre lo que se ve, y nada pasa solo a la siguiente', conKit, async () => {
  const { hechos, log } = await conPanel([carta(1), carta(2)], [
    // Nada más abrir, ni el ratón ni Intro.
    [150, 'pulsa("Permitir una vez"); qt.keyClick(Qt.Key_Return)'],
    [700, 'console.log("VE " + /muy seguida/.test(dice()))'],
    [10, 'pulsa("Permitir una vez"); pulsa("Permitir una vez"); pulsa("Denegar")'],
    // Se resuelve: la otra no ocupa su sitio hasta que se pide, y entonces hay que verla.
    [100, `pon(${linea([carta(2)])}); termina("${uuid(101)}", "done", "Permitir")`],
    [100, 'console.log("VE " + /Permitido a Lince, solo esta vez/.test(dice()) + !!boton("Permitir una vez")); pulsa("Queda 1: verla")'],
    [50, 'pulsa("Denegar")'],
    [700, 'pulsa("Denegar")'],
    [100, `pon(${linea([])}); termina("${uuid(102)}", "done", "Denegar")`],
    [50, 'console.log("VE " + /Denegado a Lince/.test(dice()))'],
  ]);
  assert.deepEqual(hechos, ['VE true', 'DECIDE ls docs/1/permitir', 'VE truefalse', 'DECIDE ls docs/2/denegar', 'VE true'], log);
});

test('si cambia, se mueve, caduca o la decide otro, la pulsación no cuenta', conKit, async () => {
  const otra = carta(1, { action: 'cat notas.txt', view: 'f'.repeat(64) });
  const { hechos, log } = await conPanel([carta(1)], [
    // El ratón baja sobre una y sube sobre otra.
    [900, `var b = boton("Permitir una vez"); qt.mousePress(b); pon(${linea([otra])}); qt.mouseRelease(boton("Permitir una vez"))`],
    [50, 'console.log("VE " + /Ha cambiado|muy seguida/.test(dice()) + /cat notas/.test(dice()))'],
    [700, `pon(${linea([])})`],
    [50, 'console.log("VE " + /resuelto en otro sitio/.test(dice()) + !!boton("Permitir una vez"))'],
    [50, `panel.abierto = false`],
    [50, `pon(${linea([carta(3, { expires_at_ms: 1 })])}); panel.abierto = true`],
    [900, 'pulsa("Permitir una vez")'],
    [50, 'console.log("VE " + /caducado sin que/.test(dice()))'],
    // El otro la decide mientras sale la de aquí.
    [50, `panel.abierto = false; pon(${linea([carta(4)])})`],
    [50, 'panel.abierto = true'],
    [900, 'pulsa("Denegar")'],
    [50, `pon(${linea([])}); termina("${uuid(104)}", "gone", "Permitir")`],
    [50, 'console.log("VE " + /otro sitio: «Permitir»/.test(dice()))'],
  ]);
  assert.deepEqual(hechos, ['VE truetrue', 'VE truefalse', 'VE true', 'DECIDE ls docs/4/denegar', 'VE true'], log);
});

test('perder la conexión no es resolverla, y un dato nuevo no corta la pulsación', conKit, async () => {
  const { hechos, log } = await conPanel([carta(1)], [
    [900, 'pon(\'{"version":1,"connected":false,"state":null}\')'],
    [50, 'console.log("VE " + /otro sitio/.test(dice()) + !!boton("Denegar"))'],
    [50, `pon(${linea([carta(1)])})`],
    [900, `var b = boton("Permitir una vez"); qt.mousePress(b); pon(${linea([carta(1), carta(2)])}); pon(${linea([carta(1)])}); console.log("VE " + (b === boton("Permitir una vez")))`],
    [10, 'qt.mouseRelease(boton("Permitir una vez"))'],
    [900, `qt.mousePress(boton("Permitir una vez")); pon(${linea([carta(1)])}); qt.mouseRelease(boton("Permitir una vez"))`],
  ]);
  // La primera no cuenta: al llegar otra, la tarjeta se ha movido. La segunda, sí.
  assert.deepEqual(hechos, ['VE falsefalse', 'VE true', 'DECIDE ls docs/1/permitir'], log);
});

test('lo de riesgo alto, lo recortado y lo que no cabe no se pueden permitir', conKit, async () => {
  const hay = 'console.log("VE " + ["Denegar", "Permitir una vez", "Verla en omaBOT"].map(function(t) { return +!!boton(t) }).join(""))';
  const larga = Array.from({ length: 17 }, (_, i) => `cat ${i}`).join('\n');
  const { hechos, log } = await conPanel([carta(1, { risk: 'high' })], [
    [900, hay],
    [10, 'pulsa("Denegar")'],
    [10, `termina("${uuid(101)}", "offline")`],
    [700, 'pulsa("Verla en omaBOT")'],
    ...[carta(6, { risk: undefined, can: 'open' }), carta(2, { clipped: true, can: 'deny' }), carta(3, { action: larga }), carta(4, { action: 'rm ‮txt.x' }), carta(5)].flatMap((c) => [
      [20, `panel.abierto = false; pon(${linea([c])})`], [20, 'panel.abierto = true'], [700, hay],
    ]),
    [10, 'console.log("VE " + /<b>/.test(dice()))'],
  ]);
  assert.deepEqual(hechos, ['VE 101', 'DECIDE ls docs/1/denegar', `ABRE ${LINCE}`, 'VE 001', 'VE 101', 'VE 101', 'VE 101', 'VE 110', 'VE false'], log);
});

test('una pantalla en la que no cabe entera no deja permitirla', conKit, async () => {
  const { hechos, log } = await conPanel([carta(1, { action: 'cat a\ncat b\ncat c\ncat d\ncat e\ncat f' })], [
    [900, 'console.log("VE " + !!boton("Permitir una vez") + !!boton("Denegar"))'],
  ], 260);
  assert.deepEqual(hechos, ['VE falsetrue'], log);
});

test('Tab da la vuelta entera al panel en los dos sentidos', conKit, async () => {
  const foco = 'ventana.contentItem.Window.window.activeFocusItem';
  const { hechos, log } = await conPanel([carta(1), carta(2)], [
    [900, 'panel.campo.forceActiveFocus()'],
    [10, `var v = []; for (var n = 0; n < 7; n++) { qt.keyClick(Qt.Key_Tab); v.push(${foco}.text || (panel.campo.activeFocus ? "campo" : "tarjeta")) } console.log("VE " + v.join(","))`],
    [10, `var v = []; for (var n = 0; n < 7; n++) { qt.keyClick(Qt.Key_Backtab); v.push(${foco}.text || (panel.campo.activeFocus ? "campo" : "tarjeta")) } console.log("VE " + v.join(","))`],
  ]);
  assert.deepEqual(hechos, [
    'VE Abrir omaBOT,tarjeta,‹,›,Denegar,Permitir una vez,campo',
    'VE Permitir una vez,Denegar,›,‹,tarjeta,Abrir omaBOT,campo',
  ], log);
});

test('con el teclado se decide, pero Intro nada más llegar no', conKit, async () => {
  const { hechos, log } = await conPanel([carta(1)], [
    [900, 'panel.campo.forceActiveFocus(); qt.keyClick(Qt.Key_Backtab); console.log("VE " + boton("Permitir una vez").activeFocus)'],
    [10, 'qt.keyClick(Qt.Key_Space)'],
    [50, `pon(${linea([carta(2)])}); termina("${uuid(101)}", "done", "Permitir")`],
    [20, 'qt.keyClick(Qt.Key_Return)'],
    [20, 'pulsa("Queda 1: verla")'],
    // El foco está en la tarjeta: Intro no hace nada, y en un botón, tan pronto, tampoco.
    [20, 'qt.keyClick(Qt.Key_Return); qt.keyClick(Qt.Key_Down); console.log("VE " + boton("Denegar").activeFocus); qt.keyClick(Qt.Key_Return)'],
    [700, 'qt.keyClick(Qt.Key_Return)'],
  ]);
  assert.deepEqual(hechos, ['VE true', 'DECIDE ls docs/1/permitir', 'VE true', 'DECIDE ls docs/2/denegar'], log);
});

test('una pregunta se lee entera, con sus opciones, y se contesta en omaBOT', conKit, async () => {
  const duda = { kind: 'question', risk: undefined, effect: undefined, summary: undefined, why: undefined };
  const { hechos, log } = await conPanel([carta(1, { ...duda, action: '¿Qué color?', options: ['Azul', 'Permitir una vez'] })], [
    [900, 'console.log("VE " + ["¿Qué color?", "· Azul", "· Permitir una vez", "Se contesta en omaBOT"].every(function(t) { return dice().indexOf(t) >= 0 }) + [boton("Azul"), boton("Permitir una vez"), boton("Denegar")].some(Boolean))'],
    [10, 'pulsa("Verla en omaBOT")'],
  ]);
  assert.deepEqual(hechos, ['VE truefalse', `ABRE ${LINCE}`], log);
});

test('con la tarjeta a medio desplazar no se decide: primero se enseña entera', conKit, async () => {
  const rollo = 'todos(panel, []).filter(function(i) { return i.contentY !== undefined && i.boundsBehavior !== undefined && i.contentHeight > i.height })[0]';
  const { hechos, log } = await conPanel([carta(1)], [
    [900, `${rollo}.contentY = 130`],
    [900, `console.log("VE " + (${rollo}.contentY === 130)); pulsa("Permitir una vez")`],
    [50, `console.log("VE " + /muy seguida/.test(dice()) + (${rollo}.contentY < 130))`],
    [900, 'pulsa("Permitir una vez")'],
  ], 360);
  assert.deepEqual(hechos, ['VE true', 'VE truetrue', 'DECIDE ls docs/1/permitir'], log);
});

test('un omabot que da un estado y muere cada vez se relanza con calma', conQuickshell, async () => {
  await conServicio(`watch) echo . >> "$HOME/vigias"; printf '%s\\n' '${marco()}'; exit 1 ;;`,
    'property Timer fin: Timer { interval: 9000; running: true; onTriggered: Qt.quit() }',
    (log, dir) => {
      // A los 0, 1, 3 y 7 s; antes, uno por segundo.
      const veces = readFileSync(join(dir, 'vigias'), 'utf8').trim().split('\n').length;
      assert.ok(veces >= 2 && veces <= 4, `${veces} veces\n${log}`);
    });
});

test('cada final de un envío llega con su nombre, y uno colgado no bloquea el panel', conQuickshell, async () => {
  await conServicio(`watch) printf '%s\\n' '${marco({ front_mascot: null })}'; exec sleep 60 ;;
say) read -r t; case "$t" in cuelga*) echo "$$" >> "$HOME/colgados"; exec sleep 60 ;; *) exit "$t" ;; esac ;;`, `
    property int finales: 0
    onVistaChanged: if (vista.conectado && finales === 0) {
      console.log("PONE " + ["75\\n", "1\\n", "cuelga1\\n", "cuelga2\\n", "sobra\\n"].map(function(t) { return s.envia(t) }).join(" "))
    }
    onNoEntregado: function(que, texto) {
      console.log("QUEDA " + que + " " + texto)
      if (++finales === 4) console.log("PONE " + s.envia("0") + (Qt.callLater(Qt.quit), ""))
    }`, async (log, dir) => {
    assert.match(log, /PONE enviando enviando enviando enviando lleno/, log);
    const finales = [...log.matchAll(/QUEDA (.*)/g)].map((m) => m[1].trim()).sort();
    assert.deepEqual(finales, ['incierto 75', 'incierto cuelga1', 'incierto cuelga2', 'rechazado 1'], log);
    // Vuelve a aceptar, y lo colgado no se queda atrás.
    assert.match(log, /PONE enviando$/m);
    for (const pid of readFileSync(join(dir, 'colgados'), 'utf8').trim().split('\n')) assert.throws(() => process.kill(Number(pid), 0));
  });
});

// ── De punta a punta, con un omaBOT de verdad ──

// La carpeta con `omabotd` y `omabot` compilados. Sin ella se omite: compilarlos no es cosa de esta prueba.
const binarios = process.env.OMABOT_BIN;

test('con el daemon de verdad: se ve la orden, se decide y el bot sigue', {
  skip: !(binarios && conKit.skip === false) && 'sin OMABOT_BIN, Quickshell o el shell de Omarchy', timeout: 120000,
}, async () => {
  const dir = mkdtempSync('/tmp/ob-barra-');
  const entorno = {
    PATH: `${binarios}:/usr/bin:/bin`, HOME: dir, XDG_RUNTIME_DIR: join(dir, 'run'), LANG: 'C.UTF-8',
    OMABOT_ENGINE: 'fake', OMABOT_DATA_DIR: join(dir, 'datos'), OMABOT_SOCKET: join(dir, 'd.sock'), OMABOT_WELCOME: '0', OMABOT_SECRETS: 'memory',
  };
  const omabot = (...a) => spawnSync(join(binarios, 'omabot'), a, { env: entorno, encoding: 'utf8', timeout: 20000 });
  const espera = async (que, prueba) => {
    for (let i = 0; i < 150; i++) {
      const v = prueba();
      if (v) return v;
      await new Promise((f) => setTimeout(f, 100));
    }
    assert.fail(`no llega: ${que}`);
  };
  mkdirSync(join(dir, 'run'), { mode: 0o700 });
  const daemon = spawn(join(binarios, 'omabotd'), [], { env: entorno, stdio: 'ignore' });
  let qs;
  try {
    await espera('el daemon', () => omabot('status').status === 0);
    for (const d of ['Commons', 'Ui', 'services']) if (existsSync(join(kit, d))) cpSync(join(kit, d), join(dir, 'shell', d), { recursive: true });
    cpSync(raiz, join(dir, 'shell/barra'), { recursive: true });
    writeFileSync(join(dir, 'idioma'), 'es\n');
    // Cada tarjeta se decide según su orden, con el ratón; lo que se dice, por la salida.
    writeFileSync(join(dir, 'shell/shell.qml'), `import QtQuick
import QtTest
import Quickshell
import qs.Commons
import "barra"
import "barra/modelo.js" as Modelo
ShellRoot {
  Service {
    id: servicio
    onDecidido: function(id, fin) { console.log("FIN " + fin.que + " " + fin.respuesta); siguiente.start() }
  }
  FloatingWindow {
    implicitWidth: 340
    implicitHeight: 900
    visible: true
    Translations { id: textos; directory: Qt.resolvedUrl("barra/i18n") }
    Contenido {
      id: panel
      width: 340
      height: Math.min(implicitHeight, 900)
      altoMaximo: 900
      servicio: servicio
      vista: servicio.vista
      strings: textos
      abierto: true
      viva: false
      aspecto: Modelo.COORDI
      fondo: "#101315"
    }
    TestCase { id: qt; when: false }
  }
  function todos(i, lista) {
    if (!i.visible) return lista
    lista.push(i)
    for (var n = 0; n < i.children.length; n++) todos(i.children[n], lista)
    return lista
  }
  function boton(texto) { return todos(panel, []).filter(function(i) { return i.decisivo !== undefined && i.text === texto })[0] }
  property string vista: ""
  Timer {
    id: siguiente
    interval: 700
    running: true
    onTriggered: {
      var t = servicio.vista.tarjetas[0]
      if (!t || servicio.decidiendo !== "") return start()
      var pasa = todos(panel, []).filter(function(i) { return i.decisivo === false && /^Queda/.test(i.text || "") })[0]
      if (pasa) { qt.mouseClick(pasa); return start() }
      if (t.id !== vista) { vista = t.id; console.log("TARJETA " + t.puede + " " + t.riesgo + " " + t.accion + (t.pide ? " " + t.pide : "")) }
      var b = boton(t.accion.indexOf("tarifas") >= 0 ? "Permitir una vez" : t.riesgo === "high" ? "" : "Denegar")
      if (b) qt.mouseClick(b)
      start()
    }
  }
}
`);
    qs = spawn('quickshell', ['-p', join(dir, 'shell'), '--no-color'], {
      env: { ...entorno, QT_QPA_PLATFORM: 'offscreen', OMARCHY_LANGUAGE_FILE: join(dir, 'idioma') }, stdio: ['ignore', 'pipe', 'pipe'],
    });
    let log = '';
    qs.stdout.on('data', (d) => (log += d));
    qs.stderr.on('data', (d) => (log += d));
    const pide = (que, entrada) => omabot('say', '--sin-esperar', `/permiso ${que} ${JSON.stringify(entrada)}`);
    const hechos = () => [...log.matchAll(/(?:TARJETA|FIN) .*/g)].map((m) => m[0].trim());

    assert.equal(pide('WebFetch', { url: 'https://ejemplo.org/tarifas', prompt: 'Resume las tarifas' }).status, 0);
    await espera('permitir', () => hechos().includes('FIN done Permitir'));
    await espera('que el bot siga', () => /Permiso para WebFetch/.test(omabot('buscar', '--json', 'allow').stdout));
    assert.equal(pide('Bash', { command: 'cargo check' }).status, 0);
    await espera('denegar', () => hechos().includes('FIN done Denegar'));
    assert.equal(pide('Bash', { command: 'git push origin limpieza' }).status, 0);
    await espera('la de riesgo alto', () => hechos().some((h) => h.startsWith('TARJETA deny high')));
    await new Promise((f) => setTimeout(f, 2000));

    assert.deepEqual(hechos(), [
      'TARJETA decide medium https://ejemplo.org/tarifas Resume las tarifas', 'FIN done Permitir',
      'TARJETA deny low cargo check', 'FIN done Denegar',
      'TARJETA deny high git push origin limpieza',
    ], log);
    const preguntas = omabot('questions', '--all', '--json').stdout.trim().split('\n').map((l) => JSON.parse(l));
    assert.deepEqual(preguntas.map((q) => [q.state, q.answer]), [['answered', 'Permitir'], ['answered', 'Denegar'], ['pending', undefined]]);
    // Ninguna orden queda en el registro del shell de Omarchy (salvo lo que apunta esta prueba).
    assert.doesNotMatch(log.replace(/^.*TARJETA .*$/gm, ''), /ejemplo\.org|limpieza/);
  } finally {
    qs?.kill();
    daemon.kill();
    await new Promise((f) => (daemon.exitCode !== null ? f() : daemon.on('close', f)));
    rmSync(dir, { recursive: true, force: true });
  }
});
