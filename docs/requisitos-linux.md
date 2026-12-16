# Requisitos de omaBOT en Linux

`scripts/entorno-linux.sh` comprueba si un equipo puede instalar omaBOT y, si falta algo,
enseña la orden de su distribución. Solo lee: no instala nada, no usa `sudo` y no arranca
servicios.

```sh
scripts/entorno-linux.sh          # para el paquete ya compilado
scripts/entorno-linux.sh --build  # para compilar desde el código
```

Termina con 0 si no falta nada y con 1 si falta algo. `install.sh` lo ejecuta antes de empezar y,
si falta algo, enseña el mismo texto y se detiene sin cambiar nada. El paquete lo incluye en
`scripts/`.

## Tres problemas distintos

| Qué pasa | Qué significa | Qué hacer |
| --- | --- | --- |
| glibc anterior a 2.34, o musl (Alpine) | El programa no es compatible con la biblioteca base del sistema | Usar una distribución más reciente, con glibc. Instalar paquetes no lo arregla |
| Falta una biblioteca | El sistema es compatible, pero le falta un paquete | Copiar la orden que enseña el ayudante |
| No responde el servicio de usuario | No falta ningún paquete | Abrir la terminal en la sesión gráfica, sin `sudo` ni `su`. Si el sistema no usa systemd, omaBOT no puede arrancar como servicio |

El paquete publicado es para Linux x86_64 con glibc 2.34 o posterior. Al compilar desde el
código, el programa se adapta a la glibc del equipo. Compilar sobre musl no está probado.

## Qué necesita el paquete ya compilado

| Biblioteca | Debian y Ubuntu | Fedora | openSUSE | Arch y Omarchy |
| --- | --- | --- | --- | --- |
| `libwebkit2gtk-4.1.so.0` y `libjavascriptcoregtk-4.1.so.0` | `libwebkit2gtk-4.1-0` | `webkit2gtk4.1` | `libwebkit2gtk-4_1-0` | `webkit2gtk-4.1` |
| `libgtk-3.so.0` | `libgtk-3-0` | `gtk3` | `libgtk-3-0` | `gtk3` |
| `libsoup-3.0.so.0` | `libsoup-3.0-0` | `libsoup3` | `libsoup-3_0-0` | `libsoup3` |
| `libdbus-1.so.3` | `libdbus-1-3` | `dbus-libs` | `libdbus-1-3` | `dbus` |
| `libayatana-appindicator3.so.1` | `libayatana-appindicator3-1` | `libayatana-appindicator-gtk3` | `libayatana-appindicator3-1` | `libayatana-appindicator` |

Son paquetes de ejecución: no hacen falta los que terminan en `-dev` o `-devel`. WebKitGTK
4.0 y 6.0 no sustituyen a la 4.1. El instalador usa además `python3`, `flock`, `timeout` y
`ldconfig`.

La lista sale de `readelf -d` sobre los tres programas. La biblioteca de la bandeja no
aparece ahí porque se carga al arrancar (`libappindicator-sys`), pero sin ella la ventana
falla. `libssl` y `librsvg` no figuran: omaBOT usa rustls y ningún programa enlaza con ellas.

## Qué necesita `--build`

Un compilador de C, `pkg-config`, los ficheros de desarrollo de `webkit2gtk-4.1`, `gtk+-3.0`,
`libsoup-3.0` y `dbus-1`, Rust con rustup y Node.js 20.19, 22.12 o posterior (lo exige Vite 7).
El ayudante remite a <https://nodejs.org/en/download> en Debian y Ubuntu, porque Debian 12,
Ubuntu 22.04 y Ubuntu 24.04 traen un Node anterior, y a <https://rustup.rs> fuera de Arch.

### Si falla la comprobación de npm o Cargo

El paquete precompilado omite ambas consultas. Puedes comprobar sus requisitos con
`scripts/entorno-linux.sh --sin-servicio`. Solo para compilar, ejecuta desde la raíz del código
`scripts/entorno-linux.sh --build --sin-servicio`. En ambos casos se omite la consulta al
servicio de usuario. Ninguna de las dos órdenes instala paquetes.

- Si pide «Node.js 20.19, 22.12 o posterior, con npm» o «Rust, con cargo y rustc»,
  comprueba cada pareja con `command -v node npm` y `command -v cargo rustc`.
  Si falta una ruta, revisa primero el PATH de esa terminal. Para herramientas ausentes,
  Omarchy propone `nodejs npm` y `rustup`, Fedora propone `nodejs nodejs-npm` y remite a
  rustup, y Debian remite a Node.js y rustup. Las sugerencias de paquetes dependen de
  que se reconozca el gestor.
