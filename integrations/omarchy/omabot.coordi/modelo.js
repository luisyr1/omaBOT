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

/** Se ven como un espacio y no lo son. */
var RELLENOS = [0xa0, 0x1680, 0x202f, 0x205f, 0x3000, 0x034f, 0x115f, 0x1160, 0x17b4, 0x17b5, 0x180e, 0x3164, 0xffa0];

/** ¿Es un carácter que no se ve o que cambia el sentido de lo que se lee? */
function escondido(c, antes, despues) {
  if (c === 0x0a || c === 0x09) return false;
  // El unido y el selector de los emojis son suyos.
  if (c === 0x200d) return !(antes >= 0x2190 && despues >= 0x2190);
  if (c === 0xfe0e || c === 0xfe0f) return !(antes >= 0x2190 || antes === 0xa9 || antes === 0xae || antes === 0x23 || antes === 0x2a || (antes >= 0x30 && antes <= 0x39));
  return c < 0x20 || (c >= 0x7f && c <= 0x9f) || c === 0xad || c === 0x061c || (c >= 0x2000 && c <= 0x200f)
    || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2060 && c <= 0x206f) || (c >= 0xfe00 && c <= 0xfe0d) || c === 0xfeff
    || (c >= 0xfff9 && c <= 0xfffb) || (c >= 0xd800 && c <= 0xdfff) || c >= 0xe0000 || RELLENOS.indexOf(c) >= 0;
}

/**
 * Lo que hay que leer antes de decidir: entero, con sus saltos de línea y lo escondido a la vista,
 * marcado como lo marca el daemon (⟦U+202E⟧). `oculto`: había algo que marcar; `corto`: no cabía.
 */
function aLaVista(texto, tope) {
  if (typeof texto !== "string") return { texto: "", oculto: false, corto: true };
  var corto = texto.length > tope * 2;
  var letras = Array.from(texto.slice(0, tope * 2));
  if (letras.length > tope) { corto = true; letras = letras.slice(0, tope); }
  var codigos = letras.map(function (l) { return l.codePointAt(0); });
  var oculto = false;
  var visto = letras.map(function (l, i) {
    if (l === "\t") return "    ";
    if (!escondido(codigos[i], codigos[i - 1] || 0, codigos[i + 1] || 0)) return l;
    oculto = true;
    return "\u27e6U+" + ("000" + codigos[i].toString(16).toUpperCase()).replace(/^0+(?=.{4})/, "") + "\u27e7";
  }).join("");
  return { texto: visto, oculto: oculto, corto: corto };
}

/** Letras que se escriben de derecha a izquierda: reordenan lo que se lee. */
var AL_REVES = /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefe]|\ud802[\udc00-\udfff]|\ud803[\udc00-\udfff]|\ud83a[\udc00-\udfff]|\ud83b[\udc00-\udfff]/;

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
  return { conectado: false, aspecto: COORDI, sinEsperar: false, incompatible: false, nombre: "", postura: "apagada", mensaje: "", recientes: [], total: 0, pendientes: [], decide: false, tarjetas: [], activos: [] };
}

function pendientes(grupo, tipo, nombres) {
  var items = grupo && Array.isArray(grupo.items) ? grupo.items.slice(0, MAX_BOTS) : [];
  return items.filter(function (i) { return i && typeof i === "object"; }).map(function (i) {
    return { tipo: tipo, nombre: nombres[String(i.bot_id)] || "" };
  });
}

var MAX_TARJETAS = 50;
/** Los topes de la CLI, con aire: lo que los pase no es suyo. */
var MAX_ACCION = 1300;
var MAX_DETALLE = 320;
var RIESGOS = ["low", "medium", "high"];
var EFECTOS = ["read", "execute", "internet", "project", "outside"];
var ID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

/**
 * Una tarjeta de `omabot watch --json --detalle`. Qué se puede hacer (`puede`) lo dice el daemon;
 * aquí solo se quita: «abrir» si no se entiende, y nada de permitir lo que no se ve entero.
 */
