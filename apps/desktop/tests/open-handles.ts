// Se carga en cada fichero de pruebas (`--import`). También corta el que se cuelga antes de su primera prueba.
// Un fichero que acaba sus pruebas y deja algo
// abierto (un servidor, un temporizador) no terminaría nunca: aquí falla y se dice cuál es. Antes se
// salía a la fuerza (`--test-force-exit`), y con ello se perdían sin avisar las pruebas que se
// registran después de un `await`.
import { afterEach, beforeEach } from 'node:test';

const IDLE_MS = Number(process.env.OMABOT_TEST_IDLE_MS ?? 90_000);
// Los de verdad: una prueba puede tener puestos los suyos.
const { setTimeout: start, clearTimeout: stop } = globalThis;
let running = 0;
let idle: ReturnType<typeof start> | undefined;

/** Falla si pasa el límite sin que ocurra nada. `unref`: si no queda nada abierto, el proceso acaba sin esperarlo. */
function watch(what: string) {
  stop(idle);
  idle = start(() => {
    console.error(`${process.argv[1]}: ${what} (${process.getActiveResourcesInfo().join(', ')}).`);
    process.exit(1);
  }, IDLE_MS).unref();
}
// El lanzador también carga este fichero, pero él no tiene pruebas: solo espera a los demás.
if (!process.execArgv.includes('--test')) watch('no ha empezado ninguna prueba y hay algo a medias');

beforeEach(() => {
  running += 1;
  stop(idle);
});
afterEach(() => {
  running -= 1;
  if (!running) watch('las pruebas han acabado y queda algo abierto');
});
