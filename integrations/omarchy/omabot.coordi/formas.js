.pragma library

// Las 16 formas de las mascotas de omaBOT y lo que llevan puesto, con las mismas medidas que la
// app (apps/desktop/src/lib/mascotArt.ts y mascotTraits.ts; la prueba las compara). Geometría
// pura sobre un lienzo de 100×100.

function n1(v) { return String(Math.round(v * 10) / 10); }

/** Polígono con las esquinas suavizadas. */
function poligono(puntos, r) {
  var d = "";
  var n = puntos.length;
  for (var i = 0; i < n; i++) {
    var p = puntos[i], a = puntos[(i + n - 1) % n], b = puntos[(i + 1) % n];
    var la = Math.hypot(a[0] - p[0], a[1] - p[1]);
    var lb = Math.hypot(b[0] - p[0], b[1] - p[1]);
    var rr = Math.min(r, la / 2, lb / 2);
    d += (i ? "L" : "M") + n1(p[0] + (a[0] - p[0]) / la * rr) + " " + n1(p[1] + (a[1] - p[1]) / la * rr)
      + "Q" + n1(p[0]) + " " + n1(p[1]) + " " + n1(p[0] + (b[0] - p[0]) / lb * rr) + " " + n1(p[1] + (b[1] - p[1]) / lb * rr);
  }
  return d + "Z";
}

function regular(n, radio, giro, cx, cy) {
  var puntos = [];
  for (var i = 0; i < n; i++) {
    var a = (giro - 90 + 360 * i / n) * Math.PI / 180;
    puntos.push([cx + radio * Math.cos(a), cy + radio * Math.sin(a)]);
  }
  return puntos;
}

function estrella(n, fuera, dentro) {
  return regular(n * 2, 1, 0, 50, 50).map(function (p, i) {
    var r = i % 2 ? dentro : fuera;
    return [50 + (p[0] - 50) * r, 50 + (p[1] - 50) * r];
  });
}

function flor(n, valle, lobulo, cy) {
  var p = regular(n, valle, 180 / n, 50, cy);
  var d = "M" + n1(p[0][0]) + " " + n1(p[0][1]);
  for (var i = 1; i <= n; i++) d += "A" + lobulo + " " + lobulo + " 0 1 1 " + n1(p[i % n][0]) + " " + n1(p[i % n][1]);
  return d + "Z";
}

function cuadro(medio) {
  return [[50 - medio, 50 - medio], [50 + medio, 50 - medio], [50 + medio, 50 + medio], [50 - medio, 50 + medio]];
}

function gira(puntos, grados) {
  var c = Math.cos(grados * Math.PI / 180), s = Math.sin(grados * Math.PI / 180);
  return puntos.map(function (p) {
    return [50 + (p[0] - 50) * c - (p[1] - 50) * s, 50 + (p[0] - 50) * s + (p[1] - 50) * c];
  });
}

/**
 * Cada forma: contorno, centro de los ojos y su separación, suelo, altura por arriba en
 * x = 20, 26… 80, bordes a la altura de los ojos y su rasgo de serie, que nace en `raiz`.
 */
