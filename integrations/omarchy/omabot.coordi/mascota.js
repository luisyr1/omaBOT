.pragma library

.import "formas.js" as Formas

// El cuerpo de las mascotas: sus muelles, posturas, ojos y colores, con las medidas de la app
// (mascotRig.ts, mascotDraw.ts y mascotPalette.ts de apps/desktop/src/lib) y solo lo que se
// distingue en la barra. A diferencia de la app, aquí nada se mueve porque sí: cada cambio y
// cada golpe de compás se asientan, y entonces `quieta()` deja parar el reloj.
//
// Unidades: lienzo de 100×100, segundos y grados. `y` crece hacia abajo.

var TINTA = "#16161e";
var AZUL = "#7aa2f7";

/** Fuerza (rad/s) y freno (1 = sin rebote) del muelle de cada parte. */
var MUELLES = {
  lean: [15, 0.36], stretch: [18, 0.36], y: [22, 0.8], roll: [12, 0.5],
  ex: [34, 0.85], ey: [34, 0.85], lid: [20, 0.95], tilt: [16, 0.9], squint: [18, 0.9],
  wide: [22, 0.55], round: [20, 0.8], joy: [22, 0.9], shut: [13, 1],
  brow: [18, 0.95], browY: [18, 0.5], browTilt: [18, 0.7], browOdd: [15, 0.6],
  // Lo que lleva: balanceo, ánimo (+ tieso, − caído) y gafas resbaladas.
  sway: [13, 0.35], perk: [13, 0.5], slip: [9, 0.7]
};
var CANALES = Object.keys(MUELLES);

var POSTURAS = {
  reposo: {},
  pensando: { roll: -4, ex: 3.4, ey: -4.2, lid: 0.08, brow: 1, browOdd: 1, perk: 0.2 },
  trabajando: { lean: 3, stretch: -0.035, ey: 2.6, lid: 0.32, tilt: 0.16, slip: 0.35 },
  espera: { stretch: 0.07, round: 1, brow: 1, browY: -1.5, browTilt: -0.55, perk: 1 },
  fallo: { stretch: -0.05, roll: 6, lid: 0.18, tilt: 0.3, squint: 0.3, brow: 1, browTilt: 1, perk: -1, slip: 0.8 },
  contenta: { stretch: 0.05, joy: 1, perk: 1 },
  apagada: { stretch: -0.1, shut: 1, ey: 2.2, perk: -1 },
  // Solo en el panel, mientras le escribes.
  atenta: { roll: 4, lean: 3, stretch: 0.04, wide: 0.14, ey: 3.4, brow: 1, browY: -1.5, perk: 1 }
};

var GRAVEDAD = 720;
/** Segundos entre avisos de «te espera»: cada vez más separados, y luego calla. */
var AVISOS = [4, 12, 30];

function limita(n, a, b) { return Math.max(a, Math.min(b, n)); }
function unidad(n) { return limita(n, 0, 1); }

function reposo(nombre) {
  var p = { blink: 0 };
  CANALES.forEach(function (c) { p[c] = 0; });
  return Object.assign(p, POSTURAS[nombre] || POSTURAS.reposo);
}

/** Lo que dura el alivio (s). */
var SUSPIRO = 1.1;

function Cuerpo(nombre) {
  this.nombre = POSTURAS[nombre] ? nombre : "reposo";
  this.pose = reposo(this.nombre);
  this.v = {};
  this.t = 0;
  this.desde = 0;
  this.lado = 1;
  this.golpes = 0;
  this.golpe = -9;
  this.parpadeo = -9;
  this.agachada = -1;
  this.impulso = 0;
  this.aliviada = -9;
  this.vuela = false;
  this.encima = false;
  this.pulsada = false;
  /** A dónde mira con el panel abierto, [x, y] de -1 a 1; null si está cerrado. */
  this.foco = null;
  this.mirado = -9;
  /** Lleva algo que se balancea y se ve. */
  this.conRasgo = false;
  this.planta();
}

