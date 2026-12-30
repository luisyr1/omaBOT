# omaBOT

omaBOT es un equipo de bots para Omarchy. Hablas con un bot principal, al que tú pones nombre (de serie, Coordi), que puede repartir encargos entre los demás bots de tu equipo. La aplicación de escritorio sirve para conversar con ellos y seguir su trabajo.

omaBOT es un proyecto independiente: no es un producto oficial de Omarchy ni está respaldado por sus autores.

## Instalar y empezar

> **Versión alfa.** Sirve para probar, no para trabajo importante: puede fallar y cambiar sin aviso. Los bots se ejecutan con tu usuario y pueden leer y cambiar tus ficheros. Lee antes los [límites de seguridad](SECURITY.md#lo-que-omabot-no-garantiza). Es un proyecto independiente, sin relación oficial con Omarchy.
>
> **Solo si usas el paquete ya hecho 0.1.0-alpha.1:** lleva `zbus` 6.6.0, con dos avisos de seguridad de gravedad media ([RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html) y [RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740.html)). Otro programa de tu mismo ordenador puede cortar la conexión de omaBOT con el llavero y los avisos, o hacer que gaste mucha memoria; no se conoce que exponga tus datos. El código ya usa la versión corregida, la 6.10.0: si lo compilas en tu equipo, no te afecta.
>
> **Fallo conocido (28 de diciembre de 2026):** el autor de `field-offset` ha retirado la versión 0.3.6, que usa la ventana en Linux, sin explicar el motivo. La parte que sabemos afectada sirve para plantillas de ventana que omaBOT no usa. Pasaremos a la 0.3.8 a partir del 3 de enero, al cumplir los mismos siete días de espera.

Funciona en Linux x86_64 con escritorio y systemd. Necesitas al menos una IA, por ejemplo Claude Code o Codex con la sesión iniciada. Puedes instalar el paquete ya hecho o compilarlo en tu equipo.

**Sin compilar:** descarga la [versión 0.1.0-alpha.1](https://github.com/luisyr1/omaBOT/releases/tag/v0.1.0-alpha.1) y sigue los pasos que trae. El servicio se ha probado en Ubuntu 24.04; el paquete, sin el servicio, en Arch, Debian 12 y Fedora.

**Compilando, con un agente**, pégale esto:

> Clona https://github.com/luisyr1/omaBOT e instala omaBOT en mi equipo siguiendo docs/instalar-con-agente.md. Pídeme permiso antes de instalar paquetes del sistema.

**Compilando, a mano:**

```sh
git clone https://github.com/luisyr1/omaBOT.git
cd omaBOT
scripts/entorno-linux.sh --build   # solo comprueba los requisitos
scripts/install.sh --build         # compila, enseña el plan y pide confirmación
```

Sigue la [guía de instalación y primer encargo](docs/instalar.md). Para hacer tu primer encargo no necesitas seguir los pasos de «Desarrollo» ni conectar una forja como Gitea o GitHub.

En Arch/Omarchy también puedes instalar el paquete de desarrollo desde una copia del repositorio; consulta la [guía de instalación del paquete](packaging/arch/README.md).

## Desarrollo

Este repositorio contiene el código fuente de omaBOT. La app y la CLI son clientes del daemon `omabotd`, que conserva el estado del equipo y atiende sus mensajes.

- Cómo contribuir y revisar cambios: [CONTRIBUTING.md](CONTRIBUTING.md). Si eres una persona que quiere contribuir, empieza [por aquí](CONTRIBUTING.md#si-eres-una-persona).
- Código de conducta: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
- Vulnerabilidades y límites de seguridad: [SECURITY.md](SECURITY.md).
- Visión y arquitectura: [docs/vision.md](docs/vision.md) y [docs/nucleo.md](docs/nucleo.md).
- Herramientas de los bots (servidor MCP interno): [docs/herramientas.md](docs/herramientas.md).
- Licencias de terceros y procedencia del código: [docs/procedencia.md](docs/procedencia.md).

### Probar el núcleo

```sh
cargo build --release
./target/release/omabotd &            # motor falso por defecto; OMABOT_ENGINE=claude para Claude Code
./target/release/omabot status
./target/release/omabot say "hola"    # la respuesta llega en streaming
./target/release/omabot watch         # estados de las mascotas y mensajes en directo
./target/release/omabot tasks         # tablero de tareas del equipo
./target/release/omabot worktrees     # worktrees de las tareas; `worktrees prune --apply` los limpia
./target/release/omabot disco         # espacio libre y lo que ocupa; `disco liberar` borra lo cerrado tras confirmar
./target/release/omabot procesos      # lo que dejaron vivo los bots; `procesos parar --restos` lo para
./target/release/omabot notas TAREA diff  # diff de una tarea; `notas TAREA nueva ruta:línea texto` y `enviar` al bot
./target/release/omabot merge TAREA   # PR listo de una tarea: resumen, CI y «Aprobar merge» con confirmación
./target/release/omabot questions     # preguntas de los bots; responde con `omabot answer ID TEXTO`
./target/release/omabot bandeja       # lo que te necesita (preguntas, aprobaciones, PR listos, errores) y no leídos
./target/release/omabot cancel Coordi  # para el turno en curso de un bot (y mata los procesos de su motor)
./target/release/omabot parar Coordi  # lo para en cascada (lo que encargó también); `parar --todo` para a todos y pausa las rutinas hasta `omabot reanudar`
./target/release/omabot retomar TAREA  # retoma una tarea parada donde se quedó
./target/release/omabot terminal Coordi  # abre su sesión del motor aquí; al salir se la devuelve
./target/release/omabot front --coordination Agenda  # cambia de bot principal (atiende #general)
```

Detalles del protocolo y variables de entorno: [docs/nucleo.md](docs/nucleo.md).

### CLI para integración continua

Usa `omabot run --wait` para esperar al bot y sus delegaciones, o `omabot team apply` para comparar y aplicar un equipo TOML. Consulta [la guía de CI](docs/cli-ci.md) para el JSONL, el simulacro y los códigos de salida.

### Diagnóstico y fallos, sin telemetría

```sh
./target/release/omabot doctor        # ✓/!/✗ por comprobación, con cómo arreglarlo; --json para la app
./target/release/omabot bugreport     # informe local para revisar y, si quieres, adjuntar a una issue
```

omaBOT no tiene telemetría: no envía diagnósticos, informes de fallo ni estadísticas a ningún servidor. `omabot bugreport` y los informes de pánico (`$XDG_STATE_HOME/omabot/crashes/`) se quedan en tu máquina, redactados; compartirlos es decisión tuya. Ver [docs/logging.md](docs/logging.md).

### App de escritorio

```sh
scripts/dev.sh          # omabotd de desarrollo + app Tauri con recarga en caliente
scripts/dev.sh stop
```

Cómo funciona y cómo está hecha: [docs/app.md](docs/app.md).

#### Atajo de Hyprland

`omabot rapido` abre (o cierra) el chat rápido: una ventanita para hablar con el Coordinador sin salir de lo que estás haciendo. Enlázalo a una tecla; omaBOT no toca tu configuración. En Omarchy (`~/.config/hypr/bindings.lua`):

```lua
o.bind("SUPER + B", "omaBOT rápido", "omabot rapido")
```

En un `hyprland.conf` clásico: `bind = SUPER, B, exec, omabot rapido`. Reglas de ventana, enlaces `omabot://` y cómo probarlo: «Chat rápido» en [docs/app.md](docs/app.md).

#### Tu bot en la barra de Omarchy

Un complemento opcional enseña el estado de tu bot principal y lo que te espera en la barra del shell. Cómo ponerlo y quitarlo: [docs/barra-omarchy.md](docs/barra-omarchy.md).

### Servicio de usuario

`omabot service install` instala la unidad systemd de omabotd y `omabot service enable --ahora` la activa y la arranca. Qué restringe, qué deja fuera y cómo quitarla: [docs/servicio.md](docs/servicio.md).

### Licencia

Apache-2.0: texto completo en [LICENSE](LICENSE) y atribuciones en [NOTICE](NOTICE). Procedencia del código y de las ideas de terceros: [docs/procedencia.md](docs/procedencia.md).