var FORMAS = {
  circulo: { d: "M12 52A38 38 0 1 1 88 52A38 38 0 1 1 12 52Z", ojo: [50, 48], sep: 10, suelo: 90, alto: [28, 22, 18, 16, 14, 14, 14, 16, 18, 22, 28], lados: [12, 88], rasgo: "mechon" },
  cuadrado: { d: poligono(cuadro(36), 18), ojo: [50, 48], sep: 10, suelo: 86, alto: [17, 14, 14, 14, 14, 14, 14, 14, 14, 14, 17], lados: [14, 86], rasgo: "antena" },
  pastilla: { d: "M36 24H64A27 27 0 0 1 64 78H36A27 27 0 0 1 36 24Z", ojo: [50, 50], sep: 10, suelo: 78, alto: [29, 26, 24, 24, 24, 24, 24, 24, 24, 26, 29], lados: [9, 91], rasgo: "cuernos" },
  gota: { d: "M50 8C50 8 17 44 17 63A33 33 0 0 0 83 63C83 44 50 8 50 8Z", ojo: [50, 64], sep: 10, suelo: 96, alto: [50, 39, 30, 22, 14, 8, 14, 22, 30, 39, 50], lados: [17, 83], rasgo: "mechon" },
  rombo: { d: poligono(regular(4, 44, 0, 50, 50), 9), ojo: [50, 51], sep: 9, suelo: 91, alto: [35, 29, 23, 17, 12, 9, 12, 17, 23, 29, 35], lados: [9, 91], rasgo: "cuernos" },
  triangulo: { d: poligono(regular(3, 50, 0, 50, 60), 12), ojo: [50, 66], sep: 9, suelo: 85, alto: [61, 51, 40, 30, 19, 15, 19, 30, 40, 51, 61], lados: [18, 82], rasgo: "antena" },
  hexagono: { d: poligono(regular(6, 42, 0, 50, 50), 8), ojo: [50, 50], sep: 10, suelo: 90, alto: [25, 22, 18, 15, 11, 10, 11, 15, 18, 22, 25], lados: [14, 86], rasgo: "cresta" },
  nube: { d: "M18.5 80A14.5 14.5 0 1 1 20.7 51.2A20.5 20.5 0 0 1 60 40.2A16 16 0 0 1 81.9 53A13.5 13.5 0 1 1 82.5 80Z", ojo: [48, 60], sep: 10, suelo: 80, alto: [45, 33, 29, 27, 27, 29, 33, 39, 39, 41, 46], lados: [5, 94], rasgo: "antena", raiz: 69 },
  estrella: { d: poligono(estrella(4, 46, 22), 7), ojo: [50, 50], sep: 8, suelo: 93, alto: [42, 38, 35, 26, 15, 7, 15, 26, 35, 38, 42], lados: [9, 91], rasgo: "antena" },
  flor: { d: flor(5, 24, 17, 52), ojo: [50, 53], sep: 9, suelo: 92, alto: [26, 26, 29, 11, 7, 6, 7, 11, 29, 26, 26], lados: [8, 92], rasgo: "mechon" },
  alubia: { d: "M30 20C48 12 62 25 72 20C88 13 95 40 88 58C80 84 52 88 34 84C14 80 7 58 14 40C17 30 22 24 30 20Z", ojo: [50, 50], sep: 10, suelo: 85, alto: [27, 22, 19, 18, 17, 18, 19, 21, 21, 19, 19], lados: [12, 90], rasgo: "cresta", raiz: 46 },
  arco: { d: "M16 84V50A34 34 0 0 1 84 50V84Q84 88 80 88H20Q16 88 16 84Z", ojo: [50, 56], sep: 10, suelo: 88, alto: [33, 25, 21, 18, 16, 16, 16, 18, 21, 25, 33], lados: [16, 84], rasgo: "cuernos" },
  escudo: { d: "M50 10L82 19Q86 20 86 24V48C86 70 68 84 50 92C32 84 14 70 14 48V24Q14 20 18 19Z", ojo: [50, 45], sep: 10, suelo: 92, alto: [18, 17, 15, 13, 12, 10, 12, 13, 15, 17, 18], lados: [14, 86], rasgo: "cresta" },
  octogono: { d: poligono(regular(8, 42, 22.5, 50, 50), 6), ojo: [50, 50], sep: 10, suelo: 89, alto: [25, 19, 13, 11, 11, 11, 11, 11, 13, 19, 25], lados: [11, 89], rasgo: "antena" },
  hoja: { d: "M18 84C13 50 32 18 86 13C90 60 66 89 18 84Z", ojo: [54, 51], sep: 9, suelo: 85, alto: [54, 42, 35, 29, 25, 22, 19, 17, 16, 15, 14], lados: [21, 82], rasgo: "antena", raiz: 78 },
  baldosa: { d: poligono(gira(cuadro(32), 14), 16), ojo: [50, 50], sep: 10, suelo: 86, alto: [36, 19, 15, 14, 15, 17, 18, 20, 21, 23, 25], lados: [17, 83], rasgo: "mechon", raiz: 42 }
};

/** Lo elegido por la persona o la plantilla. */
var PUESTO = { headset: "cascos", beanie: "gorro", glasses: "gafas", bow: "pajarita" };

/** Pajarita donde no cabe la normal: centro y escala. */
var PAJARITAS = {
  triangulo: [50, 78, 0.62],
  estrella: [50, 65, 0.65],
  hoja: [44, 70, 0.8],
  nube: [48, 73, 0.7],
  pastilla: [50, 68, 0.85],
  rombo: [50, 72, 0.75],
  flor: [50, 70.5, 0.72],
  baldosa: [52, 70, 0.85]
};

