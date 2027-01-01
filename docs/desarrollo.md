# Desarrollo en Arch Linux y Omarchy

Guía para compilar y probar omaBOT desde cero en un Arch al día (Omarchy
incluido). No hace falta cuenta de ningún proveedor, claves de modelos ni una
instalación de omaBOT en el sistema: los ejemplos usan el motor falso.
Para Debian/Ubuntu, contenedores y el detalle de los controles, ver
[desarrollo reproducible](desarrollo-reproducible.md).

## 1. Preparar el equipo

La vía recomendada es el instalador del repo. Con `pacman` instala las
bibliotecas de Tauri (WebKitGTK 4.1, GTK3, librsvg, libsoup3, appindicator…)
y, en un prefijo propio (`~/.local/share/omabot-dev`), Rust 1.100.1 con
rustfmt y Clippy, Node 26, Gitleaks y Cargo Deny, con versiones fijadas y
sumas SHA-256 comprobadas. No cambia tu toolchain ni tus ficheros de inicio.

```sh
sudo pacman -Syu                 # el script no hace actualizaciones parciales
bash scripts/setup-dev.sh
```

Si prefieres los paquetes de Arch (por ejemplo, ya usas rustup o mise en
Omarchy), instala lo mismo a mano:

```sh
sudo pacman -Syu --needed base-devel git curl file pkgconf openssl dbus \
  webkit2gtk-4.1 gtk3 librsvg libsoup3 libayatana-appindicator \
  appmenu-gtk-module patchelf xdotool rustup nodejs npm gitleaks
rustup toolchain install 1.100.1 --profile minimal --component rustfmt --component clippy
```

`rust-toolchain.toml` fija Rust 1.100.1: dentro del checkout, rustup lo elige
solo. `scripts/check.sh` exige Node 26 (el `nodejs` de Arch lo es hoy; con mise,
`mise use node@26` en el checkout). Cargo Deny solo lo usa la CI y
`cargo deny check` a mano; si no usas `setup-dev.sh`, consíguelo de sus
releases oficiales comprobando la suma que fija el script.

Comprueba el entorno:

```sh
rustc --version          # rustc 1.100.1 …
node --version           # v26.…
pkg-config --modversion webkit2gtk-4.1 gtk+-3.0 librsvg-2.0
```

