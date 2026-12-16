# Contribuir a omaBOT

El trabajo de un bot termina en una propuesta revisable. Integrar, desplegar y
reiniciar servicios en uso son decisiones humanas, no pasos de la automatización.

## Si eres una persona

Aquí contribuyen personas y bots con las mismas reglas. Esta sección es un punto de partida;
el detalle está en las siguientes.

- **Has encontrado un error o tienes una idea.** Abre una issue con la plantilla que
  corresponda. Quita antes tokens, datos personales y rutas de tu equipo de los registros.
- **Has encontrado una vulnerabilidad.** No abras una issue: sigue [SECURITY.md](SECURITY.md).
- **Quieres cambiar algo.** No hace falta que uses un bot:
  1. [Elige una issue](#elegir-una-issue) o abre una y espera a acordar el alcance antes de
     escribir mucho código.
  2. Prepara el equipo con [docs/desarrollo.md](docs/desarrollo.md). No necesitas cuentas ni
     claves de modelos: hay un motor falso para probar.
  3. [Trabaja en tu rama](#reclamarla-y-trabajar), `issue-<n>-<slug>`.
  4. [Pasa las comprobaciones](#commit-y-comprobaciones) y [abre el PR](#abrir-un-pr) en
     borrador. Si algo no te funciona, dilo en el PR.

Si te ayudas de un bot, revisa lo que propone antes de publicarlo: respondes tú de ello. Las
[prohibiciones](#prohibiciones) valen para todos y, al participar, aceptas el
[código de conducta](CODE_OF_CONDUCT.md).

## Elegir una issue

1. Empieza por issues abiertas con etiqueta `bot-ready`. No tomes las marcadas
   `en-curso`, `bloqueada` o `necesita-humano`.
2. Comprueba las dependencias enlazadas: todas deben estar cerradas y el cambio
   necesario disponible en `main`. Si no se puede comprobar, no elijas esa issue.
3. Ordena por `prio:` (P0 antes que P1, y así sucesivamente) y, a igual prioridad,
   de la más antigua a la más reciente. Si falta prioridad, deja la issue al final.

Si una persona asigna un trabajo concreto, respeta su alcance. Una asignación no
da permiso para ignorar bloqueos, tocar zonas reservadas ni cambiar el destino.

## Reclamarla y trabajar

- Vuelve a leer la issue justo antes de reclamarla. Si alguien la ha tomado,
  no edites su trabajo. Asígnatela y añade `en-curso` sin borrar otras etiquetas.
- Comenta el plan en 3–5 líneas: qué cambiarás, qué dejarás fuera y cómo lo
  comprobarás. Si hay un protocolo de reclamación más específico para esa tanda,
  sigue ese protocolo y conserva un plan separado si corresponde.
- Crea una rama propia desde `origin/main` actualizado. Los bots del
  proyecto no la eligen: omabotd crea `bot/<id-de-tarea>-<slug>` en el worktree
  de la tarea. Las personas y agentes externos usan `issue-<n>-<slug>`. Usa un worktree
  separado si varios agentes comparten el clon. No edites ramas ajenas.
- Antes de publicar, comprueba de nuevo que `main` no ha cambiado. Si cambia,
  integra la base actual en tu rama local y vuelve a ejecutar las comprobaciones.

## Commit y comprobaciones

Escribe el asunto en español, en imperativo. Mantén las fechas de autor y
committer en UTC y añade los trailers `Refs: #N`, `Bot: <nombre>` y
`Engine: <motor/modelo>`. No uses datos personales como identidad del bot.

Comprueba el cambio desde un checkout limpio. Consulta [docs/nucleo.md](docs/nucleo.md)
para las convenciones del daemon. Los controles Rust del workspace son:

```sh
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo test --workspace
```

Para frontend, ejecuta además `npm ci`, `npm run check` y `npm run build`
en `apps/desktop`.

`bash scripts/check.sh` ejecuta todo lo anterior en orden, en un entorno limpio
(motor falso, llavero en memoria) y con un único código de salida. Es el mismo
control que pasa el daemon tras cada turno de un bot programador. Para
preparar una máquina o contenedor limpio, consulta
[docs/desarrollo-reproducible.md](docs/desarrollo-reproducible.md).
Simula los motores y usa datos ficticios para pruebas de integración.
Guía de paquetes y arranque en Arch/Omarchy: [docs/desarrollo.md](docs/desarrollo.md).

### Hooks locales (optativos)

```sh
bash scripts/install-hooks.sh              # --desinstalar para quitarlos
```

Activa `.githooks` en el clon y en todos sus worktrees (también los de los
bots). `pre-commit` rechaza secretos en lo preparado (Gitleaks) y código Rust
sin formatear (`cargo fmt --check` sobre el índice). `pre-push` lanza
`scripts/check.sh --rapido`, salvo en ramas `bot/*`, que omabotd ya comprueba.
Requiere Gitleaks (`scripts/setup-dev.sh` lo instala). Detalles en
[docs/desarrollo.md](docs/desarrollo.md#hooks-de-git-optativos).

### Qué pasa la CI en cada PR

Un PR que solo cambia documentación o la parte web de la app no espera a las pruebas
largas de Rust. La CI se ejecuta en la forja de desarrollo.

### Dependencias y licencias

`scripts/check.sh` y la CI comprueban la edad de las versiones nuevas de Cargo y npm
(7 días por defecto, ver [la política](docs/actualizaciones-dependencias.md#edad-mínima-de-versiones-nuevas-347)).
La CI también pasa `cargo deny check` (licencias, orígenes y avisos RustSec según
[deny.toml](deny.toml)) y `node scripts/licencias-npm.mjs` (licencias del
lockfile de la app). Solo licencias permisivas compatibles con Apache-2.0; una
excepción va por crate o paquete, con su motivo, en esos ficheros. Las
actualizaciones automáticas (Renovate, aún inactivo) están en
[docs/actualizaciones-dependencias.md](docs/actualizaciones-dependencias.md).
Las decisiones de arquitectura ya tomadas están en [docs/adr/](docs/adr/):
no las reabras sin proponer un ADR que las sustituya.

## Abrir un PR

- Usa el destino `main` del repositorio de desarrollo en Gitea. No publiques una rama o
  un PR para saltarte un gate local que no se puede ejecutar.
- Abre en borrador mientras la comprobación o revisión no esté lista. Pasa a
  listo solo cuando las comprobaciones correspondientes sean verdes y quede
  descrito el alcance.
- Usa la plantilla de PR, con `Closes #N` (o `Refs: #N` si es un corte parcial y la issue sigue abierta),
  los cambios, la salida saneada de las pruebas, las limitaciones y el checklist.
- Si no puedes cubrir un criterio, explica qué falta y cómo comprobarlo.
  No marques como realizada una prueba pendiente.

## Cuándo parar y pedir una decisión

Comenta el bloqueo con lo que ya comprobaste, la decisión necesaria y las opciones.
Quita `en-curso` y añade `necesita-humano` sin tocar otras etiquetas. No te
adjudiques la decisión ni reclames otra issue para esquivar ese límite.

## Prohibiciones

- No fusiones PR, no hagas push a `main`, no hagas force push a `main` ni
  reescribas ramas ajenas.
- No reinicies ni despliegues el daemon en uso. Prueba en una instancia
  temporal, con el motor falso y un socket distinto.
- No añadas secretos, datos personales ni rutas reales de usuario. Sanea los
  registros antes de adjuntarlos.
- No copies código ni recursos sin comprobar su licencia y registrar la
  procedencia en [docs/procedencia.md](docs/procedencia.md). No se permite
  copiar código ni recursos de openbot.run.

## Ejemplo completo (ficticio)

Issue ficticia #9001. Rama: `issue-9001-guia-de-pruebas`.

```text
Añade ejemplos de pruebas aisladas

Documenta cómo usar un socket temporal con el motor falso.

Refs: #9001
Bot: documentador
Engine: simulado/fake
```

Cuerpo ilustrativo. Sustituye el espacio de salida por el resultado real y
marca únicamente lo que hayas comprobado:

```markdown
## Issue

Closes #9001

## Qué cambia

Añade un ejemplo de ejecución con socket temporal y motor falso.

## Verificación

Salida real saneada de build, clippy, fmt y test: <pegar resultados aquí>

- [x] Issue enlazada con Closes #9001.
- [ ] Pruebas añadidas o actualizadas, o motivo explicado.
- [ ] cargo build --workspace en verde.
- [ ] cargo clippy --workspace --all-targets -- -D warnings en verde.
- [ ] cargo fmt --all -- --check en verde.
- [ ] cargo test --workspace en verde.
- [x] Documentación actualizada.
- [ ] Procedencia anotada si se adaptó código de terceros.
- [ ] Sin secretos ni datos personales.
- [ ] Capturas o vídeo saneados si el cambio afecta a la interfaz.

Sin cambios de interfaz ni código copiado. No se toca el daemon en uso.
```