/** Cascos a la medida: almohadillas, altura de la diadema y cuánto se abre. */
var CASCOS = {
  circulo: [11, 89, 5, 6],
  cuadrado: [13, 87, 4, 8],
  pastilla: [9, 91, 13, 6],
  gota: [18, 82, 27, 2],
  rombo: [15, 85, 21, 2],
  triangulo: [24, 76, 32, 0],
  hexagono: [13, 87, 3, 7],
  nube: [8, 91, 16, 2],
  estrella: [25, 75, 17, 2],
  flor: [11, 88, 12, 4],
  alubia: [11, 90, 8, 8],
  arco: [15, 85, 7, 6],
  escudo: [13, 87, 2, 8],
  octogono: [10, 90, 2, 7],
  hoja: [23, 82, 22, 3],
  baldosa: [16, 84, 6, 6]
};

/** Gorro a la medida: centro, altura de la vuelta, media anchura, copa e inclinación (rad). */
var GORROS = {
  circulo: [50, 22, 27, 23, 0],
  cuadrado: [50, 20, 36, 21, 0],
  pastilla: [50, 28.5, 30, 20, 0],
  gota: [50, 42, 26, 44, 0],
  rombo: [50, 28, 24, 30, 0],
  triangulo: [50, 45, 21, 41, 0],
  hexagono: [50, 23, 29, 25, 0],
  nube: [40.5, 38, 19, 23, -0.08],
  estrella: [50, 29, 14, 32, 0],
  flor: [50, 27, 18, 32, 0],
  alubia: [54, 25, 33, 21, 0],
  arco: [50, 30, 28, 25, 0],
  escudo: [50, 19, 35, 22, 0],
  octogono: [50, 23, 29, 23, 0],
  hoja: [64, 29, 25, 27, 0.2],
  baldosa: [53, 24, 31, 23, 0.244]
};

/** Altura del contorno por arriba en `x`. */
function altoEn(f, x) {
  var i = Math.max(0, Math.min(9.999, (x - 20) / 6));
  var a = Math.floor(i);
  return f.alto[a] + (f.alto[a + 1] - f.alto[a]) * (i - a);
}

function minimo(f) { return Math.min.apply(null, f.alto); }

/** El nombre de una forma de FORMAS. */
function formaDe(f) {
  for (var nombre in FORMAS) if (FORMAS[nombre] === f) return nombre;
  return "nube";
}

/** Punto más alto de la mascota con ese rasgo. */
function cima(f, rasgo) {
  var y = altoEn(f, f.raiz || 50);
  switch (rasgo) {
    case "antena": return y - 21;
    case "mechon": return y - 15;
    case "cresta": return y - 14;
    case "cuernos": return Math.min(altoEn(f, 32), altoEn(f, 68)) - 15;
    case "cascos": return Math.min(CASCOS[formaDe(f)][2] - 4, minimo(f));
    case "gorro": {
      var g = GORROS[formaDe(f)];
      return g[1] - g[3] * Math.cos(g[4]) - g[2] * 0.3 * Math.abs(Math.sin(g[4]));
    }
  }
  return minimo(f);
}

/** Path con números sueltos: `une("M", x, y, "l", dx, dy)`. */
function une() {
  return Array.prototype.map.call(arguments, function (v) { return typeof v === "number" ? n1(v) + " " : v; }).join("").trim();
}

/**
 * El dibujo de un rasgo: partes que giran alrededor de `pivote`, delante o detrás del cuerpo.
 * Cada trazo se pinta con el tono del cuerpo, el de los ojos, un corte oscuro o como una prenda
 * (`prenda`, `almohadilla`, `tela`). Lo `fino` solo se pinta en grande.
 * `sep` es 0 si tiene un solo ojo.
 */