- «npm operativo (falló npm --version)» indica que se encontró npm y Node.js ya pasó
  el control de versión. Comprueba que pertenecen a la misma instalación activa.
- «Cargo operativo (falló cargo --version)» indica que se encontraron cargo y rustc.
  Comprueba que está disponible la versión fijada en `rust-toolchain.toml`.

Para ver el error de la herramienta afectada sin pedir actualizaciones ni descargar
una cadena de Rust, usa la línea correspondiente en esa misma carpeta.

```sh
npm_config_offline=true npm_config_update_notifier=false npm_config_logs_max=0 npm --version
RUSTUP_AUTO_INSTALL=0 CARGO_NET_OFFLINE=true cargo --version
```

Si falla la consulta, corrige primero el error que muestra y repite la comprobación de
compilación. El fallo por sí solo no justifica reinstalar paquetes.

## Cómo reconoce la distribución

Lee `ID` de `/etc/os-release` como texto, sin ejecutarlo. `ID_LIKE` es solo una pista: si la
usa, avisa de que algún nombre puede cambiar. No ofrece orden en RHEL y derivadas, en sistemas
de base inmutable (SteamOS, MicroOS, Fedora Atomic), si no reconoce el sistema o si el gestor
esperado no está en el `PATH` o no tiene permiso de ejecución. El ayudante no ejecuta el
gestor ni comprueba sus repositorios.

Si no aparece una orden, busca los elementos de la lista en los paquetes de tu distribución.
Para compilar, si falta `webkit2gtk-4.1`, instala los ficheros de desarrollo de WebKitGTK 4.1
y repite `scripts/entorno-linux.sh --build`. Si ya tienes todos los requisitos, puedes
continuar aunque no haya gestor.

## Comprobaciones hechas (2026-12-11)

En contenedores limpios se ejecutó el ayudante, se instaló de verdad la orden de ejecución que
sugería y se repitió: todos pasaron a «No falta nada». La orden de `--build` se resolvió contra
los repositorios en modo simulado, sin instalar ni compilar.

| Sistema | glibc | Ejecución | `--build` |
| --- | --- | --- | --- |
| Ubuntu 22.04, 24.04 y 26.04 | 2.35, 2.39 y 2.43 | instalada | simulada |
| Debian 12 y 13 | 2.36 y 2.41 | instalada | simulada |
| Fedora 43 y 45 | 2.42 y 2.44 | instalada | simulada |
| openSUSE Leap 15.6, Leap 16.0 y Tumbleweed | 2.38, 2.40 y 2.44 | instalada | simulada |
| Arch | 2.44 | instalada | simulada |
| Debian 11 | 2.31 | rechazada por glibc antigua | no hay WebKitGTK 4.1 |
| Alpine 3.22 | musl | rechazada por musl | no probado |

En Ubuntu 26.04 y Fedora 43 limpios se probó además un paquete hecho con `release.py` y programas
ficticios, con un usuario normal. `./install.sh --yes` enseñó la orden de `apt` o `dnf` y no creó
nada. Tras instalarla, avisó de que systemd no había arrancado el contenedor, y
`--sin-servicio` preparó los programas.

El integrador lo probó aparte en equipos con escritorio. Ubuntu 26.04 instaló a la primera. Fedora
Workstation 43 revertía la instalación por un ajuste general de systemd; con el arreglo aplicado
allí, instaló, arrancó, quedó habilitado y una segunda instalación dijo que estaba al día.

Después se ensayó el arreglo en un contenedor de Fedora 45 arrancado con su propio systemd 262, con
el daemon y la CLI reales y una aplicación de escritorio ficticia. Con el ajuste de Fedora instaló,
quedó habilitado, dijo que estaba al día y actualizó a otra compilación. Con otro ajuste general
que vaciaba las condiciones se detuvo sin parar el servicio, y con uno ajeno en `/etc` lo nombró y
no cambió nada.

Los contenedores no prueban la ventana ni la bandeja, y los limpios tampoco el servicio. Eso se comprueba en
un equipo o una máquina virtual con sesión gráfica:

1. En Ubuntu y en Fedora recién instalados, ejecuta `./install.sh` en el paquete descomprimido.
   Debe nombrar el sistema, ofrecer `apt` o `dnf` y no mencionar Omarchy ni `pacman`.
2. Copia la orden, instálala y repite. Debe pedir confirmación, instalar y decir que el servicio
   responde. Abre omaBOT desde el lanzador y comprueba la ventana y el icono de la bandeja.