Cuerpo.prototype = {
  /** La deja en su postura, sin movimiento. */
  planta: function () {
    var v = this.v;
    this.pose = reposo(this.nombre);
    CANALES.forEach(function (c) { v[c] = 0; });
    this.golpe = this.parpadeo = -9;
    this.agachada = -1;
    this.aliviada = -9;
    this.vuela = false;
  },

  /** Cambia de postura con el gesto que la presenta. Devuelve si ha cambiado. */
  pon: function (nombre) {
    if (!POSTURAS[nombre]) nombre = "reposo";
    if (nombre === this.nombre) return false;
    var antes = this.nombre;
    this.nombre = nombre;
    this.desde = this.t;
    this.golpes = 0;
    this.golpe = -9;
    // Un parpadeo tapa el cambio de mirada.
    if (nombre !== "apagada" && antes !== "apagada") this.parpadeo = this.t;
    if (antes === "apagada") this.v.stretch += 2.4;
    if (nombre === "espera") this.salta(9);
    else if (nombre === "contenta") this.salta(14);
    else if (nombre === "trabajando") this.v.stretch -= 1;
    else if (nombre === "fallo") {
      this.v.lean -= 210;
      this.v.stretch -= 2.2;
    }
    return true;
  },

  salta: function (altura) {
    if (this.vuela || this.agachada > this.t) return;
    this.agachada = this.t + 0.15;
    this.impulso = Math.sqrt(2 * GRAVEDAD * altura);
  },

  /** Ya está resuelto: coge aire, lo suelta con los ojos en arco y vuelve a lo suyo. */
  alivia: function () {
    if (this.nombre === "apagada") return;
    this.aliviada = this.t + SUSPIRO;
    this.v.stretch += 2.2;
  },

  raton: function (encima) {
    if (encima === this.encima) return;
    this.encima = encima;
    if (encima && this.nombre !== "apagada") this.v.stretch += 1.3;
  },

  pulsa: function (pulsada) {
    if (pulsada === this.pulsada) return;
    this.pulsada = pulsada;
    if (pulsada) this.v.stretch -= 2.6;
  },

  /**
   * El panel se abre (o se escribe en él) hacia `foco`, o se cierra (null). Al abrir y al cerrar
   * parpadea y se estira; entre medias solo mueve los ojos. Devuelve si algo ha cambiado.
   */
  atiende: function (foco) {
    foco = foco ? [limita(foco[0], -1, 1), limita(foco[1], -1, 1)] : null;
    if (String(foco) === String(this.foco)) return false;
    var gesto = !foco !== !this.foco;
    this.foco = foco;
    if (!gesto || this.nombre === "apagada") return true;
    this.mirado = this.parpadeo = this.t;
    if (this.atenta()) this.v.stretch += foco ? 1.7 : 0.7;
    return true;
  },

  /** ¿Deja lo suyo para mirar el panel? Un aviso, un fallo o una alegría no se tapan. */
  atenta: function () {
    return !!this.foco && ["reposo", "pensando", "trabajando"].indexOf(this.nombre) >= 0;
  },

  /** Segundos hasta el siguiente golpe de compás, o -1 si ya no hay más. */
  pausa: function () {
    if (this.atenta()) return -1;
    if (this.nombre === "pensando") return 3.2;
    if (this.nombre === "trabajando") return 2.6;
    if (this.nombre === "espera") return this.golpes < AVISOS.length ? AVISOS[this.golpes] : -1;
    return -1;
  },

  /** El golpe: mira hacia el otro lado, lee otra línea o da otro saltito. */
  late: function () {
    this.golpes++;
    this.golpe = this.t;
    if (this.nombre === "pensando") {
      this.lado = -this.lado;
      this.parpadeo = this.t;
    } else if (this.nombre === "trabajando") {
      this.v.stretch -= 0.62;
    } else if (this.nombre === "espera") this.salta(this.golpes % 2 ? 5 : 9);
  },

  /** A dónde quiere ir ahora cada parte. */
  destino: function () {
    var to = reposo(this.nombre);
    var u = this.t - this.golpe;
    if (this.atenta()) {
      // Primero se vuelve con los ojos muy abiertos y se pasa un poco; luego la mirada se asienta.
      var llega = this.t - this.mirado < 0.38;
      var x = this.foco[0], y = this.foco[1];
      to = reposo("reposo");
      Object.assign(to, {
        ex: x * (llega ? 7 : 5.6), ey: y * (llega ? 7 : 5.6), lean: x * 5, roll: x * 4,
        stretch: 0.03, wide: llega ? 0.3 : 0.12, perk: 0.7,
        // Hacia abajo cae algo el párpado; hacia arriba se levantan las cejas.
        lid: llega ? 0 : Math.max(0, y) * 0.1, brow: llega ? 1 : Math.max(0, -y)
      });
    } else if (this.foco && this.nombre !== "apagada") {
      // Su postura manda: como mucho, se le van los ojos.
      to.ex += this.foco[0] * 2.6;
      to.ey += this.foco[1] * 2.6;
    } else if (this.nombre === "pensando") {
      to.ex *= this.lado;
      to.roll *= this.lado;
      to.browOdd *= this.lado;
      to.lean = this.lado * 2;
      // Cada tres dudas entorna los ojos: casi lo tiene.
      if (this.golpes % 3 === 2) to.lid += 0.32;
    } else if (this.nombre === "trabajando") {
      if (this.golpes % 6 === 5) {
        // Levanta la vista, comprueba y sigue.
        Object.assign(to, { ey: -1, lid: 0.08, stretch: 0.03, brow: 1, browOdd: 1 });
      } else {
        // Lee en tres saltos, de izquierda a derecha, y vuelve al principio de la línea.
        to.ex = u < 0.9 ? -3.2 + Math.floor(u / 0.3) * 3.2 : -3.2;
      }
    }
    if (this.t < this.aliviada && this.nombre !== "apagada") {
      var suelta = this.aliviada - this.t < SUSPIRO * 0.6;
      Object.assign(to, {
        joy: 1, round: 0, shut: 0, lid: 0, squint: 0, tilt: 0, brow: 0, browTilt: 0, browOdd: 0, roll: 0,
        stretch: suelta ? -0.09 : 0.06, perk: suelta ? -0.5 : 0.6
      });
    }
    if (this.encima && this.nombre !== "apagada") {
      to.stretch += 0.035;
      to.lid *= 0.4;
      to.wide += 0.12;
    }
    if (this.pulsada && this.nombre !== "apagada") {
      to.stretch -= 0.12;
      to.joy = 1;
      to.shut = to.lid = to.squint = to.round = 0;
    }
    if (this.agachada > this.t) to.stretch -= 0.17;
    return to;
  },

  paso: function (dt) {
    dt = limita(dt, 0, 0.1);
    if (!dt) return;
    this.t += dt;
    var to = this.destino();
    var pose = this.pose;
    var v = this.v;
    if (this.agachada > 0 && this.t >= this.agachada) {
      this.agachada = -1;
      this.vuela = true;
      v.y = -this.impulso;
      v.stretch += 2.6;
    }
    var pasos = Math.max(1, Math.ceil(dt * 120));
    var h = dt / pasos;
    for (var i = 0; i < pasos; i++) {
      var tiron = v.lean;
      for (var n = 0; n < CANALES.length; n++) {
        var c = CANALES[n];
        if (c === "y" && this.vuela) continue;
        var m = MUELLES[c];
        v[c] += (m[0] * m[0] * (to[c] - pose[c]) - 2 * m[1] * m[0] * v[c]) * h;
        pose[c] += v[c] * h;
      }
      // El rasgo va siempre por detrás del cuerpo.
      if (this.conRasgo) v.sway -= (v.lean - tiron) * 1.5;
      if (this.vuela) {
        v.y += GRAVEDAD * h;
        pose.y += v.y * h;
        if (pose.y >= 0 && v.y > 0) {
          // Al caer, el golpe se lo lleva el cuerpo.
          v.stretch -= limita(v.y * 0.024, 0, 6);
          pose.y = v.y = 0;
          this.vuela = false;
        }
      }
    }
    pose.stretch = limita(pose.stretch, -0.42, 0.6);
    pose.sway = limita(pose.sway, -38, 38);
    pose.y = Math.min(pose.y, 0);
    var b = this.t - this.parpadeo;
    pose.blink = b < 0.07 ? b / 0.07 : unidad(1 - (b - 0.09) / 0.11);
  },

  /** Asentada: ningún fotograma más cambiaría nada que se vea. */
  quieta: function () {
    if (this.vuela || this.agachada > 0 || this.t < this.aliviada || this.t - this.parpadeo < 0.25) return false;
    if (this.atenta()) {
      if (this.t - this.mirado < 0.42) return false;
    } else if (this.nombre === "trabajando" && this.t - this.golpe < 1) return false;
    var to = this.destino();
    var pose = this.pose;
    var v = this.v;
    return CANALES.every(function (c) {
      // Una unidad son décimas de píxel en la barra; una fracción de 0,01 en el resto, tampoco.
      var fina = Math.abs(to[c]) <= 1 && c !== "ex" && c !== "ey" && c !== "lean" && c !== "roll" && c !== "y" && c !== "sway";
      return Math.abs(v[c]) < (fina ? 0.12 : 1.5) && Math.abs(pose[c] - to[c]) < (fina ? 0.012 : 0.15);
    });
  }
};

