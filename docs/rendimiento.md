# Presupuestos de rendimiento

El principio [«Que vuele»](vision.md) significa que el núcleo responde rápido y
la interfaz pinta sin esperar al daemon ni a la red. Estos presupuestos son
objetivos iniciales, no requisitos de CI. Usa el motor `fake` para que la
latencia de un proveedor no contamine la referencia.

| Métrica | Presupuesto inicial | Medida disponible | Cómo medir |
| --- | ---: | --- | --- |
| Arranque del daemon | < 50 ms | Pendiente: ejecutar [la receta del núcleo](#núcleo-y-cli-en-linux) fuera del entorno aislado. | Lanzamiento hasta primera conexión al socket, mediana de 20 arranques de estado ya inicializado. |
| `omabot status` | < 5 ms | Pendiente. El entorno aislado denegó el enlace del socket Unix (`EPERM`), sin muestras de latencia. | Tiempo total de un proceso CLI por consulta, mediana y rango de 30 ejecuciones tras 5 de calentamiento. En una máquina sin otra carga, ejecuta `cargo test --locked --release -p omabot-cli --test status_budget status_release_budget -- --ignored --nocapture`. CI solo comprueba una mediana inferior a 100 ms en debug para detectar regresiones grandes. |
| RSS del daemon en reposo | < 20 MB | Pendiente: ejecutar [la receta del núcleo](#núcleo-y-cli-en-linux) fuera del entorno aislado. | Mediana de 10 muestras de RSS del PID, una por segundo. |
| Binario del daemon | < 10 MB | 33,14 MB (33 140 400 bytes). | [Tamaño de los binarios](#tamaño-de-los-binarios-108). |
| Binario de la CLI | Sin presupuesto | 5,62 MB (5 624 064 bytes). | [Tamaño de los binarios](#tamaño-de-los-binarios-108). |
| Primer pintado de la app | < 300 ms | En [pantalla virtual](#medición-en-pantalla-virtual) se observaron 719 ms con perfil nuevo y 577 ms con caché. Pendiente el equipo de referencia. | Lanzamiento hasta primer fotograma con el esqueleto visible, mediana de 20 lanzamientos. |
| RSS de la app en reposo | < 150 MB | Pendiente: ejecutar [la receta de escritorio](#app-de-escritorio) fuera del entorno aislado. | Mediana de 10 muestras de la suma de RSS de la app y sus descendientes WebKit, una por segundo. |
| Despertares del daemon en reposo | < 1/s | Pendiente de medición con perf. | [Media de 60 s](#reposo-y-ventana-oculta-110). |
| CPU de la app oculta | ≈ 0 % | Pendiente de sesión gráfica. | [Media de 30 s](#reposo-y-ventana-oculta-110) de la app y sus descendientes. |
| CPU en reposo | ≈ 0 % | Pendiente: ejecutar [las recetas del núcleo](#núcleo-y-cli-en-linux) y [de escritorio](#app-de-escritorio) fuera del entorno aislado. | Media de 30 intervalos de un segundo, por separado para daemon y app con sus descendientes. El 100 % equivale a un núcleo lógico. |

Los tamaños usan 1 MB = 1 000 000 bytes; su revisión y su entorno están en
[su sección](#tamaño-de-los-binarios-108).

### Calibración de los umbrales de benchmarks CI

El flujo se ejecuta al entrar en `main` y a mano, no en cada PR: un retroceso se ve después de
fusionar. Si un cambio puede afectar a la velocidad, lánzalo a mano sobre su rama.

El job 17383 del run 14658 (revisión `a323837a`, runner compartido) no tenía
Hyperfine y usó el temporizador Python. Fue una ejecución del job: midió 18
arranques del daemon y descartó los 3 primeros, y midió 35 consultas CLI y
descartó las 5 primeras. Por tanto, las medianas disponibles proceden de 15
muestras de arranque y 30 de CLI. El log de ese run conservó las medianas,
pero no mostró los vectores individuales; el evaluador los imprime ahora en
el log para facilitar las calibraciones siguientes.

| Métrica | Mediana observada | Límite base | Límite efectivo (factor 1,25) |
| --- | ---: | ---: | ---: |
| `daemon_start_ms` | 65,80 ms | 150 ms | 187,50 ms |
| `cli_status_ms` | 16,71 ms | 40 ms | 50 ms |
| `daemon_rss_mb` | 23,82 MB | 50 MB | 62,50 MB |
| `omabotd_bytes` | 35 934 960 bytes | 45 000 000 bytes | 56 250 000 bytes |
| `omabot_bytes` | 9 406 320 bytes | 12 000 000 bytes | 15 000 000 bytes |

Los límites de arranque y CLI son más de dos veces las medianas de ese job
(2,28× y 2,39× antes del factor adicional de ruido). También se amplió el
límite de la CLI, que había superado su presupuesto anterior. Estos valores
son una referencia inicial de un solo job, no una caracterización de la
variación entre días o máquinas. El JSON versionado conserva las medianas,
fuente y método junto a los límites. Cada ejecución del fallback usa 15
muestras de arranque y 30 de CLI después del calentamiento.

La receta del núcleo con el release de `dc907f9` se detuvo con `EPERM` al conectar al
socket Unix. Tampoco había sesión gráfica de pruebas. No se consultó el
daemon en uso. Para una referencia comparable, registra la
revisión de Git, Rust, sistema gráfico, perfil, número de muestras y si había
otra carga. Junto a la mediana, conserva el rango para detectar ruido.

## Núcleo y CLI en Linux

Compila ambos binarios en la misma revisión. En una máquina compartida, hazlo
en un turno de compilación reservado.

```sh
CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=4 nice -n 19 ionice -c 3 \
  cargo build --locked --release -p omabotd -p omabot-cli
wc -c target/release/omabotd target/release/omabot
```

Desde la raíz, ejecuta `python3 scripts/medir-rendimiento.py` fuera del
sandbox de desarrollo. Requiere Python 3, `hyperfine`, `ps` y `pidstat`
(paquete `sysstat`). El script usa un directorio temporal privado con un
socket de ruta corta y descarta el primer arranque, que inicializa SQLite.
No vacía la caché del sistema entre repeticiones.

El supervisor da a cada binario su propio grupo de procesos. Envía SIGTERM,
espera como máximo cinco segundos y escala a SIGKILL si quedan miembros.
Solo borra el temporal tras confirmar el cierre. `ps` devuelve KiB, que el
script convierte a MB. Para CPU, usa el promedio de `pidstat` sin normalizar
por el total de CPU.

## Reposo y ventana oculta (#110)

Usa los binarios de release de la misma revisión y un entorno gráfico de pruebas.
Para medir solo el daemon, ejecuta `python3 scripts/medir-rendimiento.py --reposo`.
Para incluir la app, añade `--app` y sigue la indicación del terminal. El perfil
temporal arranca vacío, con motor falso y el intervalo normal de la forja. No
envíes mensajes ni abras otros clientes durante la prueba.

Se necesita `perf` con acceso al evento `sched:sched_wakeup`. Después de 10 s
de estabilización, cuenta durante 60 s los despertares dirigidos a los hilos
del daemon en cualquier CPU. Divide el total entre 60. Repite la muestra si
cambian los hilos. La app usa `ps` y `pidstat` como en la receta de escritorio.
Cambia de espacio de trabajo sin dejar una segunda ventana de la app visible.
Comprueba que el compositor notificó la ocultación y suma los promedios de CPU.
Falta comprobar ambos presupuestos en una máquina con esas herramientas y
una sesión gráfica aislada.

- Las ramas vigiladas y los PR comparten una pasada. Sin pendientes esperan
  un cambio. El planificador de rutinas sin vencimientos espera sucesos o
  cambios de definición. Con vencimientos revisa el reloj al menos cada minuto.
- La cola de cada pasarela espera un envío o el vencimiento de un reintento.
  Su ventana de edición de borradores solo se consulta cuando hay cambios.
  La recepción de una pasarela conectada sigue el protocolo de su proveedor.
- El barrido de permisos (15 s), las rondas y el parte diario (60 s), la
  memoria (5 min), el disco y la limpieza de worktrees conservan sus plazos.
  Estos intervalos no equivalen a una medida de despertares.
- Al ocultar la app se paran las animaciones y los relojes de caché, pasarelas,
  objetivos y procesos. La conexión sigue recibiendo sucesos y avisos.

## Tamaño de los binarios (#108)

```sh
cargo build --locked --release --config 'profile.release.strip="debuginfo"' \
  -p omabotd -p omabot-cli
python3 scripts/tamano-binarios.py
```

El perfil `release` quita los símbolos, que hacen falta para saber qué ocupa
cada crate. Esa opción los conserva en un solo build, y el script mide una
copia pasada por `strip`, que es lo que se distribuye. Deja en
`target/release` binarios con símbolos: no los distribuyas. Con un release
normal el script da los tamaños y las secciones, sin el desglose por crate.

Necesita Python 3 y binutils (`nm`, `size` y `strip`), sin instalar
`cargo-bloat`. Lee los presupuestos de la tabla de arriba. Si un binario se
pasa, escribe `AVISO` y termina bien; solo falla si no puede medir.

El desglose atribuye cada función al crate de su nombre. Las funciones
genéricas de `core`, `serde` o `tokio` se cuentan ahí aunque existan por el
código que las usa, así que es una pista y no un reparto exacto.

En la CI, el workflow `tamano-binarios.yml` compila así y deja el informe en el
log del paso «Informe de tamaño». Corre en las PR y en `main` cuando cambian el
perfil, las dependencias, la versión de Rust o el propio informe; además, una
vez por semana (domingo de madrugada) y a mano. Un cambio de código en `main` no lo lanza,
para no ocupar el runner: su efecto se ve en la pasada semanal. No bloquea:
ni pasarse del presupuesto ni un fallo al compilar o medir ponen en rojo esos pasos.

### Antes y después

Misma revisión, `ec6f205` (2026-12-11), cambiando solo el perfil:

| Perfil | `omabotd` | `omabot` | Compilar desde cero |
| --- | ---: | ---: | ---: |
| Antes: el de Cargo por defecto (sin LTO completo, 16 unidades, con símbolos) | 54 102 552 bytes | 8 688 128 bytes | 4 min 17 s |
| El mismo, sin símbolos | 40 378 248 bytes | 6 251 864 bytes | — |
| **Después: el del proyecto (`thin`, una unidad, sin símbolos)** | **33 140 400 bytes** | **5 624 064 bytes** | 5 min 42 s |
| Alternativa: `fat`, una unidad, sin símbolos | 31 773 360 bytes | 5 631 496 bytes | 8 min 21 s |

El perfil del proyecto reduce el daemon un 38,7 % y la CLI un 35,3 %. Está desde
el primer commit, así que el «antes» es lo que saldría sin él, no una versión
anterior. El daemon sigue muy por encima de sus 10 MB: ningún perfil de los
medidos se acerca.

Se queda `thin`. `fat` quita un 4,1 % más al daemon y nada a la CLI, a cambio
de un 47 % más de tiempo de compilación.

Una compilación por perfil (n=1), con Rust 1.100.1 en Linux x86-64, un Intel
Core Ultra 9 386H con 3 CPU visibles, 30 GiB de RAM y otra carga en el equipo:
los tiempos son orientativos. La primera fila es el fichero que deja Cargo
(`wc -c`) y las demás, la medida del script. Cada perfil usó el comando de
arriba con `-j 3`, su propio `--target-dir` y estas opciones:

```sh
# Antes
--config 'profile.release.lto=false' --config 'profile.release.codegen-units=16'
# Alternativa
--config 'profile.release.lto="fat"'
```

Para medir otra carpeta: `python3 scripts/tamano-binarios.py --dir CARPETA/release`.

Medidas anteriores con el perfil del proyecto: `dc907f9` (2026-12-09), 30 461 496
y 5 231 168 bytes; `dcde8e1` (2026-12-10), 32 377 776 y 5 574 472 bytes. La
primera es el tamaño que dejó Cargo y la segunda, la del script.

En `ec6f205`, el 77 % del daemon es código. Los crates con más código son
`omabotd` (28 %), `core` (17 %) y `serde` (6 %); C y ensamblador, sobre todo
SQLite y criptografía, suman un 8 %.

Qué se pierde al quitar los símbolos y cómo investigar un fallo del daemon sin
ellos: [logging.md](logging.md#fallos-en-un-binario-sin-símbolos).

### `panic = "abort"` en la CLI

Se queda como está. Cargo no admite `panic` por paquete: es del perfil entero,
y activarlo en `release` afectaría también al daemon. Se podría con un perfil
aparte (`inherits = "release"`) y `cargo build --profile … -p omabot-cli`, que
compila otra vez sus dependencias en otra carpeta.

No compensa. Al leer un secreto, la CLI apaga el eco del terminal y lo
restaura con un `Drop` (`NoEcho`, en `crates/omabot-cli/src/secrets.rs`). Con
`abort`, un fallo interno en ese momento dejaría el terminal sin mostrar lo
que escribes. Además, la CLI no tiene presupuesto de tamaño. El ahorro no
está medido. Para medirlo sin cambiar el proyecto:

```sh
cargo build --locked --release --config 'profile.release.panic="abort"' \
  --target-dir target/cli-abort -p omabot-cli
wc -c target/cli-abort/release/omabot
```

## App de escritorio

Construye el release con `(cd apps/desktop && npm ci && npm run tauri build -- --no-bundle)`.
Ejecuta `python3 scripts/medir-rendimiento.py --app` en una sesión gráfica de
pruebas, con la ventana visible y quieta, sin enviar mensajes ni mover el
puntero encima. Suma las filas de promedio de los PID de la app para CPU.
Si cambia el árbol durante la muestra, repítela y anótalo. La suma de RSS
puede contar páginas compartidas más de una vez. No incluye el daemon.

### Primer pintado (#111)

Mide desde justo antes de lanzar el binario hasta el primer fotograma en el
que es visible el esqueleto de la app, incluido el último estado en caché
cuando exista. No uses como fin la creación de la ventana, el montaje del
componente ni que el daemon conteste: los tres pueden ocurrir en momentos
distintos al pintado.

La app registra `app_startup_frame` en stderr con `cached`, `window` y
`elapsed_ms`. Usa un reloj monotónico desde la entrada en `main` hasta que
el puente nativo recibe el aviso del segundo `requestAnimationFrame` de la
webview. Es una aproximación que incluye el IPC y observa una oportunidad de
pintar, no una confirmación de presentación por el compositor. El puente
abre el socket del daemon después de ese aviso. Si la página está oculta o se
agota el plazo sin recibir ambos callbacks, el arranque continúa y se registra
`app_startup_without_frame`. Cuenta esas aperturas por separado, sin incluirlas
en la mediana de fotogramas ni interpretarlas como un pintado satisfactorio.
Si no se obtienen 20 muestras visibles por perfil, el resultado queda incompleto.

Para obtener las muestras, construye el release como en la sección anterior.
Usa un perfil XDG temporal en una sesión gráfica de pruebas, con
`OMABOT_SOCKET` y `OMABOT_APP_SOCKET` apuntando a rutas distintas y privadas
de ese perfil. Conserva el `XDG_RUNTIME_DIR` de la sesión gráfica. Ejecuta
`RUST_LOG=info target/release/omabot-desktop 2>>primer-pintado.log`, espera
a ver el esqueleto y cierra la ventana. Comprueba en el log
`window="main"` y `cached=false` para el perfil nuevo. Para el perfil con
caché, conecta una vez un daemon fake aislado en ese socket y espera a que
la app cargue bots y canales. Luego cierra la app y detén solo ese daemon de
pruebas. Repite la medición 20 veces con cada perfil, sin daemon para
verificar que el esqueleto no lo espera, y publica mediana y rango separados.

Para validar el presupuesto de 300 ms, contrasta esta aproximación con una
captura externa sincronizada con el lanzamiento. Usa como fin el primer
fotograma con «Abriendo omaBOT…» y anota la resolución temporal de la captura.

#### Medición en pantalla virtual

El 12 de diciembre de 2026 se midió el binario de escritorio de `a9f8501c`
en Linux x86_64, Rust 1.100.1, perfil release con `custom-protocol`, Sway 1.12
sin pantalla física a 1280 × 800, WebKitGTK 2.54.3 y renderizado por software.
Había otras compilaciones en curso. Ambos perfiles tardaron más de
300 ms. Falta medir sin carga en el equipo de referencia.

| Perfil | Aperturas | Aviso interno, mediana (rango) | Primera captura con texto, mediana (rango) |
|---|---:|---:|---:|
| Nuevo en cada lanzamiento | 30 | 635 ms (494–688) | 719 ms (558–773) |
| Con caché de equipo y canales | 30 | 497 ms (420–543) | 577 ms (493–643) |

Se alternaron los perfiles, sin vaciar la caché del sistema. El perfil con
caché se preparó una vez con el motor simulado. Se detuvo ese daemon antes
de las 60 aperturas y se comprobaron `window="main"` y `cached` en cada una.
No hubo salidas por tiempo de espera.

Para la medida externa, un reloj monotónico marcó el lanzamiento y la
recepción de cada captura de `grim -t ppm -g '0,0 610x165' -`. Se buscó el
primer recorte que coincidía píxel a píxel con «Abriendo omaBOT…» en el
perfil correspondiente. El tiempo de recepción es una cota superior para
la aparición en el compositor virtual. La mediana entre capturas sucesivas
fue de 17 ms. El intervalo desde el inicio de la captura anterior hasta el
fin de la primera con texto fue inferior a 37 ms en todas las muestras.
El aviso interno llegó antes de que la captura mostrase el texto.

### Bundle inicial de escritorio

Desde la raíz, ejecuta `npm --prefix apps/desktop run build` y
`node apps/desktop/scripts/bundle-inicial.mjs`. El script suma el gzip de JS
y CSS del manifiesto sin duplicar archivos. Distingue el esqueleto solo del
total al abrir el chat principal o el rápido. No suma las fuentes ni las
vistas que se importan al abrirlas.

El 12 de diciembre de 2026, en `a9f8501c`, el esqueleto ocupó 11 217 bytes
gzip, el conjunto con el chat principal 150 244 y el conjunto con el chat
rápido 74 372. Los tres están por debajo de 200 000 bytes.

Resultado del build de producción de #111 sobre `fd71268` (2026-12-09):
7 695 bytes gzip para el esqueleto, 109 376 para el esqueleto y el chat
principal y 54 246 para el esqueleto y el chat rápido. Las tres cifras quedan
por debajo de 200 000 bytes. La biblioteca con resaltado y la línea de
tiempo aparecen como entradas dinámicas separadas en el manifiesto.
