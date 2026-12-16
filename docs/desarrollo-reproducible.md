# Desarrollo reproducible sin sesión de escritorio

La imagen usa **Ubuntu 24.04 LTS** porque tiene GTK3, WebKitGTK 4.1, librsvg y
libsoup3 empaquetados para Tauri 2. No depende de Hyprland. Incluye Rust 1.100.1
(edición 2024, rustfmt y Clippy), Node 26.12.0 con npm, Gitleaks 8.30.1 y
Cargo Deny 0.19.6 y Python 3 para el control de edad de dependencias. Las versiones de herramientas están fijadas y las descargas
de los binarios se comprueban con SHA-256. Los paquetes de Ubuntu siguen
recibiendo revisiones de seguridad de la LTS. No se monta el llavero ni hace
falta instalar CLIs de modelos.

## Dev Container

Abre el repositorio en un cliente que admita Dev Containers y elige
«Reabrir en contenedor». La configuración ejecuta el desarrollo como usuario no
privilegiado. La construcción instala paquetes del sistema dentro de la imagen,
no en el anfitrión. No actives reenvío de agentes SSH ni montes credenciales.

Para comprobar una revisión limpia con Docker sin montar tu directorio personal:

```sh
docker build -f .devcontainer/Dockerfile -t omabot-dev .
git archive HEAD | docker run --rm -i --cap-drop=ALL \
  --security-opt=no-new-privileges omabot-dev \
  bash -c 'tar -xf - && bash scripts/check.sh'
```

El segundo comando prueba el commit seleccionado, no cambios sin confirmar.
El archivo no contiene `.git`, por lo que este ejemplo no comprueba el diff de edad de
dependencias. Para ese control usa un checkout con `origin/main`.
La primera ejecución necesita acceso a las distribuciones oficiales y a los
registros públicos de dependencias. El repositorio debe tener sus lockfiles.

## Linux sin Docker

En Debian/Ubuntu o en una instalación Arch al día, ejecuta:

```sh
bash scripts/setup-dev.sh
bash scripts/check.sh
```

El instalador usa `sudo` solo para los paquetes del sistema. Las herramientas
se guardan en un prefijo del usuario y no cambian su toolchain predeterminado,
sus archivos de inicio ni el inicio de servicios. Repetirlo reutiliza las
versiones ya instaladas. Si los paquetes ya se prepararon, puedes instalar
solo las herramientas con `bash scripts/setup-dev.sh --sin-sistema`.
En Arch actualiza la instalación por separado. El script no hace una
actualización parcial con `pacman -Sy`.

## Control único para CI, revisores y bots

`scripts/check.sh` comprueba la versión de Rust, el formato, instala las
dependencias de escritorio con el lockfile, pasa el control de tipos de Svelte
y la compilación de Vite (Tauri necesita `apps/desktop/dist` para compilar),
compila el workspace, aplica Clippy con avisos como errores y ejecuta los tests
Rust. Devuelve 0 solo si pasan todos los pasos e imprime la duración de cada
uno. El CI puede llamarlo después de preparar las bibliotecas nativas e
instalar los toolchains. Los jobs de Gitleaks y Cargo Deny conservan sus
propios alcances (historial y dependencias, respectivamente). Para Cargo Deny
en local: `cargo deny --locked check` con el binario que instala este script.

### Dónde busca las herramientas

Funciona igual en el devcontainer, en la CI y en una máquina de desarrollo sin
`setup-dev.sh`:

1. Si `CARGO_HOME`/`RUSTUP_HOME` están definidas, las usa.
2. Si existe el prefijo de `setup-dev.sh` (`~/.local/share/omabot-dev`), usa
   su Cargo, rustup y Node.
3. Si no, usa el Rust del usuario (rustup en `~/.rustup` o el paquete del
   sistema) con un `CARGO_HOME` propio en `~/.cache/omabot-check/cargo`. Así
   nunca lee el `credentials.toml` ni el `config.toml` personales de
   `~/.cargo`, y el registro de crates se descarga una sola vez.

Si el `CARGO_HOME` elegido contiene credenciales, el script se niega a
ejecutarse. La caché de npm vive en `~/.cache/omabot-check/npm`. Rust debe ser
exactamente la versión de `rust-toolchain.toml` (con rustup se selecciona con
`RUSTUP_TOOLCHAIN`) y Node, la 26.

### Modo rápido

`bash scripts/check.sh --rapido` (o `OMABOT_CHECK_FAST=1`) omite `npm ci`,
`npm run check` y `npm run build` cuando `apps/desktop` no cambia respecto a
`origin/main` (commits, cambios sin confirmar o archivos nuevos) y ya existe
`apps/desktop/dist`. Rust se comprueba siempre entero. El daemon lo usa tras
cada turno de un bot programador, con un plazo de 30 minutos. Para revisar un
PR o en la CI, usa el modo completo.

### Aislamiento

Los controles se ejecutan sin variables de cuentas ni configuración global de
Git/npm, con `HOME`, datos y socket temporales, `OMABOT_ENGINE=fake` y
`OMABOT_SECRETS=memory`. No comprueban una ventana real, un llavero de sesión
ni motores instalados. Las CLI `claude`, `codex`, `grok`, `ollama` e `hyprctl`
quedan tapadas por dobles que fallan, para no ejecutar nunca una real que esté
en el `PATH`. Las pruebas de procesos usan dobles locales y los tests HTTP,
servidores de bucle local. La compilación de Tauri sí requiere bibliotecas de
desarrollo aunque no arranque una ventana. No es un sandbox: los tests y los
`build.rs` corren con el usuario que lanza el script.

La guía general de contribución se mantiene en #11. Esta página describe solo
el entorno limpio y sus controles, sin sustituir sus reglas de trabajo.
