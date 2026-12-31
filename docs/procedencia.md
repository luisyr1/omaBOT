# Procedencia del código y licencias

Regla: antes de copiar o adaptar código de terceros, anotarlo aquí con la licencia y el commit de origen.

| Origen | Licencia | ¿Se puede copiar? | Uso |
|---|---|---|---|
| xai-org/grok-build | Apache-2.0 | Sí, manteniendo el copyright y el NOTICE | crates `ptyctl`, `xai-acp-lib`, `fast-worktree`, `sandbox`, `permission-rules`; diseño de las herramientas `bot_*` |
| elie222/rakazo | Apache-2.0 | Sí, con atribución | diseño de rutinas y sandboxes |
| OpenMausBot | Apache-2.0 (salvo `enterprise/`) | Sí, excepto `enterprise/` | diseño de drivers de motores y del broker de permisos |
| CopilotKit OpenBot | MIT | Sí | diseño de la pasarela de auditoría |
| [NousResearch/hermes-agent](https://github.com/NousResearch/hermes-agent) | MIT | Sí, manteniendo el copyright y el aviso de licencia | skills, prompts y catálogos; ideas de gateway, cron y aprobaciones |
| [stablyai/orca](https://github.com/stablyai/orca) | MIT | Sí, manteniendo el aviso de licencia | solo ideas para las rutinas (#145, #147): precomprobación, esperas de un solo uso con plazo y sucesos de CI; y para las notas por línea sobre el diff (#311): mandarlas en lote al bot y marcar las desfasadas; no se ha copiado código |
| nightly-labs/openbot (openbot.run) | PolyForm Noncommercial 1.0.0 | **NO** | solo inspiración de producto y UX; no copiar código ni assets |

Dependencias (crates, no código copiado): `croner` (MIT) para las expresiones cron de las
rutinas (#146) y `jiff` (MIT o Unlicense, ya venía en el árbol) para las zonas horarias.
La CLI reutiliza `semver` 1 (MIT o Apache-2.0) para validar la versión del origen
de actualización (#795) sin ejecutar Cargo sobre el repositorio consultado.
`printpdf` 0.13.1 (MIT AND BSD-3-Clause) genera los informes PDF de oficina (#1276). Usa la fuente PDF estándar
Helvetica, que proporciona el visor y no requiere distribuir ni incrustar archivos de fuente.

Benchmarks de CI (#107): [`criterion` 0.8.2](https://crates.io/crates/criterion/0.8.2)
(Apache-2.0 o MIT) se usa solo como dependencia de desarrollo de `omabot-proto` y
`omabot-store` para medir serialización, inserciones y consultas. [`hyperfine`](https://github.com/sharkdp/hyperfine)
(Apache-2.0 o MIT) se instala como herramienta del runner para medir arranque y CLI;
no se distribuye con omaBOT. No se copia ni adapta código de estas herramientas.

Piel Omarchy (#89) usa como dependencias directas de la app crates que ya estaban
en el lockfile. `gio` 0.18 (MIT) vigila directorios con el monitor nativo de GLib,
`toml` 0.8 (MIT o Apache-2.0) analiza archivos sin un parser propio, y `libc`
(MIT o Apache-2.0) habilita `O_PATH` para comprobar el destino antes de abrirlo
para lectura. No se distribuyen fuentes ni archivos de tema de Omarchy.

Navegador (#206): Chromium es un ejecutable del sistema (BSD-3-Clause y licencias de
sus componentes), no se incluye en omaBOT. Se implementa un cliente propio del
[protocolo CDP](https://chromedevtools.github.io/devtools-protocol/) sobre tuberías
y se reutilizan `reqwest` y `base64`; no se añaden crates. `unshare` de util-linux
(ejecutable del sistema, GPL-2.0-or-later) aísla la red de Chromium. Perfiles de agente y
acciones de navegador son ideas de Grok Bot, OpenBot, OpenClaw y Hermes Agent.
No se ha copiado código ni recursos. Para el traspaso de navegador (#207), OpenBot de
CopilotKit y Grok Bot sirven solo de inspiración funcional. La gestión de tarjetas,
procesos y perfiles es propia.

Licencias de dependencias: `deny.toml` (Cargo) y `scripts/licencias-npm.mjs` (npm) fijan las
admitidas y las excepciones por paquete, y la CI las comprueba. Hoy: MPL-2.0 sin modificar para
`option-ext` y los crates de Servo que arrastra Tauri, `Apache-2.0 WITH LLVM-exception` para
`target-lexicon`, CDLA-Permissive-2.0 para los certificados de `webpki-roots` y OFL-1.1 para
las fuentes de `@fontsource`.

`axe-core` 4.14.1 (MPL-2.0) es una excepción solo de desarrollo para las pruebas
de accesibilidad (#128). Se mantiene fuera de la aplicación distribuida porque
solo lo carga el e2e; `scripts/licencias-npm.mjs` y sus pruebas fallan si se mueve
a producción, y estas también impiden importarlo desde `apps/desktop/src`. No se
copia ni modifica su código.

Las pieles de escritorio (#545) empaquetan localmente los subconjuntos latinos de
[Nunito](https://github.com/google/fonts/blob/main/ofl/nunito/OFL.txt),
[Inter](https://github.com/google/fonts/blob/main/ofl/inter/OFL.txt) y
[Space Grotesk](https://github.com/google/fonts/blob/main/ofl/spacegrotesk/OFL.txt),
todos bajo SIL Open Font License 1.1. Inter y Space Grotesk se distribuyen como
fuentes variables para no duplicar archivos por peso. Los textos de licencia de
las fuentes empaquetadas están disponibles en Ajustes → Apariencia.

Mascotas y arte: **originales**. No se usan personajes ni assets de terceros.

`signal-hook-registry`, ya presente por Tokio, se usa directamente para
conservar SIGHUP desde antes de construir el runtime (#21).
[Licencia MIT o Apache-2.0](https://crates.io/crates/signal-hook-registry).

El esquema del protocolo (#19) se genera en tests con `schemars` y
`schemars_derive` 0.8.22 (MIT, permitida por `deny.toml`). Ambas versiones
ya estaban en el lockfile por Tauri. `omabot-proto` solo las usa en
desarrollo y no activa la feature de esquema de `omabot-permissions`
en producción. No se copia ni adapta código de estas dependencias.

## Investigación de aislamiento (#112)

La comparación usa los manuales de Linux, systemd, bubblewrap y Podman y
la documentación de Claude Code y OpenAI, enlazados en
la investigación previa. La prueba de Landlock es
propia y usa la interfaz pública documentada del kernel. No incorpora código
del crate `sandbox` de Grok Build ni dependencias de terceros.

## Registro de código copiado o adaptado

| Fecha | Origen (ruta y commit) | Destino | Notas |
|---|---|---|---|
| — | — | — | Nada copiado todavía. `xai-org/grok-build` (commit `559751fdcec02d413e4c57c8832ab275e4f44980`) se consultó como referencia para `ptyctl` y `xai-acp-lib`; queda como TODO en `docs/nucleo.md`. |
| 2026-12 | Idea de crear los worktrees sin hooks, fsmonitor ni filtros del repositorio (Hermes Agent, guía `git-worktrees.md`, 00e781e193) | `crates/omabotd/src/safegit.rs` | Solo la idea (#339). No se ha copiado código ni texto. |
| 2026-12 | Sintaxis de reglas `Herramienta(alcance)` de Claude Code (`Bash(git log:*)`, `Edit(src/**)`, `WebFetch(domain:…)`) | `crates/omabot-permissions` | Solo la forma de escribir las reglas, para poder pasarlas a `--allowedTools` (#69). El parser, los globs y la evaluación son propios; no se ha consultado ni copiado `permission-rules` de grok-build. |
| 2026-12 | Hermes Agent (MIT): cancelar el turno de una rutina borrada (`cron/cancellation.py`) y el aviso del 400 de suscripción por la redacción del prompt (`agent/prompt_builder.py`) | `crates/omabotd/src/hub/routines.rs`, `crates/omabot-engines/src/limits.rs`, `docs/desarrollo.md` | Solo las ideas (#336, #338). No se ha copiado código ni texto. |
| 2026-12 | Rakazo (Apache-2.0), OpenMausBot (Apache-2.0), OpenClaw (MIT), Hermes Agent (MIT); Grok Bot y OpenBot, solo ideas: rutinas que callan con `NO_REPLY`, informe anterior y sesión aparte, precomprobación «solo si cambia», fecha de fin y pausa tras fallos seguidos | `crates/omabotd/src/silence.rs`, `crates/omabotd/src/hub/quiet.rs`, `crates/omabotd/src/routines.rs`, `crates/omabotd/src/hub/routines.rs` | Solo las ideas (#348–#352). No se ha copiado código ni texto. |
| 2026-12 | Rakazo (Apache-2.0: R28 modelo por rutina, R67 fin y autoborrado, R70 cambio con diff), OpenClaw (MIT: E5 motor y herramientas por rutina, E7 esperar a una orden, E9 aprobación ligada al contenido), Hermes Agent (MIT: espera por proceso, estrechar por rutina); Grok Bot, solo ideas (E13 topes, E17 borrarse a sí misma) | `crates/omabotd/src/hub/routines.rs`, `crates/omabotd/src/hub/jobs.rs`, `crates/omabotd/src/hub/quiet.rs`, `crates/omabotd/src/tools/routines.rs`, `crates/omabotd/src/tools/permissions.rs`, `crates/omabot-proto/src/routines.rs` | Solo las ideas (#352–#355). No se ha copiado código ni texto. |
| 2026-12 | Rakazo y OpenMausBot (Apache-2.0), OpenClaw (MIT): la hora local en cada turno, fuera del prefijo estable | `crates/omabot-engines/src/clock.rs` | Solo la idea (#337). No se ha copiado código ni texto. |
| 2026-12 | Hablar con un bot ocupado: dirigir el turno en curso, encolar o interrumpir, cola editable con prioridad de la persona, fusión de ráfagas y «para»/«stop» fuera de la cola. Hermes Agent (MIT, `/steer`, `busy_input_mode`), OpenClaw (MIT, modos de cola y controles fuera de cola), OpenMausBot y Rakazo (Apache-2.0), Orca (MIT); de OpenBot (PolyForm Noncommercial) y Grok Bot (propietaria) solo la idea | `crates/omabotd/src/hub/busy.rs`, `crates/omabot-proto/src/queue.rs`, `crates/omabot-engines/src/claude.rs`, la CLI y la app | Solo las ideas (#357). No se ha copiado código ni texto. |
| 2026-12 | Parar de verdad (#358): frases de parar como mensaje entero, parada en cascada por la cadena de encargos, cola de la persona intacta, permisos del turno cerrados y «parar todo». Rakazo (Apache-2.0, «stop» escrito), OpenClaw (MIT, controles fuera de cola, frases de parada y stop que se propaga), Orca (MIT, «Stop All»), Hermes Agent (MIT, parada global); de Grok Bot (propietaria) solo la idea de la parada en cascada | `crates/omabotd/src/hub/stop.rs`, `crates/omabot-proto/src/queue.rs`, la CLI y la app | Solo las ideas. No se ha copiado código ni texto. |
| 2026-12 | Skills `SKILL.md` (#190): formato abierto de Agent Skills (el que leen Claude Code y Hermes Agent), índice en el prompt con carga bajo demanda, biblioteca común activada por bot, `~/.agents/skills` compartida e importación sin ejecutar scripts. Hermes Agent y OpenClaw (MIT), Rakazo y OpenMausBot (Apache-2.0), Orca (MIT); de Grok Bot (propietaria) y OpenBot (PolyForm Noncommercial) solo la idea | `crates/omabotd/src/skills.rs`, `crates/omabotd/src/hub/skills.rs`, `crates/omabotd/src/tools/skills.rs`, `crates/omabot-proto/src/skills.rs`, la CLI y la app | Solo las ideas y el formato de fichero. No se ha copiado código ni texto, ni se distribuye ninguna skill de terceros: las de los tests son inventadas con la forma de las de Hermes. Quien importe una skill de Hermes (MIT) la copia con su carpeta, y con ella el aviso de licencia si lo trae (`license` del frontmatter o su `LICENSE`); `omabot skills importar` lo recuerda. |
| 2026-12 | Convención de nombres `SOUL.md`, `AGENTS.md`, `MEMORY.md` y `USER.md` (Hermes Agent y OpenClaw) | `crates/omabotd/src/identity.rs` | Solo la idea y los nombres de fichero, para poder importar sus agentes (#205). No se ha copiado código ni texto. |
| 2026-12 | Formato de las carpetas de OpenClaw y Hermes Agent (MIT), según su documentación pública | `apps/desktop/src-tauri/src/agents.rs` y `agents/`, `crates/omabotd/src/hub/agent_import.rs` | Solo nombres de fichero y formato, para leer lo que ya tiene la persona (#1604). No se ha copiado código ni texto; las carpetas de las pruebas son inventadas. |
| 2026-12 | Búsqueda de texto completo FTS5 sin LLM (Hermes Agent, MIT: `session_search`, que retiró su resumen con LLM; OpenClaw, MIT: salto al contexto; OpenMausBot, Rakazo y Orca) y paleta Ctrl+K con atajos Ctrl+1–9 y Ctrl+/ (Grok Bot, propietaria, y OpenBot, PolyForm Noncommercial: solo la idea; Hermes Agent, OpenClaw, OpenMausBot, Rakazo) | `crates/omabot-store/src/search.rs`, `crates/omabotd/src/hub/search.rs`, `crates/omabotd/src/tools/search.rs`, `apps/desktop/src/lib/CommandPalette.svelte`, `apps/desktop/src/lib/palette.ts` | Solo las ideas (#129, #130). No se ha copiado código ni texto. |
| 2026-12 | Uso, cuotas y coste (#38): tokens y coste por turno tal como los informa el motor, sin tabla de precios («coste desconocido no es gratis»), por bot, motor y día; límites por motor o bot con aviso al 80 %; marca de ritmo; medidor de contexto. Orca (MIT: ventanas de uso, aviso al 80 %, estadísticas de tokens), Rakazo (Apache-2.0: uso por bot y modelo, cuotas con hora de reinicio), OpenClaw (MIT: «unknown cost ≠ free»), OpenMausBot (Apache-2.0); de OpenBot (PolyForm Noncommercial: anillos con marca de ritmo, medidor de contexto) y Grok Bot (propietaria) solo la idea | `crates/omabotd/src/usage.rs`, `crates/omabotd/src/hub/usage.rs`, `crates/omabot-proto/src/usage.rs`, `crates/omabot-store/src/usage.rs`, `crates/omabot-cli/src/usage.rs`, `apps/desktop/src/lib/UsageView.svelte` | Solo las ideas. No se ha copiado código ni texto. |
| 2026-12 | Codex por `codex app-server` como motor, con aprobaciones por el puente de permisos, `turn/steer` y `turn/interrupt` (#369). Hermes Agent y OpenClaw (MIT); de OpenBot (PolyForm Noncommercial) solo la idea | `crates/omabot-engines/src/codex_app.rs`, `crates/omabot-engines/tests/fixtures/codex-app-doble.sh` | Solo las ideas. El protocolo sale del esquema JSON que publica la propia CLI de Codex (`codex app-server generate-json-schema`). No se ha copiado código ni texto. |
| 2026-12 | Modo auxiliar de Codex y modelos visibles (#600) | `crates/omabot-engines/src/codex.rs`, `crates/omabot-engines/src/catalog.rs` | Se usa la interfaz observada en la CLI instalada (`features list`, `exec --help` y la lista visible de su caché). Doble y código propios, sin copiar código ni catálogo. |
| 2026-12 | Biblioteca #383: Grok Bot (propietaria, G14/G16/G18/G19), Rakazo (Apache-2.0, R92/R93), OpenMausBot (Apache-2.0, 106/107), OpenBot (PolyForm Noncommercial, 64/70) y OpenClaw (MIT, G10). | `crates/omabotd/src/hub/library.rs`, `apps/desktop/src/lib/BotLibraryTab.svelte` y la vista de chat | Solo las ideas de catálogo, rutas clicables, vista previa aislada y Mermaid. No se ha copiado código, texto ni recursos. |
| 2026-12 | «Enséñale» (#202): Grok Bot, Rakazo («Teach a task»), Hermes Agent (`skill_manage`) y OpenClaw (Skill Workshop) | `crates/omabotd/src/hub/teach.rs` y las tarjetas de skills | Solo las ideas de aprender de un trabajo anterior y revisar una mejora antes de activarla. No se ha copiado código, texto ni recursos. |
| 2026-12 | Hermes Agent (MIT), guía `Checkpoints & Rollback` | `crates/omabotd/src/checkpoints.rs`, CLI y app | Solo la idea de un historial local en un Git privado con vista previa antes de revertir (#223). No se ha copiado código ni texto. |
| 2026-12 | Grok Bot, CopilotKit OpenBot e IronClaw | Bóveda de logins (#208) | Solo inspiración funcional para referencias, inyección en destino y detección de fugas. No se ha copiado código, texto ni recursos. |
| 2026-12 | Hermes Agent (MIT), API compatible con OpenAI | `crates/omabotd/src/hub/openai_api.rs` | Solo la idea de exponer los bots a clientes compatibles (#226). No se ha copiado código ni texto. |
| 2026-12 | Páginas de Rakazo (R91) y artefactos de CopilotKit OpenBot (#213) | `crates/omabotd/src/tools/pages.rs`, `apps/desktop/src/lib/ChannelPages.svelte` | Solo la idea de un documento de bot separado del chat. No se ha copiado código, texto ni recursos. |
| 2026-12 | Crear un bot con una frase (#1605): OpenBot (openbot.run) | `crates/omabotd/src/hub/bot_draft.rs` y `apps/desktop/src/lib/BotFromPhrase.svelte` | Solo la idea de describir el bot en una frase y revisarlo antes de crearlo. No se ha copiado código, texto, diseño ni recursos. |

## Cómo adaptar código Apache-2.0 de terceros

Sigue estos pasos cada vez que copies o adaptes un archivo con licencia Apache-2.0, por ejemplo
de `xai-org/grok-build`. Si el origen tiene otra licencia, mira antes la tabla de arriba.

1. **Fija el origen.** Anota el repositorio, la ruta exacta del archivo y el commit completo
   (40 caracteres) del que partes. No uses ramas ni etiquetas, porque cambian.
2. **Conserva la cabecera original.** Copia sin tocar el aviso de copyright y de licencia que
   tenga el archivo de origen (sección 4(c) de la licencia). Si no tiene cabecera, usa el titular
   que figure en el `LICENSE` o el `NOTICE` del proyecto de origen.
3. **Añade la nota de modificación.** Debajo de la cabecera original, indica que el archivo se ha
   modificado, quién lo ha hecho y qué ha cambiado (sección 4(b)). Usa la plantilla de abajo.
4. **Registra la adaptación.** Añade una fila a la tabla «Registro de código copiado o adaptado»
   con la fecha, el origen (ruta y commit), el destino en omaBOT y un resumen de los cambios.
5. **Actualiza `NOTICE`.** Si el proyecto de origen tiene un archivo `NOTICE`, copia su contenido
   atribuible al `NOTICE` de la raíz de omaBOT (sección 4(d)). Si aún no existe, créalo con una
   sección por proyecto de origen. Si el origen no tiene `NOTICE`, añade al menos una línea con el
   proyecto, su licencia y su URL.
6. **Incluye el texto de la licencia.** El texto completo de Apache-2.0 debe acompañar al código
   distribuido (sección 4(a)): está en `LICENSE`, en la raíz. Añade al `NOTICE` de la raíz las atribuciones del `NOTICE` del proyecto de origen, si lo tiene (sección 4(d)).
7. **Menciónalo en la PR.** En la descripción, enumera los archivos adaptados y remite a la fila
   del registro.

### Plantilla de cabecera para archivos adaptados

Para Rust (cambia el comentario según el lenguaje):

```rust
// Copyright <año> <titular original>
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// Modificado por los autores de omaBOT, <año>.
// Origen: <repositorio>, <ruta/del/archivo>, commit <sha completo>.
// Cambios: <resumen breve; p. ej. «se quitan las dependencias de X y se adapta a la API de Y»>.
// Registro: docs/procedencia.md
```

Si el archivo de origen ya traía su propia cabecera, conserva esa en lugar de las primeras líneas
y añade solo el bloque «Modificado por…».

## Cómo adaptar código MIT de terceros (Hermes Agent)

Regla: **cada archivo copiado o adaptado de `NousResearch/hermes-agent` conserva el aviso MIT
original y se registra en la tabla «Registro de código copiado o adaptado» con su ruta y su commit
de origen** (completo, de 40 caracteres). Vale para código, skills, prompts y catálogos.

La licencia MIT exige que el aviso de copyright y el de permiso acompañen a cualquier copia o
parte sustancial. Por eso:

1. Fija el origen (repositorio, ruta y commit) como en el paso 1 de la guía Apache-2.0.
2. Pon al principio del archivo la cabecera MIT de la plantilla de abajo, con el titular que
   figure en el `LICENSE` de Hermes Agent, y la nota de modificación.
3. Añade la fila al registro.
4. Cuando se copie el primer contenido de Hermes, añade su aviso MIT completo (copyright y texto
   de permiso) a `NOTICE` o `THIRD_PARTY` en la raíz de omaBOT. Hasta entonces no hace falta crear
   ninguno de los dos.

En los archivos sin comentarios (por ejemplo, JSON), deja el aviso en `NOTICE` o `THIRD_PARTY` y
cita la ruta del archivo en el registro.

### Plantilla de cabecera MIT para archivos adaptados

Para Rust (cambia el comentario según el lenguaje; en Markdown, usa un comentario HTML):

```rust
// Copyright (c) <año> <titular original>
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
// Modificado por los autores de omaBOT, <año>.
// Origen: NousResearch/hermes-agent, <ruta/del/archivo>, commit <sha completo>.
// Cambios: <resumen breve>.
// Registro: docs/procedencia.md
```

## Ideas tomadas de Grok Bot

La plantilla `prompts/templates/dr-cascaron/` (#1771) toma la idea funcional de un bot de Grok
que diseña otros bots. El nombre, el texto y la mascota son propios; no se ha copiado texto ni
código de Grok.

Las herramientas `bot_*` (#43) siguen la idea de la API multiagente de Grok Bot: crear un
agente, enviarle un prompt, esperar su turno y leer su transcripción. Lo mismo ocurre con
`ask_human` (#45) y las aprobaciones de Grok Bot. Solo se toma la idea funcional de su
documentación pública. El diseño de los argumentos y el código son propios y no se ha copiado
nada.

Los chats de grupo (#200, `crates/omabotd/src/hub/groups.rs`) toman la idea funcional de los
grupos de Grok Bot (`@bot`, `@todos` y traspasos) y de los modos de respuesta de OpenMausBot
(a través de un líder, todos, solo menciones y automático con un clasificador y un plazo),
según su documentación pública. Las reglas, el clasificador y el código son propios.

Las rondas y sugerencias (#219, `crates/omabotd/src/hub/rounds.rs`) toman solo ideas, de la
documentación pública: el latido fundido con el cron y la respuesta `NO_REPLY` de OpenClaw
(MIT) y Hermes Agent (MIT); las comprobaciones previas que evitan despertar al modelo de
OpenMausBot (Apache-2.0); la lista de herramientas de solo lectura impuesta fuera del modelo
de Orca (MIT); y las rutinas sugeridas de Grok Bot y rakazo (Apache-2.0). El código es propio.

Citar, responder, reaccionar, borradores, envíos fallidos y posponer chats (#379, #381, #382,
#384; `crates/omabotd/src/hub/chat.rs`, `crates/omabot-proto/src/chat.rs`,
`apps/desktop/src/lib/chat.ts`) toman solo ideas funcionales de la documentación y los
changelogs públicos: de Rakazo (Apache-2.0: citar pasajes, que una reacción despierte al bot
sin obligarle, borradores por chat y posponer), OpenMausBot (Apache-2.0: 👍/👎 como respuesta,
citas, posponer y archivar con resurgir por atención), OpenClaw (MIT: citar), y de OpenBot
(PolyForm Noncommercial) y Grok Bot (propietaria) solo la idea (Reintentar/Editar/Descartar,
borradores, una reacción nunca lleva una decisión crítica). No se ha copiado código, texto ni
assets: el diseño, los textos y los tests son propios.

## Referencias consultadas para Grok Build

Se consultó `xai-org/grok-build` (Apache-2.0) en el commit
`2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8`. El adaptador de omaBOT usa los
argumentos y formatos públicos de la CLI. La implementación es propia.

| Ruta en el repositorio de origen | Consulta |
|---|---|
| `crates/codegen/xai-grok-shell/README.md` | Modo headless, modelos, sesiones y ejemplos de JSONL. |
| `crates/codegen/xai-grok-pager/src/app/cli.rs` y `crates/codegen/xai-grok-pager/src/headless/cli.rs` | Argumentos del ejecutable, lectura de un fichero de prompt y formato de salida. |
| `crates/codegen/xai-grok-pager/src/headless.rs` y `crates/codegen/xai-grok-pager/src/headless/reducer/acp.rs` | Eventos de texto, herramientas, error y fin, incluidos los valores de `stopReason`. |

## CLI para CI (#224)

La CLI sin interfaz de OpenMausBot sirvió como referencia funcional para
`run --wait`, la salida JSONL y el simulacro de `team apply`
([documentación de referencia](https://codeberg.org/paperbyte/OpenMausBot/raw/branch/main/docs/headless-cli.md)).
Se prueban e implementan desde cero sobre el protocolo y el motor de pruebas de
omaBOT. No se reutiliza código, configuración, recursos ni personajes de ese proyecto.

## Motor ACP y preset de Hermes

El motor ACP (`crates/omabot-engines/src/acp.rs`, #36) es una implementación propia a partir de
la especificación pública del Agent Client Protocol (<https://agentclientprotocol.com>). No se
ha copiado código de `xai-acp-lib` ni de ningún SDK de ACP. El preset `hermes` (#189) solo usa
el nombre del ejecutable `hermes-acp` y el comportamiento público del adaptador ACP de
`NousResearch/hermes-agent` (MIT): no se copia código ni texto suyo. Los agentes de prueba
(`crates/omabot-engines/tests/fixtures/*.sh`) son sintéticos y propios.

La espera al reinicio del límite de uso de la suscripción (#39) toma la idea funcional del
análisis de Orca (`stablyai/orca`, MIT). El diseño y el código son propios.

Los motores de respaldo (#40, `crates/omabotd/src/hub/fallback.rs` y
`omabot_engines::limits::provider_failure`) toman la idea funcional de OpenClaw (MIT: cadena de
respaldo por agente con clasificación de errores de cuota, clave y facturación, sin reintentar
lo que el proveedor ya rechazó), Rakazo (Apache-2.0: modelos de respaldo ordenados y esperar al
reinicio como alternativa), OpenMausBot (Apache-2.0; «¿seguir con otro motor?»), Hermes Agent
(MIT) y OpenBot y Grok Bot (solo la idea). El vigilante de turnos atascados (#359,
`crates/omabotd/src/hub/stall.rs`) toma la idea de Orca (MIT: aviso al Coordinador cuando un
trabajador lleva 10 min sin respuesta del modelo), OpenMausBot (Apache-2.0: aviso a los 20 s sin
nada de la IA, y esperar a una persona no es estar atascado), Hermes Agent y OpenClaw (MIT:
inactividad en vez de duración) y Rakazo (Apache-2.0). No se copia código, texto ni listas de
patrones de ninguno: el diseño, los textos y los tests son propios.

Mantener despierto el equipo mientras trabajan los bots (#386, `crates/omabotd/src/awake.rs`)
toma la idea funcional de Orca (`stablyai/orca`, MIT: `systemd-inhibit` con los bloqueos de
suspensión y de tapa, liberado por fin de fichero si muere el proceso), Hermes Agent (MIT),
Rakazo (Apache-2.0), OpenClaw (MIT), OpenMausBot (Apache-2.0; rutina a punto de vencer) y
OpenBot (PolyForm Noncommercial: solo la idea). No se copia código ni texto de ninguno: el diseño
y el código son propios.

El parte diario y el diario de trabajo cerrado (#356, `crates/omabotd/src/brief.rs` y
`crates/omabotd/src/hub/brief.rs`) toman la idea funcional de OpenMausBot (Apache-2.0: un parte
hecho sin modelo y editado en su sitio), OpenClaw (MIT: recapitulaciones de actividad), Orca
(`stablyai/orca`, MIT: el diario mensual `memory/journal/AAAA-MM.md` escrito por código, una línea
por cierre) y OpenBot (PolyForm Noncommercial: solo la idea de «qué hicimos hoy»). No se copia
código ni texto de ninguno: el diseño y el código son propios.

El suelo de seguridad y el guardián de bucles (#58, `crates/omabotd/src/floor.rs` y
`crates/omabotd/src/loopguard.rs`) toman la idea funcional de Hermes Agent (MIT: suelo
«hardline» que gana a cualquier aprobación, guardia del propio repo y guardia de ciclo de vida
del daemon, con la lista de lanzadores que se desenvuelven), OpenMausBot (Apache-2.0: suelo de
órdenes catastróficas con análisis léxico, lo no leído nunca es «limpio», y guardián de bucles
que solo cuenta fallos idénticos y no salidas recortadas), OpenClaw (MIT: desenvolver `env`,
`sh -c`, `nice`, `sudo`… antes de evaluar) y Rakazo (Apache-2.0: guardia de shell), según los
informes de competencia. No se copia código, texto ni listas de patrones de ninguno: el
analizador de shell, las reglas y los tests son propios.

La tarjeta de secretos y los turnos que no terminan en silencio (#340 y #360,
`crates/omabotd/src/hub/botsecrets.rs`, `tools/secrets.rs` y `hub/noreply.rs`) toman la idea
funcional de OpenClaw (MIT: pedir una credencial en privado sin que el modelo vea el valor, y
avisar cuando un turno acaba sin respuesta), OpenMausBot (Apache-2.0), Rakazo (Apache-2.0),
Orca (`stablyai/orca`, MIT), Grok Bot (solo la idea: secreto al llavero, inyectado como variable
de entorno y negarse a enviar ficheros que lo lleven) y OpenBot (PolyForm Noncommercial: solo la
idea de preguntas con respuesta secreta), según los informes de competencia. No se copia código
ni texto de ninguno: el diseño, los textos y los tests son propios.

El ordenado periódico de la memoria con deshacer, las caducadas y las entradas fijadas (#374,
`crates/omabotd/src/tidy.rs` y `crates/omabotd/src/hub/tidy.rs`), y las rutinas en el diario y la
regla «consulta antes de preguntar o de afirmar» (#375), toman la idea funcional de Orca
(`stablyai/orca`, MIT: el *tidy-up* nocturno sin herramientas que devuelve un borrador que el
programa valida y aplica con deshacer, el *salvage* de las decisiones de la persona y el diario
mensual), OpenMausBot (Apache-2.0: memoria por niveles con archivo y caducidad `until`,
detección de caducadas, duplicadas y contradicciones, y deshacer), OpenBot (PolyForm
Noncommercial: solo la idea de revisar la memoria cada cierto tiempo con un modelo barato),
OpenClaw (MIT: el *dreaming* como propuestas que se aprueban, con procedencia y olvido) y Hermes
Agent (MIT: automejora en segundo plano que propone y la persona aprueba, solo hechos anclados).
No se copia código, texto ni listas de patrones de ninguno: el formato, la validación, los
textos y los tests son propios.

El origen del turno, el modo desatendido y el turno contaminado (#342,
`crates/omabot-permissions/src/origin.rs` y `crates/omabotd/src/hub/origin.rs`) toman la idea
funcional de Rakazo (Apache-2.0: turno contaminado tras leer contenido externo y permisos según
quién inició el turno), Hermes Agent (MIT: modo desatendido que no deja una aprobación colgada),
Grok Bot (propietaria: solo la idea de caducidades distintas para lo que no pidió la persona) y
OpenClaw (MIT: consentimiento por conversación). Las rutas protegidas (#343,
`crates/omabotd/src/protected.rs`) toman la idea de Hermes Agent (MIT: ficheros de instrucciones
y rutas sensibles que siempre piden aprobación), Grok Bot (solo la idea: escrituras en los
ficheros de control de git) y OpenClaw (MIT: el `.env` del repo). No se copia código, texto ni
listas de rutas de ninguno: el diseño, las listas y los tests son propios.

Las rutinas que fallan sin hacer ruido (#351, `crates/omabotd/src/hub/routines.rs`: incidentes
con un aviso por error y periodo, reintentos sin red a los 5, 15 y 30 minutos y
`routine_report_failure`) toman la idea funcional de Rakazo (Apache-2.0: pausa tras cinco
fallos), Hermes Agent (MIT: incidentes por firma con recordatorio y el reintento sin red al
despertar), OpenClaw (MIT: política de avisos), OpenBot (PolyForm Noncommercial: solo la idea de
que el bot declare fallida su ejecución) y Grok Bot (propietaria: solo la idea de la pausa con
aviso). El aviso del guardián de bucles antes de cortar el turno (#361,
`crates/omabotd/src/loopguard.rs`) toma la idea de Rakazo (Apache-2.0), OpenMausBot (Apache-2.0),
OpenClaw (MIT) y Hermes Agent (MIT). La lista de autores de confianza del selector de issues y
la batería de inyecciones con un modelo que obedece (#71, `crates/omabotd/src/assign.rs` y
`crates/omabotd/tests/injection.rs`) toman la idea de IronClaw (solo la idea), Rakazo (Apache-2.0) y Hermes
Agent (MIT). No se copia código, texto ni listas de ninguno: el diseño, las señales de red, los
textos y los tests son propios.

Las pasarelas de chat y Telegram (#137 y #138, `crates/omabotd/src/gateway/` y
`crates/omabotd/src/hub/gateways.rs`) toman la idea funcional de Hermes Agent (MIT: pasarelas
como adaptadores con una interfaz común, emparejamiento con código y lista de permitidos, sesión
por chat), OpenClaw (MIT: solo mensajes directos por defecto, emparejamiento, respuestas con
edición en vivo y aprobaciones con botones), OpenMausBot (Apache-2.0: Telegram por *long
polling* sin puertos abiertos) y OpenBot (PolyForm Noncommercial: solo la idea de entregar el
resumen diario por la mensajería), según los informes de competencia. No se copia código ni
texto de ninguno. El cliente de la Bot API, el paso a HTML, el troceado, los textos y los tests
son propios.

La bandeja de salida y el cortacircuitos por pasarela (#217) toman de las notas de Hermes
Agent las ideas de persistir entregas, recuperarlas al arrancar y pausar la salida por
plataforma. De las notas de OpenClaw se toma la idea de no reenviar una entrega de resultado
incierto sin verificar. No se ha copiado código, texto ni recursos.

Las aprobaciones explicadas y endurecidas, «denegar sin reintento», las reglas sugeridas y los
borradores de lo que sale en nombre de la persona (#341, #345 y #346:
`crates/omabotd/src/floor/explain.rs`, `crates/omabotd/src/hub/permissions.rs`,
`crates/omabotd/src/hub/drafts.rs`) toman la idea funcional de OpenClaw (MIT: ruta canónica y
programa exacto, explicar la orden en la tarjeta), Hermes Agent (MIT: nunca aprobar lo que no se
puede leer entero, proponer reglas a partir del historial de aprobaciones), Grok Bot
(propietaria, solo la idea: la orden completa con lo oculto marcado, denegar sin reintento,
aprobaciones en grupo, reglas que propone el bot y borradores de lo que se envía en tu nombre)
y OpenMausBot (Apache-2.0: lo que se envía en tu nombre pregunta antes), según los informes de
competencia. No se copia código, texto ni listas de ninguno: el análisis de la orden reutiliza
el analizador léxico propio del suelo de seguridad, y el diseño, los textos y los tests son
propios.

La pregunta lateral, el plan vivo y la nota de progreso, el informe con esquema y los fallos de
cuenta que no gastan reintentos, la guarda de cierre con reasignación y la política de
comunicación entre bots (#362 a #366: `crates/omabotd/src/hub/side.rs`,
`crates/omabotd/src/hub/taskguard.rs`, `crates/omabotd/src/schema.rs`,
`crates/omabotd/src/hub/dispatch.rs` y `prompts/rules.md`) toman la idea funcional de Hermes
Agent (MIT: `/btw` sobre una instantánea sin herramientas, esquema de salida con un turno de
corrección, clasificar los finales que no son fallos), OpenClaw (MIT: pregunta lateral, tarjeta
de progreso, resultados «a revisar»), Orca (MIT: nota de progreso que no despierta a nadie,
guarda de cierre de tareas y reasignación), Rakazo (Apache-2.0: progreso a mitad de turno,
postura crítica entre agentes), OpenMausBot (Apache-2.0: hábitos de respuesta), OpenBot
(PolyForm Noncommercial, solo la idea: pregunta lateral, plan vivo, no narrar ni acusar recibo)
y Grok Bot (propietaria, solo la idea: no repetir, acuse breve antes de algo largo), según los
informes de competencia. No se copia código ni texto de ninguno: el validador del subconjunto de
JSON Schema, los textos de las reglas, el diseño y los tests son propios.

La memoria acotada con uso a la vista, el deduplicado, el error de memoria llena con qué
fusionar o archivar y la edición por fragmento (#376, `crates/omabotd/src/memory.rs`,
`crates/omabotd/src/hub/memory.rs`, `crates/omabotd/src/tools/memory.rs`) toman la idea
funcional de Hermes Agent (MIT: cabecera de uso, «memoria llena» accionable, deduplicado exacto,
`patch` por fragmento único), Rakazo (Apache-2.0: tope con fusión y aviso de duplicado),
OpenMausBot (Apache-2.0: archivo y `until`), OpenBot (PolyForm Noncommercial: solo la idea de los
niveles) y OpenClaw (MIT: topes por fichero). Llevar lo permanente a las instrucciones y las
reglas temporales (#377, `instructions_propose` y la regla de `prompts/rules.md`) toman la idea
de Rakazo (Apache-2.0: «desde ahora» a las instrucciones, reglas con fin), OpenClaw (MIT: separar
hechos de procedimientos) y Hermes Agent (MIT: dos almacenes con regla de enrutado). La
conversación nueva que conserva la memoria (#378, `crates/omabotd/src/hub/conversation.rs`) toma
la idea de Grok Bot (propietaria, solo la idea), OpenBot (PolyForm Noncommercial, solo la idea:
«New chat» con separador) y Orca (MIT: `/clear`). Las preguntas con selección múltiple, pasos y
formularios (#380, `crates/omabot-proto/src/questions.rs`, `crates/omabotd/src/tools/ask.rs`,
`apps/desktop/src/lib/QuestionFormFields.svelte`) toman la idea de Grok Bot (propietaria, solo
la idea: tarjetas de pregunta ricas y formularios con campos ya rellenos), OpenBot (PolyForm
Noncommercial, solo la idea: `ask_ui`) y OpenClaw (MIT: opciones como botones). No se copia
código, texto ni listas de ninguno: el formato, las frases que se reconocen, los textos y los
tests son propios.

La redacción hacia el modelo y el bloqueo de adjuntos y publicaciones (#344) toman ideas de
OpenClaw (MIT: enmascarar secretos), Grok Bot (propietaria: rechazar ficheros con secretos),
Rakazo (Apache-2.0: protección ante fugas) y Orca (MIT: separar credenciales del texto para
el modelo). El relay de Orca no forma parte del cambio. Se reutiliza el redactor propio de
omaBOT. No se copia código ni texto de terceros.

La primera conversación de un bot (#367) toma las ideas de Orca (MIT, #9: el bot
habla primero y reintenta), OpenMausBot (Apache-2.0, #23: configuración conversada,
sin `enterprise/` ni mascota), OpenClaw (MIT, D2: perfilar el alma en el primer
chat) y Grok Bot (propietaria, G27: una bienvenida con preguntas). No se reutiliza
código, texto ni recursos. El saludo, el formulario y las propuestas usan el
protocolo y los flujos propios de omaBOT.

Las opciones de motor de #368, #370, #371, #372 y #373 (prefijo estable del prompt y caducidad
de la caché, esfuerzo de razonamiento, sesión perdida, configuración aislada de las CLI y motor
utilitario: `crates/omabot-engines/src/homes.rs`, `clock.rs` y `limits.rs`,
`crates/omabotd/src/hub/utility.rs`, `crates/omabotd/src/prompts.rs`) toman la idea funcional de
OpenMausBot (Apache-2.0: prefijo estable y contexto delta, esfuerzo por mensaje, títulos y tareas
internas en un modelo barato), OpenClaw (MIT: hora fuera del prompt, esfuerzo por sesión, estado
de login y nuevo inicio guiado, `CODEX_HOME` por agente, títulos automáticos), Rakazo (Apache-2.0:
orden del prompt, esfuerzo, perfil propio de la CLI), Orca (MIT: temporizador de caché, esfuerzo,
estado `signed_out`), Hermes Agent (MIT: TTL de la caché, selector de esfuerzo sin tocar la
configuración, `NeedsLogin`, revisión en un modelo barato) y OpenBot (PolyForm Noncommercial:
solo la idea de «usar mi configuración de Claude Code», apagado por defecto, y de compactar antes
de que caduque la caché), según los informes de competencia. No se copia código, texto ni listas
de ninguno: los patrones de sesión perdida, las órdenes de inicio de sesión, el diseño, los
textos y los tests son propios.

La edad mínima de las versiones nuevas de Cargo y npm (#347,
`scripts/edad-dependencias.py`) toma la idea de cuarentena de Hermes Agent y
OpenClaw (MIT). La navegación por enlaces desde avisos y la confirmación explícita de
prompts (#387) toman la idea de OpenMausBot (Apache-2.0), Grok Bot (propietaria, solo
la idea) y Hermes Agent (MIT). Se reutilizan el socket y el lanzador propios de omaBOT.
No se copia código, texto ni recursos de terceros.

El aviso de poco disco con desglose y «liberar espacio» con confirmación (#388,
`crates/omabotd/src/disk.rs`, `crates/omabotd/src/hub/disk.rs`,
`apps/desktop/src/lib/SystemView.svelte`) toma la idea funcional de Orca (MIT: aviso de disco
casi lleno y recuperar los `target/` de los worktrees), Grok Bot (propietaria, solo la idea:
avisar una vez, nombrar lo que más ocupa y borrar solo con permiso), Rakazo (Apache-2.0: aviso
con un botón de limpiar; respetar `CACHEDIR.TAG`) y OpenClaw (MIT: borrar worktrees sin
pérdida, presupuesto de disco). La lista y parada de los procesos que dejan los bots (#389,
`crates/omabotd/src/procs.rs`, `crates/omabotd/src/hub/procs.rs`) toma la idea de OpenBot
(PolyForm Noncommercial, solo la idea) y OpenClaw (MIT: huérfanos controlados); la etiqueta en
el entorno es diseño propio. Las peticiones condicionales con ETag en la forja (#390,
`crates/omabot-forge/src/cache.rs`) toman la idea de Orca (MIT: `gh api --cache`). No se
copia código, texto ni listas de ninguno: el diseño, los textos y los tests son propios.

Las evaluaciones de comportamiento (#391, `prompts/evals/` y
`crates/omabotd/src/hub/evals.rs`) toman ideas de los informes de competencia. De OpenMausBot (Apache-2.0,
excluidos `enterprise/` y la mascota), la separación entre evaluación sin
conexión y con modelo real (#132). De Rakazo (Apache-2.0), la elección de
herramientas (R113). De OpenClaw (MIT), la idea de evaluar sin mostrar al
modelo la identidad del ejecutor (A28). El ejecutor, los casos y sus
criterios son propios. No se ha copiado código ni texto de esos proyectos.

La frase «Ahora», el acento y las caricias de las mascotas (#385) toman solo ideas de
OpenMausBot (Apache-2.0 fuera de `enterprise/`, frase y color), Hermes Agent (MIT, cariño sin
modelo) y Grok Bot (propietaria, estado legible y acento por bot), según los informes de
competencia. No se reutiliza código, texto, arte ni marcas.

El sistema de mascotas (#544: forma × color × estilo × ojos) toma solo la idea funcional
de Grok Bot y OpenBot de dar variedad combinando forma y color, y los ojos de pastilla. Las
16 formas, la paleta, los ojos, el movimiento, el código y el dibujo son propios de omaBOT.
No se reutiliza código, arte ni marcas.


### Modo objetivo (#222)

El modo objetivo (#222) toma la idea funcional de iterar una tarjeta con un juez de
Hermes Agent, la de los objetivos sostenidos de nanobot y la de «Keep working» de
OpenBot. El protocolo, el criterio del juez, sus límites, los textos y los tests son
propios de omaBOT. No se copia código ni recursos de terceros.

### Paneles del worktree (#229)

La agrupación de archivos, cambios y terminal se inspira solo en la función
descrita en las notas de competencia sobre Hermes Agent y OpenBot. El panel
reutiliza componentes y protocolo de omaBOT. No se copió código ni material.

Las plantillas portables (#204) toman de los informes de OpenMausBot la idea de exportar
un equipo sin historial y con automatizaciones en pausa, de Grok Bot la de compartir
una copia sin credenciales y de OpenClaw la de agrupar instrucciones, skills y calendarios.
El formato JSON, los textos, la revisión y las pruebas son propios. No se reutiliza código,
texto ni recursos de terceros.

### Investigación web (#220)

De OpenClaw se toma la idea de reunir varias búsquedas en un informe con citas. De
PicoClaw y OpenBot (CopilotKit), la idea de desacoplar el proveedor de búsqueda.
La implementación es propia y no copia código ni recursos. Para leer HTML se
reutiliza `dom_query` (MIT), ya presente en el lockfile por Tauri.


### Compactación de contexto (#221)

De los informes de competencia se toman solo las ideas funcionales del aviso y la
compactación a demanda (OpenBot, PolyForm Noncommercial, y OpenMausBot, Apache-2.0)
y el resumen de continuidad estructurado (Hermes Agent, MIT). El detector reutiliza
el medidor de omaBOT y el resumen viaja por su motor utilitario. El protocolo, los
textos, la interfaz y las pruebas son propios. No se copia código ni recursos.

### Pasarelas Slack y Discord (#214)

De las notas de OpenBot, Hermes Agent, OpenClaw, Rakazo y Grok Bot se toma solo
la idea funcional de conectar mensajería y usar hilos para separar trabajo.
No se copia código, texto, personajes ni recursos. Los adaptadores y
simuladores se implementan con las especificaciones públicas de
[Slack Socket Mode](https://docs.slack.dev/apis/events-api/using-socket-mode/)
y [Discord Gateway](https://docs.discord.com/developers/events/gateway).

Se añade `tokio-tungstenite` 0.28 (MIT) para WebSocket con rustls y raíces
WebPKI. Su implementación de tramas `tungstenite` (MIT o Apache-2.0) evita
escribir el protocolo o incorporar SDKs completos de cada servicio.
`futures-util` (MIT o Apache-2.0) ya estaba en el árbol y aquí aporta
`StreamExt` y `SinkExt`. Las llamadas HTTPS reutilizan `reqwest`.

### Reacciones y botones externos (#216)

Inspiración funcional de OpenBot (estado del turno y acciones inline), OpenClaw (aprobación
explícita en el chat) y Orca (reacción en el mensaje de origen). Implementación propia sobre
la [Bot API de Telegram](https://core.telegram.org/bots/api), la
[Web API de Slack](https://docs.slack.dev/reference/methods/reactions.add/) y
la [API de Discord](https://docs.discord.com/developers/resources/message#create-reaction),
sin copiar código ni recursos.

la [Bot API de Telegram](https://core.telegram.org/bots/api), sin copiar código ni recursos.


La auto-revisión (#209) toma de Grok Bot, Rakazo y Hermes Agent la idea de un juez
opcional separado del agente principal, con exclusiones que el modelo no puede levantar.
La implementación, el catálogo cerrado, los textos y las pruebas son propios. No se ha
copiado código, texto ni recursos. El modo automático (#448) amplía esa misma infraestructura
y conserva la idea del juez acotado del apartado P3-02 de las notas comparativas, sin
incorporar código, prompts ni recursos de terceros.


### Conversión de agentes externos (#205)

De las notas de OpenBot, OpenMausBot, Hermes Agent, OpenClaw y Grok Bot se toma
solo la idea de convertir con vista previa y separar la conversión de la puesta
en marcha. No se copian código, textos, personajes ni recursos. Las muestras
de prueba son ficticias.

El adaptador se basa en los formatos de
[subagentes de Claude Code](https://code.claude.com/docs/en/sub-agents),
[instrucciones AGENTS.md](https://agents.md/),
[objetos Assistant de OpenAI](https://platform.openai.com/docs/api-reference/assistants/object)
y ficheros Markdown de personalidad `SOUL.md`. Para `SKILL.md` reutiliza el
lector de omaBOT. No se añade ninguna dependencia.

### Recibos encadenados (#227)

La issue cita [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw) como inspiración
funcional para emitir recibos por acciones. El formato, el esquema SQLite, la integración
y las pruebas son propios de omaBOT. No se ha copiado código ni recursos.

### Consulta de auditoría (#74)

La nota R82 de Rakazo aportó la idea funcional de consultar y exportar acciones
sensibles. Se amplió el libro existente de omaBOT y no se copió código ni recursos
de Rakazo u OpenBot.

### Pruebas de propiedades (#446)

[proptest](https://crates.io/crates/proptest/1.12.0) (MIT o Apache-2.0) se usa
solo como dependencia de desarrollo de `omabot-store` y `omabotd`, con la
característica `std` y sin las características activadas por defecto. La
versión bloqueada, 1.12.0, se publicó el 10 de octubre de 2026. Las propiedades
y sus datos sintéticos son propios, sin código ni recursos copiados.


### Reconciliación de sesiones de CLI (#480)

Implementación propia a partir de la incidencia. Se consultó el esquema de
[`auth.json` de Codex](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/storage.rs)
(Apache-2.0) para interpretar `last_refresh` y los modos de autenticación, y la
[referencia oficial de Claude Code](https://code.claude.com/docs/en/env-vars) para usar
`CLAUDE_CODE_OAUTH_TOKEN`. No se incorporó código ni contenido de terceros.

### Contención y límites por ejecución (#513 y #115)

Del análisis de [Orca](https://github.com/stablyai/orca) (E7 del consolidado) se toma
solo la idea de proteger el escritorio con scopes de usuario y control de recursos.
El lanzador, el fallback y las pruebas son propios. Se consultó el
[manual de systemd-run](https://www.freedesktop.org/software/systemd/man/latest/systemd-run.html)
para la semántica del scope y los argumentos. No se copió código ni recursos.

### WebDriver de escritorio en CI (#88)

La imagen de CI redistribuye el ejecutable de
[`tauri-driver` 2.2.0](https://crates.io/crates/tauri-driver/2.2.0),
con licencia MIT o Apache-2.0. Se compila desde el paquete publicado con
su lockfile. No se incorpora su código fuente al repositorio.

### Webhooks de forja (#142)

De la nota comparativa R10 (Hermes Agent, OpenClaw, Rakazo, Grok Bot, OpenBot y
OpenMausBot) se toma solo la idea de un receptor firmado con deduplicación. Los
formatos se verificaron con la documentación oficial de
[Gitea](https://docs.gitea.com/usage/repository/webhooks/) y
[GitHub](https://docs.github.com/en/webhooks/webhook-events-and-payloads).
La implementación, los textos y las pruebas son propios. No se incorporaron
código, recursos ni dependencias de terceros.

### Delegación visible en el chat (#525)

Hermes Agent (MIT), Rakazo (Apache-2.0) y Grok Bot (propietaria) aportaron solo la idea
funcional de mostrar la identidad de los bots cuando se encargan y responden tareas.
Las mascotas, la presentación, el código y las pruebas son propios; no se copiaron
código ni recursos.