/** Cuántas unidades del lienzo mueve, más o menos, un 1 de cada parte. */
var PESO = {
  lean: 1, stretch: 88, y: 1, roll: 1.5, ex: 1, ey: 1, lid: 15, tilt: 7, squint: 8, wide: 8,
  round: 10, joy: 10, shut: 10, brow: 5, browY: 1, browTilt: 5, browOdd: 3, blink: 15,
  sway: 0.38, perk: 13, slip: 4.5
};

/**
 * La postura a saltos de un cuarto de píxel, con `k` píxeles por unidad: dos fotogramas que se
 * verían iguales salen iguales, y no hay nada que repintar.
 */
function aPixeles(p, k) {
  var paso = 0.25 / k;
  var q = {};
  for (var c in PESO) q[c] = Math.round(p[c] * PESO[c] / paso) * paso / PESO[c];
  return q;
}

var OJOS = {
  pastillas: { w: 7.2, h: 15, bend: 0 },
  puntos: { w: 9, h: 9, bend: 0 },
  redondos: { w: 11, h: 13.5, bend: 0 },
  rendija: { w: 10.5, h: 4.4, bend: 0 },
  uno: { w: 11, h: 17, bend: 0 },
  contento: { w: 10, h: 3.4, bend: 5.5 },
  cerrados: { w: 10, h: 3, bend: -3.4 }
};