function rasgo(nombre, forma, ojo, sep) {
  var f = FORMAS[forma];
  var x = f.raiz || 50;
  var y = altoEn(f, x);
  var cy = ojo[1];
  var l = f.lados[0], r = f.lados[1];
  switch (nombre) {
    case "antena":
      return [{ pivote: [x, y], vaiven: 1, caida: 34, trazos: [
        { d: une("M", x, y, "c", -1, -6, 1, -11, 5, -14), trazo: "cuerpo", grosor: 4 },
        { d: une("M", x + 1.4, y - 16, "a", 4.6, 4.6, "0 1 1 ", 9.2, 0, "a", 4.6, 4.6, "0 1 1 ", -9.2, 0, "Z"), relleno: "cuerpo" }
      ] }];
    case "mechon":
      return [{ pivote: [x, y], vaiven: 0.8, caida: 20, trazos: [
        { d: une("M", x - 5, altoEn(f, x - 5) + 1, "c", -1, -9, 5, -15, 15, -14), trazo: "cuerpo", grosor: 5 },
        { d: une("M", x + 3, altoEn(f, x + 3) + 1, "c", 1, -5, 5, -7, 10, -6), trazo: "cuerpo", grosor: 5 }
      ] }];
    case "cresta":
      return [{ pivote: [x, y], junta: 11, vaiven: 0.6, caida: 7, trazos: [
        { d: une("M", x - 13, altoEn(f, x - 13), "Q", x - 5, y - 15, x + 13, y - 14, "Q", x + 6, y - 8, x + 9, altoEn(f, x + 9)), piel: true }
      ] }];
    case "cuernos":
      return [-1, 1].map(function (lado) {
        var px = 50 + lado * 18;
        var desde = altoEn(f, px);
        return { pivote: [px, desde], vaiven: 0.3, caida: 12 * lado, trazos: [
          { d: une("M", px, desde, "c", lado * 7, -1, lado * 9, -6, lado * 6, -13), trazo: "cuerpo", grosor: 6 }
        ] };
      });
    case "cascos": {
      var h = CASCOS[forma], hl = h[0], hr = h[1];
      var c = cy - 1;
      var tira = c - (c - h[2]) / 0.75;
      // Una sola curva por encima de la cabeza, con un corte oscuro debajo que la separa.
      var diadema = une("M", hl, c, "C", hl - h[3], tira, hr + h[3], tira, hr, c);
      var almohadilla = function (cx) { return une("M", cx - 5, c - 4, "a", 5, 5, "0 0 1 ", 10, 0, "v", 9, "a", 5, 5, "0 0 1 ", -10, 0, "Z"); };
      var micro = une("M", hl + 1, c + 9, "q", 1, 6, 9, 6);
      var punta = une("M", hl + 11, c + 15, "h", 3);
      return [{ pivote: [50, c], vaiven: 0.1, caida: 0, delante: true, trazos: [
        { d: diadema, trazo: "corte", grosor: 8.4 },
        { d: diadema, trazo: "prenda", grosor: 4.8 },
        { d: micro, trazo: "corte", grosor: 5.4, fino: true },
        { d: micro, trazo: "prenda", grosor: 2.6, fino: true },
        { d: punta, trazo: "corte", grosor: 8, fino: true },
        { d: punta, trazo: "prenda", grosor: 5, fino: true },
        { d: almohadilla(hl) + almohadilla(hr), relleno: "almohadilla", trazo: "corte", grosor: 2 }
      ] }];
    }
    case "gorro": {
      var g = GORROS[forma], gx = g[0], base = g[1], medio = g[2], copa = g[3];
      var gc = Math.cos(g[4]), gs = Math.sin(g[4]);
      var en = function (u, v) { return n1(gx + u * gc - v * gs) + " " + n1(base + u * gs + v * gc) + " "; };
      var w = medio - 1;
      var vuelta = une("M", en(-medio, 0), "L", en(medio, 0));
      return [{ pivote: [gx, base], vaiven: 0.16, caida: 0, delante: true, trazos: [
        { d: une("M", en(-w, 0), "C", en(-w, -copa * 0.75), en(-w * 0.45, -copa), en(w * 0.15, -copa), "C", en(w * 0.75, -copa * 1.02), en(w * 1.02, -copa * 0.6), en(w, 0), "Z"), relleno: "tela" },
        { d: vuelta, trazo: "corte", grosor: 12.4 },
        { d: vuelta, trazo: "prenda", grosor: 9.4 },
        { d: [-0.6, -0.2, 0.2, 0.6].map(function (u) { return une("M", en(u * medio, -2.4), "L", en(u * medio, 2.4)); }).join(""), trazo: "corte", grosor: 1.5, fino: true }
      ] }];
    }
    case "gafas": {
      var lente = sep ? 10.4 : 13;
      var xs = sep ? [ojo[0] - sep - 1.6, ojo[0] + sep + 1.6] : [ojo[0]];
      var aro = function (cx) { return une("M", cx - lente, cy, "a", lente, lente, "0 1 1 ", lente * 2, 0, "a", lente, lente, "0 1 1 ", -lente * 2, 0, "Z"); };
      return [{ pivote: [ojo[0], cy], vaiven: 0.05, caida: 0, delante: true, cara: true, trazos: [
        { d: xs.map(aro).join(""), trazo: "ojos", grosor: 3 },
        sep
          ? { d: une("M", xs[0] - lente, cy - 2, "L", l + 5, cy - 5, "M", xs[1] + lente, cy - 2, "L", r - 5, cy - 5), trazo: "ojos", grosor: 2.6 }
          : { d: une("M", ojo[0] + lente, cy + 3, "q", 5, 10, 1, Math.min(20, f.suelo - cy - 9)), trazo: "ojos", grosor: 2.2 }
      ] }];
    }
    case "pajarita": {
      var b = PAJARITAS[forma] || [50 + (ojo[0] - 50) * 0.4, Math.min(f.suelo - 11, cy + 24), 1];
      var bx = b[0], by = b[1], k = b[2];
      return [{ pivote: [bx, by], vaiven: 0.35, caida: 0, delante: true, trazos: [
        { d: une("M", bx, by, "L", bx - 11 * k, by - 6 * k, "V", by + 6 * k, "Z", "M", bx, by, "L", bx + 11 * k, by - 6 * k, "V", by + 6 * k, "Z"), relleno: "ojos", trazo: "ojos", grosor: 3 * k }
      ] }];
    }
  }
  return [];
}