La app necesita una sesión gráfica para abrirse, pero compilarla y pasar los
controles no (ni Hyprland). Más contexto: [prerrequisitos de Tauri para
Arch](https://v2.tauri.app/start/prerequisites/).

## 2. Comprobar el checkout

Un solo comando, el mismo que la CI y que el daemon tras cada turno de un bot
programador: formato, `npm ci` + `npm run check` + `npm run build` en
`apps/desktop`, build, Clippy con avisos como errores y tests, en un entorno
limpio (motor falso, llavero en memoria, CLIs de motores tapadas).

```sh
bash scripts/check.sh            # completo
bash scripts/check.sh --rapido   # omite npm si apps/desktop no cambió
bash scripts/check.sh --ligero   # sin compilar: el resto lo pasa la CI
```

El modo ligero ejecuta todos los ficheros de pruebas de escritorio que no
lanzan Chromium. Los que lo lanzan, incluidos los mixtos, solo se ejecutan si
el propio fichero cambia desde la base común con `origin/main`; se incluyen los
cambios locales. La salida enumera y cuenta los omitidos: no son pruebas
aprobadas. El control completo conserva las dos tandas completas.

Si trabajas en un worktree propio, usa un `CARGO_TARGET_DIR` por worktree
para no pisar compilaciones ajenas.

### Suite completa de navegador en main

En una copia de `main`, con Node y las dependencias de escritorio instaladas,
Chromium y ChromeDriver disponibles y acceso a los puertos locales, ejecuta desde
la raíz del repositorio:

```sh
(cd apps/desktop && npm run test:unit)
```

El comando ejecuta tanto los archivos `*.test.ts`, que incluyen casos de
navegador, como todos los `*.browser.ts`. Revisa la salida y el resumen de cada
tanda: los casos marcados como omitidos (`skip`) no se han comprobado, aunque
el comando termine correctamente.

### Prueba manual de Landlock con systemd

Desde la raíz del repositorio, en una sesión Linux de usuario con systemd,
Landlock ABI 9 o superior, Python 3 y las dependencias de Cargo ya en caché:

```sh
bash scripts/prueba-landlock.sh
```

Calcula menos de un minuto para las comprobaciones en un equipo compatible.
La primera compilación sin red puede añadir varios minutos. La prueba usa el
lanzador de omaBOT con un motor ficticio y dos sockets Unix de prueba. Crea sus
propias carpetas y unidades transitorias, sin arrancar el servicio de omaBOT ni
leer su configuración. La casa, los datos ajenos y el directorio Git son
señuelos dentro de la prueba. No hace falta sudo, cuentas ni motores reales.

Comprueba los permisos del motor y dos generaciones, el vaciado del scope y
la limpieza o conservación del temporal según las pruebas de salida. Repite
la escritura sin scope. Si `/dev/shm` y `/tmp` tienen distinto dispositivo,
prueba también con datos y worktree separados. Si no, esa comprobación
opcional se marca como «no comprobado». La salida solo es correcta cuando
todas las comprobaciones obligatorias dan «bien». No se imprime el entorno
ni rutas personales. La prueba no cambia el valor por defecto de Landlock ni
forma parte de la CI o de `check.sh`.

El código de salida es 0 si las comprobaciones obligatorias y la limpieza
pasan, 1 si alguna falla y 2 si no hay fallos, pero falta comprobar algún
requisito. El resultado del segundo dispositivo no cambia el código.
Cada comprobación deja un registro que el guion valida por separado. Si el
ejecutable falla, recibe una señal o agota su plazo de cinco minutos, los
registros no bastan para dar la prueba por superada.

Cargo compila en un destino privado aunque haya otro destino configurado.
Cada compilación tiene un plazo de 30 minutos y muestra avisos de actividad.
Puedes interrumpir la prueba con Ctrl+C. Si el supervisor no responde tras
el plazo y su margen de parada, el guion deja de esperar y conserva los
recursos sin enviar ninguna señal.
Al salir o interrumpir, la prueba solo retira los recursos cuya propiedad y
parada confirma. Si quedan unidades, carpetas o binarios pendientes, avisa
con sus nombres y explica cómo retirarlos.

### Portabilidad del núcleo a macOS (primer corte de #636)

Desde Linux, sin instalar nada ni contactar con la red:

```sh
bash scripts/check-macos-core.sh
```

Hace `cargo check --locked --offline` para `aarch64-apple-darwin` en los
paquetes sin C que se pueden intentar por separado. Requiere la biblioteca
estándar del destino y las dependencias de Cargo ya en caché. Si la primera
falta, la orden para añadirla con un toolchain gestionado por rustup es
`rustup target add aarch64-apple-darwin`. El script no la ejecuta. Con un SDK
macOS y un compilador C para el destino ya configurados (o en macOS nativo),
`bash scripts/check-macos-core.sh --con-sdk` intenta también SQLite y TLS.
El estado **1** indica que falló al menos un `cargo check`. El **2** indica
que faltó el destino o que la comprobación fue parcial. Los paquetes omitidos
se nombran y nunca se cuentan como aprobados. No forma parte de `check.sh`.

Inventario por lectura del código. «Candidato» significa que no vimos allí un
bloqueo específico de Darwin, no que se haya compilado. En el entorno de este
corte Rust devolvió `E0463` (falta `std` para el destino), así que no hubo
ningún resultado de Cargo para macOS.

| Crate | Compilación | Al arrancar o al usarlo |
|---|---|---|
| `omabot-proto` | Candidato sin C. Los tipos y el cliente síncrono de `src/transport.rs` usan un socket Unix, no una API de Linux. | Sin pérdida identificada en el protocolo. Falta probar conexión e intercambio reales. |
| `omabot-transport` | Candidato sin C. `src/unix.rs` ya condiciona `SO_PEERPIDFD` a Linux. | Puede usar credenciales Unix del par, pero no entrega descriptor ligado al proceso en macOS. El UID no acredita el ejecutable ni el cliente. |
| `omabot-store` | `Cargo.toml` y el del workspace arrastran `rusqlite` con SQLite incluido. Sin C para Darwin, no se puede comprobar la dependencia nativa. | No se identificó un sustituto de SQLite necesario. Falta probar apertura, migraciones y WAL sobre APFS. |
| `omabot-forge` | `Cargo.toml` arrastra `reqwest` con rustls y `ring`. Sin C para Darwin, no se puede comprobar esa cadena. | Falta comprobar HTTPS y la confianza de certificados en macOS. |
| `omabot-engines` | `Cargo.toml` arrastra la misma cadena TLS. No se identificó otro bloqueo en la biblioteca por lectura. | `src/process.rs` conserva la gestión Unix de procesos, pero pierde scopes, límites y observación por cgroup. Los motores externos requieren sus binarios para macOS y una prueba de arranque y cancelación. |
| `omabotd` | No compila tal como está. `src/wtsetup.rs`, `src/check_target.rs` y `src/hub/library.rs` usan `openat2` y `ResolveFlags` de Linux sin alternativa, con las API de archivos de rustix habilitadas solo en Linux en su `Cargo.toml`. También requiere las cadenas SQLite/TLS. | Tras esos bloqueos, quedan sin equivalente válido el llavero persistente (`src/secrets.rs` y feature Secret Service del workspace), la clonación rápida (`src/worktrees.rs`, `cp --reflink=always`), los checkpoints Btrfs (`src/checkpoints.rs`, `/proc/self/mountinfo`) y Chromium aislado (`src/tools/browser/cdp.rs`, `unshare`). Se pierde la observación por `/proc` (`src/procs.rs`) y la comprobación de quietud del cgroup del turno (`src/hub/edit_scope.rs`). No hay aprobación rápida basada en esa comprobación si falta. |
| `omabot-cli` | Candidato sin C como binario, no como batería de tests (esta depende de `omabotd` y SQLite). El módulo `src/service.rs` se compila solo en Linux. | `omabot service` devuelve un error explícito fuera de Linux hasta disponer de launchd. `src/logs.rs` no puede recurrir a journald y `src/bugreport.rs` pierde el campo leído de `/proc/sys/kernel/osrelease`. |

El socket y la identidad de la aplicación son dos cosas distintas.
`omabotd/src/server.rs` comprueba el UID del par, pero
`omabotd/src/peer_process.rs` devuelve `None` si no dispone de un descriptor
ligado al proceso. Acciones como descartar tarjetas de atención o cerrar la
guía, que requieren esa prueba en `hub/attention.rs` y `hub/clients.rs`,
deben seguir denegadas. Ni el UID, ni un PID suelto, ni lo declarado en
`hello` sustituyen esa prueba. Tampoco se debe dar por verificada una
aprobación que dependa de la identidad de la aplicación.

Para un corte posterior, separar los accesos seguros a archivos del daemon en
implementaciones por plataforma. Si no se pueden conservar las garantías de
`openat2` (sin escapes, enlaces ni cruces de montaje en los caminos que lo
exigen), devolver «no disponible». No sustituirlo por canonicalizar y abrir
después. En `hub.rs` y `engines.rs` mantener los puntos de despacho comunes,
conectar solo los adaptadores disponibles y señalar las prestaciones que
faltan. En `engines/process` conservar cancelación y no ofrecer límites de
cgroup fuera de Linux. En `floor.rs`, `safegit.rs` y `devgit.rs` probar
las barreras con la plataforma y el Git efectivos antes de habilitar los
flujos de mutación. No relajar una denegación para conseguir que compile.

`cargo check` no enlaza ni ejecuta omaBOT. Hace falta un Mac para comprobar
el daemon y la CLI enlazados, el socket y las denegaciones sin identidad
acreditada, y las integraciones con Keychain, launchd y APFS. También para
probar la cancelación real de motores, el aislamiento de Chromium y la barra
de menú. Orden propuesto:

1. Resolver los bloqueos del daemon y probarlos en un Mac. Con autorización
   aparte, #168 añade solo macOS al control del núcleo, conservando Linux y
   dejando Windows fuera.
2. #166 añade launchd, Keychain y `clonefile` en APFS, con pruebas nativas.
3. #169 añade solo la barra de menú de macOS tras #166. No llevar los atajos,
   avisos ni la bandeja de otras plataformas a este corte.

#167 queda para el corte de publicación, después de #166 y #102. La firma
y la notarización requieren una cuenta de desarrollador de Apple y
certificados, así que dependen de una decisión aparte sobre coste y permisos.

### Compilar y arrancar en macOS (segundo corte de #636)

En un Mac con Apple Silicon, `omabotd`, `omabot` y la app de escritorio
compilan y arrancan. Hace falta el Rust de `rust-toolchain.toml` (con
rustup), las herramientas de línea de órdenes de Xcode, Node.js y un bash
moderno: el de macOS es la 3.2 y los guiones usan sintaxis de bash 4.2 o
posterior (`brew install bash`, y que vaya antes en el `PATH`).

Al pasar desde el instalador de prueba del 31 de diciembre de 2026, cierra
omaBOT antes de sustituirlo; esa versión usaba otro nombre de cerrojo.

Para incrustar la interfaz web en la CLI, ejecuta `npm run build:web` en
`apps/desktop` antes de compilar `omabot-cli`. Con `OMABOT_REQUIRE_WEB=1`,
Cargo falla si falta `dist-web/index.html`; sin esa variable la CLI compila
también sin interfaz incrustada y busca la carpeta web habitual.

```sh
cargo build -p omabotd -p omabot-cli
(cd apps/desktop && npm ci && npm run build)
cargo build -p omabot-desktop --features omabot-desktop/custom-protocol
```

Para probar, usa rutas temporales cortas y sin enlaces. El directorio temporal
de macOS (`/var/folders/…`) pasa por el enlace `/var` → `/private/var`, que las
aperturas ancladas rechazan, y es tan largo que un socket dentro supera los
104 bytes de `sun_path`:

```sh
mkdir -p /private/tmp/ob && t=$(mktemp -d /private/tmp/ob/run.XXXX)
export OMABOT_ENGINE=fake OMABOT_SECRETS=memory \
  OMABOT_DATA_DIR="$t/d" OMABOT_SOCKET="$t/s.sock"
target/debug/omabotd &
target/debug/omabot status && target/debug/omabot say "hola"
target/debug/omabot-desktop
```

Las pruebas de Cargo van con el mismo truco: `TMPDIR=/private/tmp/ob/ cargo
test --workspace`.

Qué cambia por plataforma:

- **Aperturas ancladas** (`omabotd/src/anchored.rs`). En Linux siguen siendo
  `openat2` con `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV` y
  `O_PATH`. En macOS se recorre la ruta componente a componente desde
  descriptores, con `O_NOFOLLOW`, sin `..` y comparando el dispositivo con
  el de la raíz. En vez de `O_PATH` solo se abren ficheros normales y
  directorios, y se comprueba que el inodo abierto es el que se vio. Lo usan
  `wtsetup` (ficheros incluidos y `.omabot/worktree.toml`), la biblioteca,
  los adjuntos de los bots y las skills, que ya no tienen ramas sin anclar
  fuera de Linux.
- **Arranque.** No hay servicio: `omaBOT.app` arranca el `omabotd` que lleva dentro si nadie
  escucha en el socket, y lo para al salir (`src-tauri/src/daemon.rs`). Al cerrar la app, los
  bots dejan de trabajar. Fuera de un paquete `.app` no arranca nada.
- **Disco.** Fuera de Linux, `df -P -k` en lugar de `df --output -B1`.
- **Fallan de forma explícita, sin imitación:** `omabot actualizar` (necesita
  `memfd` sellado), `omabot service` (systemd), la identidad del proceso par
  (sin descriptor ligado al proceso, las acciones que la exigen siguen
  denegadas), la limpieza anclada de `target/` y landlock.

Qué falta: en un M3 Max con macOS 27.2, `TMPDIR=/private/tmp/ob/ cargo test
--workspace` dejó 1916 pruebas en verde y 89 en rojo. Las rojas dependen de
partes de Linux: el instalador y la actualización, systemd, los puntos de
control, `/proc`, perfiles XDG y el juez de aprobaciones. `scripts/check.sh`
tampoco pasa entero: `scripts/base-datos.py` usa `renameat2` y `/proc`. La CI
de Linux sigue siendo la que valida.

### Instancia aislada en un worktree de bot (#57)

Usa un perfil distinto y `OMABOT_SECRETS=memory` para cada prueba manual.
Para una prueba desechable,
prepara primero un directorio con `mktemp -d` y usa rutas absolutas y temporales
para `XDG_RUNTIME_DIR`, `XDG_DATA_HOME`, `XDG_CONFIG_HOME` y `XDG_STATE_HOME`.
Comparte esos valores entre la terminal del daemon y la de la CLI.

```sh
OMABOT_ENGINE=fake OMABOT_SECRETS=memory omabotd --profile prueba-57
omabot --profile prueba-57 status
```

El nombre tiene entre 1 y 24 letras minúsculas ASCII o dígitos, con guiones
solo en medio. No admite puntos ni separadores de ruta. En Linux, el perfil
`prueba-57` usa estos espacios de nombres:

- Socket y cerrojo en `$XDG_RUNTIME_DIR/omabot-prueba-57/`. Sin XDG de ejecución,
  se usa un subdirectorio del directorio temporal habitual por usuario.
- Base, adjuntos y worktrees en `$XDG_DATA_HOME/omabot-prueba-57/`
  (por defecto, debajo de `~/.local/share`).
- Estado, logs de archivo e informes en `$XDG_STATE_HOME/omabot-prueba-57/`
  (por defecto, debajo de `~/.local/state`).
- Configuración en `$XDG_CONFIG_HOME/omabot-prueba-57/config.toml`
  (por defecto, debajo de `~/.config`). La CLI y el daemon resuelven la misma
  ruta. Si el fichero del perfil no existe, no se carga el de la instancia
  habitual. Sin perfil se mantiene `omabot/config.toml`. El TOML no admite
  ajustes de ruta para datos ni socket. Con perfil se permiten enlaces
  simbólicos, salvo si el fichero resuelto coincide con el habitual o con el de
  otro perfil conocido. La comprobación no cubre cambios concurrentes entre
  resolver la ruta y abrir el archivo de solo lectura.

El perfil explícito tiene prioridad sobre `OMABOT_SOCKET` y `OMABOT_DATA_DIR`,
incluso si están definidos. Sin `--profile`, esas variables y las rutas
predeterminadas conservan su comportamiento. El perfil permite elegir el
daemon de la CLI, no el de los enlaces de escritorio.

Antes de crear datos, logs o sockets, el daemon comprueba que las rutas
resueltas de datos, estado y socket del perfil no se solapan con las de la
instancia habitual. Cuenta las rutas predeterminadas de la cuenta del sistema
y del runtime del UID, sin depender del HOME/XDG temporal, las rutas
habituales derivadas del entorno y las señaladas por las variables heredadas.
Si se arranca desde un worktree de tarea gestionado, también protege el
directorio de datos que lo contiene. Se admite un perfil dentro de ese
worktree concreto, no en el resto del árbol de datos.

El arranque compara las rutas efectivas y rechaza también solapamientos con
otros perfiles en las bases que conoce. El mismo nombre puede reutilizar sus
rutas. Si una base no existe, se omite. Si no se puede listar una base existente,
el perfil no arranca y el suelo mantiene protegidos los nombres de perfiles
ajenos de esa base.
El suelo añade protección cruzada. Desde un perfil usa esas referencias
habituales y las de los otros perfiles conocidos. Desde la instancia habitual
protege los directorios de perfiles bajo sus propias bases, no perfiles
desechables con bases XDG distintas.
Una instancia habitual con un entorno a medida que el perfil no herede puede
usar rutas que no se pueden descubrir con esta comprobación. Estas medidas no
son una caja de arena.

Desde un worktree de bot, el binario rechaza el arranque sin perfil incluso
si hay variables de ruta. Con perfil, exige `OMABOT_SECRETS=memory` en ese
worktree. La guarda no impide el arranque normal desde la copia principal.
Las pruebas de extremo a extremo deben usar un perfil o rutas temporales,
nunca la instancia en uso.

El llavero y journald no se separan por perfil. En pruebas, usa el llavero en
memoria y, si no quieres enviar logs a journald, usa `OMABOT_LOG_SINK=file`
o `stderr`. El puente MCP recibe el socket correcto explícitamente.
Los motores y sus subprocesos no heredan la selección de perfil. Una CLI que
arranques desde ellos necesita `omabot --profile <nombre>` para ese perfil.

### Hooks de Git (optativos)

```sh
bash scripts/install-hooks.sh                # activa .githooks en este clon
bash scripts/install-hooks.sh --desinstalar  # los quita
```

- `pre-commit`: Gitleaks sobre lo preparado (con las reglas de
  `.gitleaks.toml` de `HEAD`) y `cargo fmt --check` sobre una copia del índice
  si cambian ficheros `.rs`. Tarda menos de un segundo.
- `pre-push`: `scripts/check.sh --rapido`. Se salta en ramas `bot/*` (omabotd
  ya lo pasó al final del turno), al borrar ramas o con
  `OMABOT_HOOK_PRE_PUSH=0`.

Se guardan en `core.hooksPath` de la configuración local del repo, así que los
heredan todos sus worktrees, incluidos los que crea omabotd para los bots. Por
eso el instalador exige Gitleaks: sin él, el hook rechazaría todos los commits.
El instalador no pisa un `core.hooksPath` ni hooks propios que ya tengas.
`git commit --no-verify` y `git push --no-verify` los saltan; la CI vuelve a
pasar Gitleaks y los controles de todos modos.

### Convenciones de PR de bots

En `pull_request_target`, el control usa el título, el cuerpo y los SHA del
evento. Desde el checkout de la base de confianza descarga por Git la referencia
`refs/pull/<n>/head` del repositorio base y lee los mensajes del rango
`base..head`, sin consultar la API de PRs. Solo acepta hasta 250 commits y
rechaza rangos que el historial superficial no permita comprobar completos.
Contrasta el SHA del evento con el descargado y vuelve a consultar la referencia
tras leer los commits. Las ediciones del título o el cuerpo generan otro evento.

No hace checkout de la cabecera ni ejecuta sus hooks, filtros o submódulos.
El token del job, si está disponible, solo se pasa como cabecera HTTP efímera
a las operaciones remotas contra el origen HTTPS de confianza. Las pruebas
locales sin red se ejecutan con `scripts/check.sh`.

## 3. Arrancar solo el núcleo

Un daemon aislado en una carpeta temporal, sin tocar el que tengas en uso.
Este ejemplo sin perfil se ejecuta desde la copia principal. Desde un worktree
de bot usa la [instancia con perfil](#instancia-aislada-en-un-worktree-de-bot-57).
Mantén el bloque en una sola terminal: al salir, para el daemon.

```sh
cargo build --locked -p omabotd -p omabot-cli
(
  dev="$(mktemp -d)"
  export OMABOT_DATA_DIR="$dev/datos" OMABOT_SOCKET="$dev/omabotd.sock"
  export OMABOT_ENGINE=fake OMABOT_SECRETS=memory RUST_LOG=info
  ./target/debug/omabotd >"$dev/omabotd.log" 2>&1 &
  daemon=$!
  trap 'kill "$daemon" 2>/dev/null; rm -rf -- "$dev"' EXIT
  for _ in $(seq 50); do ./target/debug/omabot status >/dev/null 2>&1 && break; sleep 0.1; done
  ./target/debug/omabot status
  ./target/debug/omabot say "hola"
)
```

`OMABOT_SECRETS=memory` evita el llavero de la sesión; no persiste nada.
Nunca compartas socket ni `OMABOT_DATA_DIR` entre dos daemons: hay instancia
única por socket. El resto de variables está en
[núcleo → variables de entorno](nucleo.md#variables-de-entorno).

### Evaluaciones de los bots

Los [casos de comportamiento](evaluaciones.md) se ejecutan con el motor falso
en las pruebas normales. El mismo conjunto puede probarse manualmente contra
un modelo real, con activación explícita y un límite de uso.

### Rechazos 400 del motor

Síntoma: con Claude Code y la **suscripción** (OAuth, no una clave `sk-ant-api`), un turno
falla con un HTTP 400 que parece de facturación («You're out of extra usage»), sin hora de
reinicio, aunque la cuenta tiene cuota. omaBOT lo marca como `engine_prompt_rejected` y no
espera a ningún reinicio (ver [núcleo → límites del
proveedor](nucleo.md#límites-del-proveedor-39)).

Causa conocida: el filtro del proveedor rechaza algunas frases del prompt de sistema con
credenciales de suscripción. Hermes Agent lo vio hacia 2026-09 con una instrucción imperativa
del tipo «After completing a complex task (5+ tool calls)… save the approach as a skill»; la
reescribió como «When you work out a non-trivial workflow, record it… for future reuse» y el
rechazo desapareció. Su propio comentario dice que la redacción nueva está validada a mano, no
entendida. Por eso, en `prompts/` evita las órdenes del tipo «después de N herramientas, guarda…».

Cómo acotarlo (bisección contra el motor real, en un daemon aislado como el de arriba con
`OMABOT_ENGINE=claude`):

1. Reprodúcelo con un mensaje corto al bot afectado y apunta el papel (coordinador,
   programador…).
2. Copia las bases a una carpeta y apúntala con `OMABOT_PROMPTS_DIR`: así se sustituye la base
   del papel sin recompilar (las reglas de `prompts/rules.md` no se sustituyen; para bisecarlas,
   recompila con la mitad).
3. Quita la mitad del texto, reinicia el daemon de pruebas y repite. Si el 400 desaparece, la
   frase está en la mitad quitada; si no, en la otra. Sigue partiendo hasta dar con la frase.
4. Mira también lo que no está en `prompts/`: el `AGENTS.md` y el `SOUL.md` del bot, el
   `CHANNEL.md` del canal y la sección `# Proyecto` del repositorio.
5. Reescribe la frase en descriptivo, sube la versión de su cabecera y regenera los snapshots.

Regresión cubierta: `omabot_engines::limits` (test
`extra_usage_400_without_reset_is_a_prompt_rejection`) y `crates/omabotd/tests/mcp.rs`
(`http_400_extra_usage_is_a_prompt_rejection_not_a_usage_limit`).

## 4. App de escritorio con recarga

`scripts/dev.sh` arranca un omabotd de desarrollo y `npm run tauri dev`
(Vite con HMR y recompilación de `src-tauri`) en segundo plano. Todo vive en
`./data/dev` (ignorado por git): base de datos, socket, PID y logs.

```sh
OMABOT_ENGINE=fake scripts/dev.sh start
scripts/dev.sh status
( eval "$(scripts/dev.sh env)"; omabot status; omabot say "hola" )
scripts/dev.sh stop
```

| Orden | Qué hace |
| --- | --- |
| `start` (por defecto) | Compila daemon y CLI, arranca el daemon si no está y `tauri dev` (con `npm install` la primera vez). |
| `stop` / `restart` | Para los dos (el grupo de procesos entero) / para y arranca. |
| `status` | Qué está en marcha, PID y socket. |
| `env` | Imprime `OMABOT_DATA_DIR`, `OMABOT_SOCKET` y `PATH` para usar la CLI contra el daemon de desarrollo. |

| Variable | Por defecto | Para qué |
| --- | --- | --- |
| `OMABOT_ENGINE` | `claude` | Motor del daemon de desarrollo. Pon `fake` si no quieres usar Claude Code. |
| `OMABOT_VITE_PORT` | `1420` | Puerto de Vite si el 1420 está ocupado. |
| `OMABOT_DEV_WAIT` | `900` | Segundos máximos esperando a la ventana. |
| `OMABOT_DEV_WORKSPACE` | el de la ventana ancla | Workspace de Hyprland al que llevar la ventana. |
| `OMABOT_DEV_ANCHOR` | `herdr-app` | Clase de la ventana que marca ese workspace. |
| `RUST_LOG` | `info` | Verbosidad del daemon. |

El motor se fija al arrancar el daemon: para cambiarlo, `OMABOT_ENGINE=…
scripts/dev.sh restart`. Los fallos de arranque están en
`data/dev/logs/omabotd.log` y `data/dev/logs/tauri.log`. Sin Hyprland, la
ventana se queda donde aparezca. No borres `data/dev` como parte de una
comprobación: es el estado de tu entorno de desarrollo.

Más detalles: [núcleo y protocolo](nucleo.md) y [arquitectura de la app](app.md).

### Captura del tablero con motor falso

Usa una copia de trabajo desechable del PR, sin una instancia de desarrollo
previa ni complementos de forja. Desde esa copia, arranca en una sesión gráfica
con `OMABOT_ENGINE=fake scripts/dev.sh start` y para esa instancia con
`scripts/dev.sh stop`. Así se inicializa su base y se crea el bot principal.
Con la instancia de prueba parada, prepara las tarjetas ficticias en esa copia:

```sh
python3 - <<'PY'
import sqlite3, time, uuid
from pathlib import Path

uri = Path("data/dev/state/omabot.sqlite").resolve().as_uri() + "?mode=rw"
with sqlite3.connect(uri, uri=True) as db:
    db.create_function("omabot_index_text", 1, lambda text: text)
    bot, = db.execute("SELECT id FROM bots WHERE is_front = 1").fetchone()
    now = time.time_ns() // 1_000_000
    for n, (state, title) in enumerate([
        ("pending", "Preparar los ejemplos"), ("in_progress", "Escribir las pruebas"),
        ("in_review", "Revisar el manual"), ("changes_requested", "Ajustar el índice"),
        ("awaiting_merge", "Publicar el ejemplo"), ("merged", "Ordenar el glosario"),
    ], 1):
        db.execute("""INSERT INTO tasks
            (id, title, state, repo, issue_number, pr_number, assigned_bot_id, created_at_ms, updated_at_ms)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
            (str(uuid.uuid4()), title, state, "ejemplo/manual", n, n if n >= 3 else None, bot, now, now))
PY
OMABOT_ENGINE=fake scripts/dev.sh start
```

Abre «Tareas» en el carril y despliega «Terminadas». Sin conectar una forja
real, «Comprobaciones · Sin datos» es el resultado esperado. Toma la captura de la ventana
en ancho amplio y comprueba también el apilado en una ventana estrecha y el
foco al usar Tab. Adjunta la imagen al PR y para la instancia de prueba con
`scripts/dev.sh stop`.

## Prueba de escritorio de extremo a extremo (Linux)

La CI de escritorio ejecuta la app Tauri en WebKitGTK con un daemon real y el
motor `fake`. La prueba empieza en la guía de primer arranque, elige el motor
falso sin clave, pone nombre al bot principal, cambia la forma de la mascota y abre su chat.
Verifica que el chat muestra al menos dos prefijos crecientes en
streaming y la respuesta final completa. Se ejecuta por separado de
`scripts/check.sh` porque necesita un servidor gráfico virtual y WebDriver.

El job está preparado para ejecutar los tres escenarios (`streaming`, `states` y
`merge`) y guardar una captura de cada uno en el artefacto
`capturas-e2e-escritorio`, también si alguno falla. Necesita una imagen de CI con
las herramientas gráficas definidas en el Dockerfile de CI.
Si falta alguna, el job avisa con sus nombres y **omite los tres escenarios sin
fallar**: un job verde con ese aviso no los ha probado. Con la variable de
repositorio `OMABOT_CI_DESKTOP_E2E_REQUIRED` a `true`, esa falta pone el job en
rojo. Está apagada por defecto. Cuando la imagen publicada incluya las
herramientas, los tres escenarios se ejecutarán y un fallo pondrá el job en
rojo aunque `OMABOT_CI_DESKTOP_E2E_REQUIRED` siga apagada. Las líneas
«Escenario: …» y «Duración de …» distinguen una ejecución real de una omisión.

Queda construir y publicar la imagen descrita en el Dockerfile de CI
y cambiar `OMABOT_CI_OCI_IMAGE` al digest publicado en Gitea. Ese paso lo lleva
el integrador con la persona; los detalles están en la
guía de la imagen de CI.

Desde la raíz del worktree, con Python 3, DBus, Xvfb, xauth y WebKitWebDriver
(`webkit2gtk-driver` en Debian), ejecuta:

```sh
cargo install tauri-driver --locked --version 2.2.0
npm --prefix apps/desktop ci
npm --prefix apps/desktop run build
cargo build --locked -p omabotd -p omabot-desktop --features omabot-desktop/custom-protocol
dbus-run-session -- xvfb-run -a python3 apps/desktop/e2e/streaming.py
dbus-run-session -- xvfb-run -a python3 -B apps/desktop/e2e/streaming.py --scenario states
dbus-run-session -- xvfb-run -a python3 -B apps/desktop/e2e/streaming.py --scenario merge
```

La prueba usa sockets y datos bajo un directorio temporal privado. Lo elimina
después de confirmar el cierre del daemon, el driver y sus grupos de procesos,
sin reutilizar el daemon del usuario. Para probar solo el cierre y la limpieza, ejecuta
`python3 -B apps/desktop/e2e/test_fixture.py`. También comprueba la lógica de la
forja ficticia y la escritura de capturas, sin requerir WebDriver.

`states` observa la etiqueta accesible de la mascota y «Mensajes en cola».
El bot sigue figurando como trabajando mientras otro mensaje espera su turno.
`merge` usa solo una forja temporal en loopback: comprueba el número de PR y el
SHA corto que muestra la confirmación, el SHA completo que recibe la forja y el
rechazo si la cabecera cambia después de abrir la confirmación. No usa credenciales
ni una forja reales.

Al terminar, cada escenario guarda una captura con datos ficticios en
`target/desktop-e2e-artifacts/<escenario>.png`. Si falla con una sesión abierta,
intenta guardarla igualmente. Cambia el
directorio con `--artifacts`. Si faltan herramientas o binarios, el escenario
avisa de que se omitió y sale con código 77. No es un resultado aprobado.

Si ya hay un WebDriver usando los puertos
4444–4445, pasa `--port` con otro puerto inicial. Puedes indicar otro
directorio de binarios con `--bin-dir`.

## Piel Omarchy

En Linux, **Apariencia → Piel → Omarchy** aparece si se puede leer una paleta
con fondo, texto y acento válidos y contraste de texto de al menos 4,5:1.
La app busca `omarchy/current/theme/colors.toml` bajo `XDG_STATE_HOME`
(por defecto `~/.local/state`) y utiliza la ruta antigua bajo
`XDG_CONFIG_HOME` (por defecto `~/.config`) si no existe el directorio
de estado del tema. Puede seguir un enlace al tema activo. Para la fuente
lee, si existe, la familia normal de `alacritty.toml` del tema o la regla
de familia monospace que genera Omarchy en `fontconfig/fonts.conf`.
Si no reconoce la fuente, conserva la fuente habitual.

La app no modifica el tema ni cambia la piel guardada. Si se eligió Omarchy
y deja de haber una paleta válida, aplica Noche temporalmente y vuelve a
Omarchy si reaparece. La selección de otra piel no sigue el tema del sistema.
Al abrir Apariencia se comprueba la disponibilidad una vez. Solo la selección
Omarchy mantiene un monitor de directorios por eventos. Las lecturas se hacen
fuera del hilo de la interfaz y requieren `/proc/self/fd` para leer el archivo
regular ya verificado, sin abrir dispositivos ni tuberías.