/**
 * Lo que no cambia de un fotograma a otro: forma, ojos, lo que lleva puesto y cuánto se escala
 * para caber en `ancho`×`alto` px. En la barra se ven los cascos y el gorro; el rasgo de serie,
 * las gafas y la pajarita, solo con sitio: a 21 px no se leen.
 */
function figura(aspecto, ancho, alto) {
  var f = Formas.FORMAS[aspecto.forma];
  var grande = alto >= 40;
  var puesto = Formas.PUESTO[aspecto.accesorio];
  var nombre = puesto || (grande ? f.rasgo : "");
  // Con esas medidas las gafas se comen los ojos y la pajarita parece una boca.
  if (!grande && (nombre === "gafas" || nombre === "pajarita")) nombre = "";
  var ojo = aspecto.mirada === "lado" ? [f.ojo[0] + 5, f.ojo[1] - 4] : f.ojo;
  var c = Formas.caja(f.d);
  var x0 = c[0], x1 = c[2];
  var y0 = Math.min(c[1], Formas.cima(f, nombre));
  if (nombre === "cascos") {
    x0 = Math.min(x0, Formas.CASCOS[aspecto.forma][0] - 6);
    x1 = Math.max(x1, Formas.CASCOS[aspecto.forma][1] + 6);
  }
  if (aspecto.estilo !== "solido") { x0 -= 2.5; x1 += 2.5; y0 -= 2.5; }
  var k = Math.min(ancho / (x1 - x0), alto / (f.suelo - y0 + 4));
  var uno = aspecto.ojos === "uno";
  var ek = grande ? 1 : 1.3;
  var sep = f.sep * Math.min(ek, 1.2);
  return {
    d: f.d, suelo: f.suelo, altura: f.suelo - c[1], k: k, x0: x0, x1: x1, y0: y0, grande: grande,
    ojo: ojo, sep: sep, ek: ek, uno: uno, contento: aspecto.ojos === "contento",
    ojos: OJOS[aspecto.ojos], gafas: nombre === "gafas",
    // En pequeño, sin sus detalles: emborronarían la silueta.
    partes: Formas.rasgo(nombre, aspecto.forma, ojo, uno ? 0 : sep).map(function (q) {
      if (!grande) q.trazos = q.trazos.filter(function (t) { return !t.fino; });
      return q;
    })
  };
}