// ── Contornos en puntos, para medir la caja ──

/** Un contorno (M L H V C Q A Z, en absolutas) como puntos seguidos. */
function puntos(d) {
  var salida = [], x = 0, y = 0, ini = [0, 0];
  var curva = function (f) { for (var i = 1; i <= 12; i++) salida.push(f(i / 12)); };
  (d.match(/[MLHVCQAZ][^MLHVCQAZ]*/g) || []).forEach(function (orden) {
    var o = orden[0];
    var v = (orden.slice(1).match(/-?[\d.]+/g) || []).map(Number);
    var x0 = x, y0 = y;
    if (o === "Z") { x = ini[0]; y = ini[1]; salida.push([x, y]); return; }
    if (o === "H") x = v[0];
    else if (o === "V") y = v[0];
    else { x = v[v.length - 2]; y = v[v.length - 1]; }
    if (o === "M") ini = [x, y];
    if (o === "C") curva(function (t) {
      var u = 1 - t;
      return [0, 1].map(function (i) { return u * u * u * [x0, y0][i] + 3 * u * u * t * v[i] + 3 * u * t * t * v[2 + i] + t * t * t * v[4 + i]; });
    });
    else if (o === "Q") curva(function (t) {
      var u = 1 - t;
      return [0, 1].map(function (i) { return u * u * [x0, y0][i] + 2 * u * t * v[i] + t * t * v[2 + i]; });
    });
    else if (o === "A") {
      // Arcos de círculo: el centro está en la mediatriz, a un lado u otro según las banderas.
      var mx = (x - x0) / 2, my = (y - y0) / 2;
      var medio = Math.hypot(mx, my);
      var r = Math.max(v[0], medio);
      var h = Math.sqrt(Math.max(0, r * r - medio * medio)) * (v[3] === v[4] ? 1 : -1);
      var cx = x0 + mx + h * my / medio, cy = y0 + my - h * mx / medio;
      var a0 = Math.atan2(y0 - cy, x0 - cx);
      var giro = Math.atan2(y - cy, x - cx) - a0;
      if (v[4] && giro < 0) giro += 2 * Math.PI;
      if (!v[4] && giro > 0) giro -= 2 * Math.PI;
      curva(function (t) { return [cx + r * Math.cos(a0 + giro * t), cy + r * Math.sin(a0 + giro * t)]; });
    } else salida.push([x, y]);
  });
  return salida;
}

/** Caja [x0, y0, x1, y1] de un contorno. */
function caja(d) {
  var p = puntos(d);
  var xs = p.map(function (q) { return q[0]; }), ys = p.map(function (q) { return q[1]; });
  return [Math.min.apply(null, xs), Math.min.apply(null, ys), Math.max.apply(null, xs), Math.max.apply(null, ys)];
}
