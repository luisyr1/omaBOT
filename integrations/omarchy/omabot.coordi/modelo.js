.pragma library

// Lo que llega de `omabot watch --json` (versión 1, ver docs/nucleo.md), convertido en lo que
// pintan la barra y el panel. Sin QML, para probarlo con Node (scripts/test_barra_omarchy.mjs).
// Los textos vienen de los bots: aquí se limpian y se recortan, y la vista los pinta planos.

var VERSION = 1;
var MAX_LINEA = 1024 * 1024;
var MAX_NOMBRE = 40;
var MAX_MENSAJE = 200;
var MAX_ENVIO = 4000;
var MAX_BOTS = 200;

/** Sin controles, saltos ni marcas invisibles o de dirección, y con tope de caracteres. */
function limpio(texto, tope) {
  if (typeof texto !== "string") return "";
  // Se corta antes de limpiar para no recorrer un texto enorme.
  var t = texto.slice(0, tope * 8)
    .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, " ")
    .replace(/[\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\ufff9-\ufffb]/g, "")
    .replace(/\s+/g, " ")
    .trim();
  var letras = Array.from(t);
  return letras.length > tope ? letras.slice(0, tope - 1).join("").trim() + "…" : t;
}

/** Los diez estados del daemon, en las posturas que se distinguen a 20 px. */
var POSTURAS = {
  idle: "reposo",
  sleeping: "reposo",
  listening: "pensando",
  thinking: "pensando",
  working: "trabajando",
  patrolling: "trabajando",
  waiting_approval: "espera",
  blocked: "fallo",
  error: "fallo",
  celebrating: "contenta"
};

/** La postura de un estado; uno que aún no conocemos se ve en reposo. */
function postura(estado) {
  return Object.prototype.hasOwnProperty.call(POSTURAS, estado) ? POSTURAS[estado] : "reposo";
}

/** El aspecto de Coordi de serie (prompts/templates/coordinator/template.toml). */
var COORDI = { forma: "nube", estilo: "solido", ojos: "pastillas", mirada: "frente", accesorio: "headset", color: "#7aa2f7" };

var FORMAS = ["circulo", "cuadrado", "pastilla", "gota", "rombo", "triangulo", "hexagono", "nube", "estrella", "flor",
  "alubia", "arco", "escudo", "octogono", "hoja", "baldosa"];
var ESTILOS = ["trazo", "solido", "mixto"];
var OJOS = ["pastillas", "puntos", "rendija", "uno", "contento"];
var MIRADAS = ["frente", "lado"];
var ACCESORIOS = ["none", "headset", "beanie", "glasses", "bow"];
/** Los colores de las mascotas: la app pinta el más cercano al guardado. */
var COLORES = ["#e9e7f2", "#c99a74", "#f7768e", "#ff9e64", "#e0af68", "#f1d86b", "#c6e36c", "#9ece6a",
  "#5fd4b6", "#7dcfff", "#7aa2f7", "#9d9cf9", "#bb9af7", "#ee80d6", "#f5a9c8", "#a4a8b8"];