/** Matriz del cuerpo [a, b, c, d, e, f]: se estira y se inclina con los pies en su sitio. */
function matriz(f, p) {
  var sy = 1 + p.stretch;
  var sx = Math.pow(1 + p.stretch, -0.6);
  var skew = -p.lean / f.altura;
  var cos = Math.cos(p.roll * Math.PI / 180);
  var sin = Math.sin(p.roll * Math.PI / 180);
  var a = cos * sx, b = sin * sx;
  var c = cos * skew - sin * sy, d = sin * skew + cos * sy;
  return [a, b, c, d, 50 - a * 50 - c * f.suelo, f.suelo + p.y - b * 50 - d * f.suelo];
}

/** Giro (grados) y desplazamiento de una parte del rasgo: [giro, dx, dy]. */
function parte(q, p) {
  return [
    p.sway * q.vaiven - Math.min(0, p.perk) * q.caida - Math.max(0, p.perk) * q.caida * 0.12,
    q.cara ? (p.ex + p.lean * 0.1) * 0.45 : 0,
    q.cara ? p.ey * 0.3 + p.slip * 4.5 : 0
  ];
}

function mezcla(a, b, t) { return a + (b - a) * t; }

function hacia(e, f, t) {
  if (t <= 0.01) return e;
  return { w: mezcla(e.w, f.w, t), h: mezcla(e.h, f.h, unidad(t * 1.7)), bend: mezcla(e.bend, f.bend, unidad((t - 0.5) * 2)) };
}

function r2(n) { return Math.round(n * 100) / 100; }

function trazoOjo(cx, cy, w, h, bend, lid, slope, minimo) {
  var hw = w / 2, hh = Math.max(h, minimo) / 2;
  var r = Math.min(hw, hh);
  var corte = -hh + lid * hh * 2;
  var arriba = "", abajo = "";
  for (var i = 0; i <= 10; i++) {
    var x = -Math.cos(i * Math.PI / 10) * hw;
    var pasado = Math.max(0, Math.abs(x) - (hw - r));
    var medio = hh - r + Math.sqrt(Math.max(0, r * r - pasado * pasado));
    var mitad = bend * ((x / hw) * (x / hw) - 0.5);
    var bajo = mitad + medio;
    var alto = Math.max(mitad - medio, Math.min(bajo - Math.min(minimo, medio * 2), mitad + corte + slope * x));
    arriba += (i ? "L" : "M") + r2(cx + x) + " " + r2(cy + alto);
    abajo = "L" + r2(cx + x) + " " + r2(cy + bajo) + abajo;
  }
  return arriba + abajo + "Z";
}