function tarjeta(c, nombres) {
  if (!c || typeof c !== "object" || !ID.test(c.id) || !/^[0-9a-f]{64}$/.test(c.view)) return null;
  var permiso = c.kind === "approval";
  var accion = aLaVista(c.action, MAX_ACCION);
  var dudas = accion.oculto || accion.corto || AL_REVES.test(accion.texto) || accion.texto.trim() === "" || c.clipped !== false;
  var detalle = function (v) {
    if (v === undefined || v === null) return "";
    var t = aLaVista(v, MAX_DETALLE);
    if (t.oculto || t.corto) dudas = true;
    return t.texto.trim();
  };
  var lista = function (v) {
    if (!Array.isArray(v)) return [];
    if (v.length > 12) dudas = true;
    return v.slice(0, 12).map(detalle);
  };
  var opciones = lista(c.options);
  var t = {
    id: c.id, huella: c.view, permiso: permiso,
    bot: typeof c.bot_id === "string" && ID.test(c.bot_id) ? c.bot_id : "",
    nombre: nombres[String(c.bot_id)] || "",
    accion: accion.texto, carpeta: detalle(c.cwd), pide: detalle(c.prompt),
    resumen: detalle(c.summary), tarea: detalle(c.task), dice: detalle(c.said), porque: detalle(c.why),
    avisos: lista(c.warnings), opciones: opciones,
    riesgo: RIESGOS.indexOf(c.risk) >= 0 ? c.risk : "",
    efecto: EFECTOS.indexOf(c.effect) >= 0 ? c.effect : "",
    caduca: typeof c.expires_at_ms === "number" ? c.expires_at_ms : 0
  };
  var puede = c.can === "decide" || c.can === "deny" ? c.can : "open";
  // Las preguntas de los bots, y lo que no esté clasificado, se deciden en omaBOT.
  if (!permiso || t.riesgo === "") puede = "open";
  if (puede === "decide" && (dudas || t.riesgo === "high")) puede = "deny";
  t.puede = puede;
  // Se reconoce, pero no se ve entera o no a las claras.
  t.incompleta = dudas;
  return t;
}

/** Lo que hay que esperar (ms) para decidir desde que algo cambia de sitio o de texto. */
var ESPERA_DECIDIR = 500;

/**
 * Una pulsación, una decisión, sobre lo que se estaba viendo. `clave` es la tarjeta, su contenido
 * y su sitio: si algo cambia, hay que dar tiempo a verlo. Sin temporizadores, con la hora.
 */
function Guardia() {
  this.clave = "";
  this.desde = Infinity;
  this.apretada = null;
}
Guardia.prototype = {
  cambia: function (clave, ahora) {
    if (clave === this.clave) return;
    this.clave = clave;
    this.desde = ahora;
  },
  /** El ratón baja sobre un botón. */
  aprieta: function (ahora) {
    this.apretada = this.pronto(ahora) ? null : this.clave;
  },
  pronto: function (ahora) { return !(ahora - this.desde >= ESPERA_DECIDIR); },
  /** ¿Vale esta pulsación? Con el ratón, tuvo que empezar sobre lo mismo. */
  vale: function (ahora, raton) {
    var misma = !raton || (this.apretada !== null && this.apretada === this.clave);
    this.apretada = null;
    return misma && !this.pronto(ahora);
  }
};

/** Los argumentos de `omabot decidir`: ni la orden ni el nombre del bot. */
function argumentos(t, que) {
  return ["decidir", t.id, "--vista", t.huella, que];
}

var RESULTADOS = ["done", "gone", "expired", "changed", "app", "offline", "unknown"];

/** Lo que contesta `omabot decidir`. Lo que no se entiende es «no se sabe». */
function desenlace(salida) {
  var r = null;
  try {
    r = JSON.parse(typeof salida === "string" ? salida.slice(0, 20000) : "");
  } catch (e) {}
  if (!r || typeof r !== "object" || RESULTADOS.indexOf(r.result) < 0) return { que: "unknown", respuesta: "" };
  return { que: r.result, respuesta: limpio(r.answer, 80) };
}

/** Los mensajes anteriores al último, que ya sale junto a la mascota. */
function recientes(lista, ultimo) {
  var v = (Array.isArray(lista) ? lista.slice(-5) : []).filter(function (m) {
    return m && typeof m === "object" && typeof m.created_at_ms === "number";
  }).map(function (m) { return { texto: limpio(m.text, MAX_MENSAJE), cuando: m.created_at_ms }; })
    .filter(function (m) { return m.texto !== ""; });
  if (v.length && v[v.length - 1].texto === ultimo) v.pop();
  return v.slice(-2);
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
  v.recientes = recientes(estado.recent_messages, v.mensaje);
  // Un `omabot` anterior no manda tarjetas: solo se puede abrir la app.
  v.decide = Array.isArray(estado.cards);
  if (v.decide) {
    v.tarjetas = estado.cards.slice(0, MAX_TARJETAS).map(function (c) { return tarjeta(c, nombres); })
      .filter(function (t) { return t !== null; });
  }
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
/** Lo que espera la barra (ms) a `omabot decidir`, que se rinde solo a los 5 s de cada intento. */
var MAX_DECIDIENDO = 12000;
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