function color(hex) {
  if (typeof hex !== "string" || !/^#[0-9a-f]{6}$/i.test(hex)) return COORDI.color;
  var rgb = function (h) { return [1, 3, 5].map(function (i) { return parseInt(h.substr(i, 2), 16); }); };
  var a = rgb(hex);
  var lejos = function (h) { return rgb(h).reduce(function (s, v, i) { return s + (v - a[i]) * (v - a[i]); }, 0); };
  return COLORES.reduce(function (mejor, h) { return lejos(h) < lejos(mejor) ? h : mejor; });
}

/**
 * `front_mascot`, validado. Sin él, o si no es un objeto, Coordi de serie; de un valor suelto que
 * no se conoce, el de serie de ese campo. `shape` y `style` mandan sobre `kind` y `material`.
 */
function aspecto(m) {
  if (!m || typeof m !== "object" || Array.isArray(m)) return COORDI;
  var uno = function (v, validos, defecto) { return validos.indexOf(v) >= 0 ? v : defecto; };
  return {
    forma: uno(m.shape || m.kind, FORMAS, COORDI.forma),
    estilo: uno(m.style || m.material, ESTILOS, COORDI.estilo),
    ojos: uno(m.eyes, OJOS, COORDI.ojos),
    mirada: uno(m.gaze, MIRADAS, COORDI.mirada),
    accesorio: uno(m.accessory, ACCESORIOS, "none"),
    color: color(m.color)
  };
}

function vacio() {
  return { conectado: false, aspecto: COORDI, sinEsperar: false, incompatible: false, nombre: "", postura: "apagada", mensaje: "", total: 0, pendientes: [], activos: [] };
}

function pendientes(grupo, tipo, nombres) {
  var items = grupo && Array.isArray(grupo.items) ? grupo.items.slice(0, MAX_BOTS) : [];
  return items.filter(function (i) { return i && typeof i === "object"; }).map(function (i) {
    return { tipo: tipo, nombre: nombres[String(i.bot_id)] || "" };
  });
}

function cuenta(grupo) {
  var n = grupo ? Number(grupo.count) : 0;
  return isFinite(n) && n > 0 ? Math.min(9999, Math.floor(n)) : 0;
}

/** Una línea del flujo. `null` si no se entiende: se conserva lo que hubiera. */
function leer(linea) {
  if (typeof linea !== "string" || linea.length > MAX_LINEA) return null;
  var marco;
  try {
    marco = JSON.parse(linea);
  } catch (e) {
    return null;
  }
  if (!marco || typeof marco !== "object" || Array.isArray(marco)) return null;
  var v = vacio();
  if (marco.version !== VERSION) {
    v.incompatible = true;
    return v;
  }
  var estado = marco.state;
  if (marco.connected !== true || !estado || typeof estado !== "object") return v;

  v.conectado = true;
  v.postura = "reposo";
  // Sin prototipo: un id como «__proto__» no toca nada.
  var nombres = Object.create(null);
  var bots = Array.isArray(estado.bots) ? estado.bots.slice(0, MAX_BOTS) : [];
  bots.forEach(function (b) {
    if (!b || typeof b !== "object") return;
    var nombre = limpio(b.name, MAX_NOMBRE);
    var suya = postura(b.state);
    nombres[String(b.id)] = nombre;
    if (b.id === estado.front_bot_id) {
      v.nombre = nombre;
      v.postura = suya;
    }
    if (suya === "pensando" || suya === "trabajando") v.activos.push({ nombre: nombre, postura: suya });
  });
  v.aspecto = aspecto(estado.front_mascot);
  // Ese campo llegó a la vez que `omabot say --sin-esperar`.
  v.sinEsperar = "front_mascot" in estado;
  v.mensaje = limpio(estado.last_message, MAX_MENSAJE);
  v.pendientes = pendientes(estado.approvals, "aprobacion", nombres).concat(pendientes(estado.questions, "pregunta", nombres));
  v.total = cuenta(estado.approvals) + cuenta(estado.questions);
  // Algo te espera, sea de quien sea: lo dice el principal, que es quien está en la barra.
  if (v.total > 0) v.postura = "espera";
  return v;
}

/**
 * Milisegundos hasta volver a lanzar `omabot` tras `fallos` seguidos. Con el daemon parado no se
 * llega aquí: `omabot watch` sigue vivo y reintenta por su cuenta. Sin instalar (127), más calma.
 */
function espera(fallos, codigo) {
  var tope = codigo === 127 ? 300000 : 60000;
  return Math.min(tope, 1000 * Math.pow(2, Math.min(Math.max(0, fallos - 1), 20)));
}

/** Vivo menos de esto (ms), `omabot watch` cuenta como otro fallo seguido aunque diera un estado. */
var ASENTADO = 30000;

/** Fallos seguidos tras acabar `omabot watch`, que ha durado `vivo` ms. */
function fallosTras(fallos, vivo) {
  return vivo >= ASENTADO ? 1 : fallos + 1;
}

/** Lo que espera la barra (ms) a `omabot say --sin-esperar`, que ya se rinde solo a los 5 s. */
var MAX_ENVIANDO = 8000;
/** Envíos a la vez. */
var MAX_ENVIOS = 4;

/**
 * En qué ha quedado un envío, por el código con que sale `omabot say`:
 * "entregado"; "rechazado", no salió y se puede repetir; "incierto", no se sabe si ha llegado;
 * o "fallido", llegó y Coordi no pudo contestar. Un `omabot` anterior a --sin-esperar no acaba
 * hasta que Coordi contesta: solo el tiempo (ms) distingue el rechazo del fallo.
 */
function resultado(codigo, sinEsperar, tardado) {
  if (codigo === 0) return "entregado";
  if (codigo === 75) return "incierto";
  if (sinEsperar) return "rechazado";
  return tardado < 1500 ? "rechazado" : "fallido";
}

/** `texto` con el nombre del bot en su `%1`, sea cual sea ese nombre. */
function conNombre(texto, nombre) {
  return texto.split("%1").join(nombre);
}

/**
 * Hacia dónde queda `punto` desde `origen` (los dos, [x, y] en píxeles de la pantalla), con la
 * barra en `borde`: [x, y] de -1 a 1. Lejos de la barra siempre es 1; a lo largo, según lo que se
 * aparte. A saltos: menos de eso no se vería.
 */
function direccion(borde, origen, punto) {
  var lado = function (d) { return Math.max(-1, Math.min(1, Math.round(d / 160 * 8) / 8)); };
  var x = lado(punto[0] - origen[0]), y = lado(punto[1] - origen[1]);
  if (borde === "left") return [1, y];
  if (borde === "right") return [-1, y];
  return [x, borde === "bottom" ? -1 : 1];
}

/** El número de la barra. */
function contador(total) {
  return total > 99 ? "99+" : String(total);
}

/** ¿Se puede enviar? Devuelve el texto tal cual, sin espacios alrededor, o "". */
function paraEnviar(texto) {
  return typeof texto === "string" ? texto.trim().slice(0, MAX_ENVIO) : "";
}