3. Entra con `su - USUARIO` desde otra cuenta y ejecuta `scripts/entorno-linux.sh`. Si los servicios de
   ese usuario no responden, debe pedir una terminal de la sesión gráfica.

### Órdenes de `install.sh` en Ubuntu 26.04

Ubuntu 26.04.1 usa uutils 0.10.0 (coreutils escritas en Rust) para `stat`, `timeout`,
`sha256sum`, `install`, `mktemp`, `ln`, `od`, `tr`, `readlink` y `head`. `df`, `mv` y `cp` siguen
siendo GNU 9.7; `awk` es mawk 1.3.4. Se comparó cada orden con su versión GNU, que la imagen
incluye con el prefijo `gnu`, sobre los mismos ficheros.

| Orden | Resultado en uutils |
| --- | --- |
| `stat -Lc` y `stat -c` con `%d:%i`, `%d:%i:%F`, `%a` y `%s` | Igual que GNU en fichero normal, vacío, con espacios, con salto de línea, con guion inicial, carpeta, FIFO, dispositivo (solo `%d:%i:%F`), enlace, enlace roto y ruta ausente |
| `readlink`, `sha256sum` por la entrada, `od \| tr`, `head -n 1` | Igual |
| `mktemp`, `mkdir -m 700`, `install -m 755`, `ln`, `ln -T`, `chmod`, `sync`, `rmdir`, `rm -rf` | Mismo resultado y permisos |
| `timeout --kill-after=…` | Igual, también si la orden vigilada tiene procesos hijos |
| `timeout --signal=KILL 3s` | **Distinto.** Termina con 124 en vez de 137, que `install.sh` ya admite. Pero solo mata el proceso directo: un hijo con la salida abierta alarga la espera de `$(…)` (12 s en la prueba, en vez de 3) |
| `timeout` con una orden que no existe | **Distinto.** Mismo código, 127, pero otro texto: `failed to execute process`. `install.sh` busca el de GNU para saber que falta `systemctl` |

Las dos diferencias afectaban a `--uninstall`, no a la instalación. Por eso `install.sh` usa
`--kill-after=1s 3s` en lugar de `--signal=KILL 3s` y reconoce también el texto de uutils. Con las
órdenes de la imagen pasan `test_install.sh` (32 comprobaciones) y `test_install_package.sh`.

Límites: las baterías usan programas y `systemctl` simulados dentro de un contenedor. Falta
instalar, actualizar y retirar un paquete con los programas reales en un Ubuntu 26.04 con sesión
gráfica.

### Conformidad de los motores

`tests/conformidad.rs` crea ejecutables falsos en `TMPDIR`, y omaBOT rechaza los que están dentro
de un repositorio Git. En el worktree de un bot fallan por eso cinco pruebas: `conformidad_claude`,
`conformidad_codex`, `conformidad_codex_app`, `conformidad_grok` y
`engine_processes_get_a_minimal_environment`. `/tmp` tampoco sirve si el aislamiento del bot deja
ahí un marcador `.git`. El mismo binario, compilado desde `d0b2df94`, pasa las 11 pruebas con
`TMPDIR` en una carpeta nueva de `/var/tmp`, fuera de Git: es un fallo del entorno, no una
regresión.

## Motores

La guía solo enseña una orden si sus herramientas están en el equipo: el instalador de Omarchy;
npm, si también está `node` y puede instalar sin permisos de administrador; o el instalador oficial del proveedor, si
hay `curl`. Si no, dice qué instalar antes. omaBOT no ejecuta ninguna.

| Motor | Instalador oficial | Fuente |
| --- | --- | --- |
| Claude Code | `curl -fsSL https://claude.ai/install.sh \| bash` | <https://code.claude.com/docs/en/setup> |
| Codex | `curl -fsSL https://chatgpt.com/codex/install.sh \| sh` | <https://github.com/openai/codex> |
| Grok Build | `curl -fsSL https://x.ai/cli/unified/install.sh \| bash` | <https://docs.x.ai/build/overview> |
| Hermes | `curl -fsSL https://hermes-agent.nousresearch.com/install.sh \| bash` | <https://github.com/NousResearch/hermes-agent> |

Solo figuran órdenes que documenta el propio proveedor. Si un motor no tiene una clara y
aplicable, la guía enlaza a su página y no enseña ninguna.

Grok Build pide glibc 2.28 o posterior y no admite musl. El README de Hermes da la misma orden
para cualquier Linux; su instalador, publicado también en ese repositorio, se detiene si falta
`git` y puede pedir la contraseña para instalar libatomic. Ninguno de estos instaladores se ha ejecutado aquí.
