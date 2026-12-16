#!/usr/bin/env node
// Comprueba las licencias de las dependencias npm de la app (#5) leyendo solo
// apps/desktop/package-lock.json: no instala nada ni usa la red.
//
// Uso: node scripts/licencias-npm.mjs [ruta/al/package-lock.json]
//
// Misma política que deny.toml: licencias permisivas compatibles con
// Apache-2.0. Las expresiones SPDX con OR pasan si alguna opción está admitida;
// con AND, si lo están todas. Las excepciones van por paquete y con motivo.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const PERMITIDAS = new Set([
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'MIT',
  'Unicode-3.0',
  'Zlib',
  'OFL-1.1',
]);
// OFL-1.1 es la licencia de las fuentes de @fontsource: permite incluirlas
// en un programa con cualquier licencia mientras no se vendan por separado.

// Excepciones por paquete: se mantienen fuera de la lista general y se validan
// también sus límites de uso.
const EXCEPCIONES = {
  'axe-core': { license: 'MPL-2.0', devOnly: true },
};

export function admitida(expresion) {
  if (typeof expresion !== 'string' || expresion.trim() === '') return false;
  const limpia = expresion.replace(/[()]/g, ' ').trim();
  if (/\sAND\s/.test(limpia) && /\sOR\s/.test(limpia)) {
    // Mezcla sin agrupar que no sabemos evaluar bien: se revisa a mano.
    return false;
  }
  if (/\sAND\s/.test(limpia)) {
    return limpia.split(/\s+AND\s+/).every((l) => PERMITIDAS.has(l.trim()));
  }
  return limpia.split(/\s+OR\s+/).some((l) => PERMITIDAS.has(l.trim()));
}

export function revisar(lock) {
  const fallos = [];
  const raiz = lock.packages?.[''] ?? {};
  for (const [ruta, paquete] of Object.entries(lock.packages ?? {})) {
    if (ruta === '' || paquete.link) continue;
    const nombre = ruta.split('node_modules/').pop();
    if (nombre in EXCEPCIONES) {
      const excepcion = EXCEPCIONES[nombre];
      const devOnly = excepcion.devOnly
        && Object.hasOwn(raiz.devDependencies ?? {}, nombre)
        && !Object.hasOwn(raiz.dependencies ?? {}, nombre)
        && paquete.dev === true;
      if (paquete.license !== excepcion.license || !devOnly) {
        fallos.push(`${nombre}@${paquete.version ?? '?'}: excepción ${excepcion.license} solo para dependencia de desarrollo`);
      }
      continue;
    }
    if (!admitida(paquete.license)) {
      fallos.push(`${nombre}@${paquete.version ?? '?'}: ${paquete.license ?? 'sin licencia declarada'}`);
    }
  }
  return fallos;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const raiz = join(dirname(fileURLToPath(import.meta.url)), '..');
  const ruta = process.argv[2] ?? join(raiz, 'apps/desktop/package-lock.json');
  const lock = JSON.parse(readFileSync(ruta, 'utf8'));
  if (!(lock.lockfileVersion >= 2)) {
    console.error('Se necesita un package-lock.json v2 o posterior (con el campo license).');
    process.exit(2);
  }
  const fallos = revisar(lock);
  const total = Object.keys(lock.packages ?? {}).length - 1;
  if (fallos.length > 0) {
    console.error('Licencias npm no admitidas (revisa la política en scripts/licencias-npm.mjs):');
    for (const f of fallos) console.error(`  ${f}`);
    process.exit(1);
  }
  console.log(`Licencias npm correctas: ${total} paquetes.`);
}