/** Ojos y cejas de una postura. */
function cara(f, p) {
  var k = f.ek;
  var forma = f.ojos;
  var parpado = unidad(p.lid);
  if (f.contento) {
    // Los ojos en arco no tienen párpado: se abren con la sorpresa y se aplanan con el sueño.
    forma = hacia(forma, OJOS.pastillas, unidad(p.wide * 4));
    forma = hacia(forma, OJOS.rendija, unidad(parpado * 1.8));
    parpado = 0;
  }
  forma = hacia(forma, OJOS.redondos, unidad(p.round));
  forma = hacia(forma, OJOS.contento, unidad(p.joy));
  forma = hacia(forma, OJOS.cerrados, unidad(p.shut));
  var arco = unidad(Math.max(p.joy, p.shut));
  // Un solo ojo cerrado en arco parecería una boca: casi recto y más ancho.
  var curva = forma.bend * (f.uno ? 1 - 0.7 * unidad(p.shut) : 1);
  var g = k * (f.uno ? mezcla(1, 1.35, unidad(Math.max(arco, p.round))) : 1);
  var ancho = Math.max(-0.3, p.wide);
  var h = (forma.h * (1 + ancho * 0.5) + (forma.h < 8 ? unidad(ancho) * 14 * (1 - arco) : 0)) * (1 - unidad(p.blink) * 0.96) * g;
  var w = forma.w * (1 + ancho * 0.35) * g;
  var giro = limita((p.ex + p.lean * 0.12) / 6, -1, 1);
  var ojos = "", cejas = "";
  (f.uno ? [0] : [-1, 1]).forEach(function (lado) {
    var cerca = 1 - 0.22 * Math.max(0, lado * giro);
    var cx = f.ojo[0] + p.ex + p.lean * 0.1 + lado * f.sep * (1 - 0.12 * Math.abs(giro));
    var cy = f.ojo[1] + p.ey;
    var lid = unidad(parpado + p.squint * lado * 0.5 + Math.max(0, p.squint) * 0.5) * (1 - arco * 0.9);
    ojos += trazoOjo(cx, cy, w * cerca, h, curva * g, lid, p.tilt * lado, 2.6 * k);
    var vista = (f.uno ? Math.max(p.brow, unidad(parpado * 5), unidad(p.shut)) : p.brow) * (1 - unidad(p.joy));
    if (vista <= 0.15) return;
    var impar = p.browOdd * (lado || 1);
    var y = cy - (f.gafas ? 15.5 : 6 * k + Math.max(forma.h, 9) * k * 0.5) + p.browY - Math.max(0, impar) * 3.2 + Math.max(0, -impar) * 0.8 + (1 - unidad(vista)) * 3;
    var t = k * unidad(vista) * (lado ? 1 : 1.3);
    var cae = 2.4 * t * (p.browTilt * (lado ? 1 : 0.5) - Math.max(0, impar) * 0.35) * (lado || 1);
    // El ceño baja hacia el centro: por fuera sube.
    cejas += "M" + r2(cx - 4.8 * t) + " " + r2(y + cae) + "Q" + r2(cx) + " " + r2(y - 0.9 * t) + " " + r2(cx + 4.8 * t) + " " + r2(y - cae);
  });
  return { ojos: ojos, cejas: cejas };
}

// ── Color ──

function canales(hex) {
  var n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function hex(rgb) {
  return "#" + rgb.map(function (c) { return ("0" + Math.round(limita(c, 0, 255)).toString(16)).slice(-2); }).join("");
}

function luminancia(color) {
  var l = canales(color).map(function (c) {
    var s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2];
}

function contraste(a, b) {
  var x = luminancia(a), y = luminancia(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** `a` con `t` partes de `b`. */
function mezclaColor(a, b, t) {
  var y = canales(b);
  return hex(canales(a).map(function (c, i) { return mezcla(c, y[i], t); }));
}

/** El color de la mascota sobre `fondo`: el suyo, aclarado u oscurecido lo justo para leerse (3:1). */
function sobreFondo(color, fondo) {
  if (!/^#[0-9a-f]{6}$/i.test(color)) color = AZUL;
  if (!/^#[0-9a-f]{6}$/i.test(fondo)) return color;
  var claro = luminancia(fondo) > 0.35;
  var minimo = claro ? 3.4 : 3;
  for (var t = 0; t <= 1; t += 0.05) {
    var c = mezclaColor(color, claro ? "#000000" : "#ffffff", t);
    if (contraste(c, fondo) >= minimo) return c;
  }
  return color;
}

/** Lo que lleva puesto, según el fondo: contrasta con él y con el cuerpo. */
function colorPrenda(cuerpo, fondo) {
  var claro = /^#[0-9a-f]{6}$/i.test(fondo) && luminancia(fondo) > 0.35;
  var oscura = mezclaColor(cuerpo, TINTA, 0.62);
  // En claro, oscura; pero no sobre un cuerpo que ya es casi tinta.
  if (claro) return contraste(oscura, cuerpo) >= 1.6 ? oscura : mezclaColor(cuerpo, "#ffffff", 0.5);
  return mezclaColor(cuerpo, "#ffffff", 0.72);
}

/** Los ojos sobre el cuerpo: blancos en claro si se leen, oscuros en el resto. */
function colorOjos(cuerpo, fondo) {
  var claro = /^#[0-9a-f]{6}$/i.test(fondo) && luminancia(fondo) > 0.35;
  return claro && contraste(cuerpo, "#ffffff") >= 3 ? "#ffffff" : TINTA;
}
