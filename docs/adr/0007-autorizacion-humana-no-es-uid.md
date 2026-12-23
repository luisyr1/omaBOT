# ADR 0007: La autorización humana no es el UID local

- Estado: aceptada
- Fecha de registro: 2026-12-09
- Relación: precisa el sujeto de la aprobación que exige el ADR 0005. No lo sustituye. No cambia el ADR 0006 (dónde se guardan los secretos).

## Contexto

El ADR 0005 dice que integrar es una decisión humana, ligada al repositorio, al número de PR y al SHA. En el código, «humana» significa otra cosa: el socket Unix admite a cualquier proceso del mismo UID (`SO_PEERCRED` en `crates/omabotd/src/server.rs`, modo `0600`) y `approve_merge` rechaza solo al cliente que se presenta como `omabotd-mcp` o que no manda `hello` (`crates/omabotd/src/hub/merge.rs`). El nombre de `hello` lo elige el proceso. Un bot con shell en su worktree puede abrir el socket y presentarse como `omabot-cli`.

Eso ya está escrito como hueco en `docs/invariantes.md` («el socket autentica el UID, no la identidad humana») y es la issue #451. El PR #511 (issue #502) no se fusiona por esto: sin un canal que el shell de un bot no pueda completar, el daemon no debe ejecutar instaladores. La contención del árbol de procesos es el otro bloqueo de ese PR y va aparte, al final.

Hoy, en esta máquina, `kernel.yama.ptrace_scope` es 1 (un proceso no puede engancharse a otro del mismo usuario si no es su padre) y hay `polkitd`, sin un agente gráfico de los habituales en la sesión. El llavero de la sesión es gnome-keyring. Es un escritorio de un solo usuario: el atacante realista no es otro UID, es un proceso de este.

## Modelo de amenazas

Qué cuenta como qué, en un Omarchy de un solo usuario:

| Quién | Dentro de qué límite | Qué puede hacer ya |
|---|---|---|
| La persona en el asiento | Lo que queremos llamar «humano» | Ver un diálogo del sistema y confirmarlo, o confirmar en el móvil emparejado. |
| La app de escritorio y la CLI | Procesos del mismo UID, binarios que la persona también puede ejecutar | Hablar con el socket. No prueban intención: un bot puede ejecutarlos. |
| Los bots con shell en su worktree | El mismo UID. El motor es hijo del daemon; el shell es hijo del motor | Abrir el socket, ejecutar `omabot`, poner `LD_PRELOAD` en los procesos que ellos arrancan. Con `ptrace_scope` 1 no pueden engancharse a la app ya abierta, ni al agente de polkit, ni al daemon (no son sus padres). |
| Cualquier otro proceso del mismo UID | El mismo límite que el bot | Igual que el shell. El socket `0600` no los distingue. |
| Malware de este usuario con capacidad de depurar o de sustituir binarios | Fuera de lo que este ADR promete cubrir del todo | Puede `LD_PRELOAD` un programa que él lanza, y si el binario es suyo y escribible, sustituirlo. |
| Otro usuario del sistema | Fuera | Ya lo para `SO_PEERCRED` y el modo del socket. |
| Alguien en la forja | Otro modelo (`docs/amenazas.md`) | Inyección de prompt. Este ADR cierra el salto de esa inyección a «yo soy la persona» en el socket. No sustituye el suelo de shell ni la protección de ramas en la forja. |

Amenaza que sí hay que parar: un proceso del mismo UID, sin ser la app que la persona ha abierto, completa una acción que el producto reserva a la persona (fusionar, instalar, cambiar reglas, leer o escribir secretos).

Amenazas que este ADR no promete parar, y hay que decirlo en voz alta:

- La persona confirma un diálogo sin leerlo.
- Un atacante que ya puede depurar la sesión o escribir el binario de la app.
- Lo que el bot hace sin pasar por el daemon (leer ficheros de la cuenta). El suelo de shell sigue siendo otra capa.
- El móvil emparejado, si también está comprometido.

## Decisión

Dos niveles, los dos obligatorios para las acciones altas. Ninguno de los dos basta solo.

1. **Atadura del proceso que pide.** En el `accept`, de forma síncrona, guardar pid, instante de arranque (`/proc/<pid>/stat`) y el ejecutable (`/proc/<pid>/exe`). Al servir una acción alta, volver a leerlos y negar si no coinciden. Negar si el ejecutable es `omabotd` (el puente MCP se conecta así, se llame como se llame), si el entorno del par lleva `LD_PRELOAD`, `LD_AUDIT` o `LD_LIBRARY_PATH`, o si el binario lo puede escribir el usuario. El nombre de `hello` deja de autorizar nada.
2. **Acto humano fuera del socket.** Completar la acción exige un `auth_self` de polkit. El texto del diálogo lo redacta el daemon (qué acción, qué SHA, qué comando), nunca el cliente. Sin agente de polkit, se niega. Un bot puede abrir el diálogo ejecutando la CLI de verdad; no puede contestarlo, porque el agente no es hijo suyo.

El llavero no es el segundo factor. Guardar ahí una credencial de la app no separa a la persona de otro proceso del mismo UID: la colección de la sesión está abierta y el bus de sesión lo habla cualquiera de este usuario. El ADR 0006 sigue valiendo para no dejar secretos en SQLite. No demuestra presencia humana.

La CLI y la app pueden *pedir*. No pueden *cerrar* la acción por el mero hecho de ser quienes son.

## Alternativas

### A. Credencial de la app en el llavero

Cubre: otro usuario, una copia de SQLite, un secreto escrito en el log si además no se devuelve.

No cubre: un bot del mismo UID. En Secret Service la colección de login se abre con la sesión; después la lectura no pregunta. No hay un vínculo estándar entre el ítem y el ejecutable. Un «preguntar cada vez» no es portable entre gnome-keyring y KWallet, y en el de esta sesión la colección ya está abierta.

Coste: bajo de código, alto de falsa seguridad. Dependencia: la que ya exige el ADR 0006. Si el llavero no responde, hay que negar. No se recomienda como prueba de persona.

### B. `SO_PEERCRED` y `/proc/<pid>/exe`

Cubre: un cliente que habla el protocolo desde Python, `nc` o el puente MCP, aunque mienta en `hello`. También un `LD_PRELOAD` visible en el entorno, si se mira.

No cubre: el bot que ejecuta el binario real de `omabot` o de la app. `/proc/<pid>/exe` sigue siendo el binario bueno con `LD_PRELOAD` si no se mira el entorno, y con ptrace. Comprobar el PID y el instante de arranque en `accept` y de nuevo al ejecutar la acción no cubre la carrera entre `connect` y `accept`. El proceso puede dejar el socket a un hijo y hacer `exec` del binario oficial antes de la primera comprobación. El par sigue siendo el padre y conserva el instante de arranque. No hace falta sustituir el binario. Si el binario está en `target/debug` o en `~/.local`, el usuario (y el bot) pueden sustituirlo: por eso la decisión niega binarios escribibles por el usuario.

Coste: bajo. Dependencia: Linux. En los tests el par es el propio test: hace falta un doble, no un polkit real. Si `/proc` no se puede leer, se niega.

Sirve como primer nivel. Sola, no cumple la issue: la prueba de aceptación pide que el mismo UID, con la CI verde y el SHA correcto, no fusione.

### C. Confirmación en un canal emparejado (Telegram u otro)

Cubre: el shell local, siempre que completar la acción solo valga un mensaje del usuario emparejado que llega por la conexión de la pasarela, no un `AnswerQuestion` en el socket. El bot no tiene la sesión de Telegram de la persona.

No cubre: estar sin red, sin emparejar, o con el móvil también comprometido. La persona puede pulsar «sí» en una notificación vaga: el texto tiene que llevar SHA y comando, y un nonce de un solo uso. La clave HMAC de los botones está hoy en SQLite (`gateway.card_signing_key` en `daemon_settings`): el mismo UID puede leerla. No importa si el socket no puede completar la acción y el evento solo entra por la pasarela. Hoy el socket sí puede: `approve_merge` y `AnswerQuestion` no pasan por Telegram. Las pasarelas ya se niegan a secretos, formularios y aprobaciones que no son de bajo riesgo (`app_only` en `hub/gateways/actions.rs`).

Coste: medio, reutilizando emparejamiento y botones. Uso: peor en el escritorio (el móvil para cada fusión). Dependencia: pasarela configurada. Si no hay, se niega. Buena como camino opcional cuando no se está en el asiento. Mala como único camino.

### D. polkit u otro diálogo del sistema

Cubre: el caso del bot que ejecuta la CLI o habla el socket. El diálogo lo pinta un agente que el bot no ha lanzado. Con `ptrace_scope` 1 no puede engancharse a ese agente.

No cubre: que no haya agente (entonces hay que negar, no seguir), ni que la persona acepte sin leer. Un bot puede inundar de diálogos: hace falta un límite y que el texto sea del daemon.

Coste: medio. Una acción polkit, una llamada, un agente en la sesión. Dependencia: polkit (en esta sesión está `polkitd`; no se vio un agente gráfico). Sin agente, fallo cerrado. `pkttyagent` no vale como sustituto silencioso: un bot no debe poder contestar por la tty que él controla.

### E. Combinaciones

- A+B: sigue sin acto humano. Descartada.
- B solo: para al script suelto y no al `omabot merge` lanzado por el bot. No basta para la prueba de la #451.
- C solo: inutilizable sin móvil y sin añadir nada frente al socket local, que hoy rodea la pasarela.
- D solo: el bot abre diálogos aunque su ejecutable sea cualquiera. Mucho ruido.
- B+D: lo que se decide. B evita que un script dispare el diálogo; D evita que ejecutar la CLI oficial cierre la acción.
- B+C: válida si se prefiere el móvil al diálogo local. Peor para quien está sentado en la máquina.
- B+D, y C como alternativa si no hay agente: más código, y dos sitios donde la persona puede confirmar. Se deja como opción explícita, no como defecto.

## Qué se protege, y con qué nivel

Nivel alto (atadura del proceso y polkit; sin agente, negar). Un mismo UID con `hello` de la CLI no basta. Tampoco `approval_answer` del Coordinador, ni un botón de pasarela, ni «recordar»:

- `approve_merge`. Siguen el SHA, la CI y el no poder recordarlo (ADR 0005).
- Ejecutar un instalador o actualizador de motor, cuando exista (el botón de la #502). Mientras tanto el código sigue sin ejecutarlo (`crates/omabot-engines/src/install.rs`). `sudo` y pacman no los corre el daemon: se quedan en copiar o en una terminal, como ya dice la #502.
- `SetPermissionRules`, `SetPermissionMode`, `SetApprovalReview`.
- `AnswerQuestion`, `AnswerQuestions` y `AnswerForm` cuando la pregunta es una aprobación, una concesión o un secreto. El resto de preguntas (un texto libre de `ask_human`) puede seguir en el nivel medio para no pedir polkit por cada duda.
- `ProvideSecret`, `VaultSave`, `VaultRemove`, `VaultGrant`.
- `SetEngineConfig`, `SetClaudeSetupToken`, `SavePlugin`, `SetBotForgeToken`, `DeletePlugin` cuando hay token.
- `OpenAiApiConfigure` y `OpenAiApiToken` (revelar el token de la API local).
- `GatewayConfigure` cuando trae token.
- `SessionHandoff` y `TaskSessionHandoff`.
- `Stop` con `all`, `ApplyTeam` con capacidades, `SetFront` con `grant_coordination`.
- `FreeSpace` con `dry_run: false` y `StopProcesses`.

Nivel medio (solo la atadura del proceso: no es `omabotd`, no hay `LD_PRELOAD`, el binario no es escribible). Sin polkit, para no preguntar en cada mensaje:

- `SendMessage`, crear y editar bots, memoria, rutinas, ficheros de identidad.

Residual aceptado: un bot que ejecute la CLI oficial puede hacer eso. Es el mismo poder que ya tiene un shell de este usuario sobre muchos ficheros. No es lo que el producto llama «autorización humana».

Nivel bajo (solo el UID, como ahora): lecturas, `merge_readiness`, `doctor`, listados. `VaultList` no devuelve valores.

`grant_forbidden` (`hub/approvals.rs`) sigue impidiendo «recordar» fusionar, empujar a `main`, secretos y parar el daemon. No sustituye este ADR: impide la concesión duradera, no que otro proceso conteste una sola vez.

## Consecuencias

Se puede cumplir la prueba de la #451: mismo UID, CI verde, SHA correcto, sin acto humano verificable, y el merge no ocurre. Los tests actuales solo niegan al puente MCP y a una conexión sin `hello` (`tests/merge_approval.rs`).

Cada fusión y cada cambio de reglas pide un diálogo. Es el coste. Sin agente de polkit el escritorio no puede fusionar desde la app: hay que instalar un agente (en Omarchy, el que use la sesión) antes de encender esto fuera de los tests.

Los binarios de desarrollo, escribibles por el usuario, no pasan la atadura. Hace falta una excepción explícita y ruidosa, apagada en cualquier daemon que tenga token de forja real. Si no, el daemon de `scripts/dev.sh` no podría ni pedir.

El acto humano no viaja en un secreto que el bot pueda leer del llavero. Por eso no se reabre el ADR 0006.

## Qué pasa con el ADR 0005

No se reabre y no se reescribe su decisión. Sigue siendo: la persona aprueba ese SHA, ningún bot tiene herramienta de merge, no se recuerda, la forja recibe el SHA esperado.

Lo que cambia es la implementación que el 0005 no fijó. Su sección de consecuencias ya dice que admitir el parámetro en la forja no demuestra que el daemon autentique a la persona. Este ADR define esa autenticación.

Al aceptarse, el 0005 recibe un solo añadido clerical en su evidencia: una frase que apunta aquí. Sin tocar el texto de la decisión.

`docs/invariantes.md` y el párrafo de merge de `docs/nucleo.md` se actualizan en el mismo cambio que el código, no antes: hoy describen el hueco y deben pasar a describir la prueba nueva.

## Contención de procesos

No forma parte de esta decisión. Autorizar no es poder matar el árbol, y un cgroup no demuestra que haya una persona.

Hoy cada motor va en su grupo (`process_group(0)` en `crates/omabot-engines/src/process.rs`) y al cancelar se señala el grupo. Un hijo que haga `setsid` o `setpgid` se sale. El PR #511 lo marca como segundo bloqueo para el día en que el daemon ejecute un instalador.

Cuando haga falta, en una issue distinta y después de este ADR: lanzar ese proceso con `systemd-run --user --scope` y matar el scope, que sí se lleva por delante a quien cambió de sesión. systemd ya está en este escritorio. Un espacio de PID aísla más y estorba a un instalador que necesita la sesión; no es el primer paso. El suelo de seguridad ya trata `systemd-run` como envoltorio: la contención la aplica el daemon, no una orden del bot.

Sin esta contención no se ejecuta el instalador de la #502, aunque el ADR de autorización ya esté aceptado. Las dos piezas son independientes y las dos hacen falta para reabrir esa vía.

## Despliegue

1. **p0. Atadura del par, sin cambiar quién puede fusionar.** `server.rs` y `hub/clients.rs`. Guardar pid, arranque y exe. Hecho cuando `list_clients` lo enseña y un test lee un par falso.
2. **p0. `approve_merge` con los dos niveles.** Doble de polkit en tests, sin un polkit real. Hecho cuando un cliente del mismo UID, presentado como la CLI, con CI verde y el SHA bueno, recibe `forbidden` si no hay acto humano; MCP y anónimo siguen negados; un SHA viejo sigue en `conflict`.
3. **p1. El mismo cierre en el resto del nivel alto**, en tres cortes: respuestas de aprobación y reglas; secretos, bóveda y tokens; cesión de terminal, parar todo, borrar disco y procesos. Cada corte niega el socket solo y deja pasar el doble de polkit.
4. **p1. Agente y límite.** Acción polkit instalada con el paquete, texto del daemon, tope de diálogos por minuto. Sin agente, negar con un mensaje que dice que falta. Hecho cuando un test del doble cubre «agente ausente».
5. **p2. Documentación.** El puntero de una frase en la evidencia del 0005, y se actualizan `docs/invariantes.md`, `docs/amenazas.md` y `docs/nucleo.md`.
6. **p2. Excepción de desarrollo**, apagada por defecto, imposible de encender a la vez que un token de forja de producción. Decisión de la persona antes de implementarla.
7. **p3. Pasarela como camino alternativo**, solo si se elige en las preguntas de abajo. No entra en el defecto.
8. **Aparte, p1 cuando se retome la #502.** Contención por cgroup. No bloquea los pasos 1 a 5.

## Respuestas de la persona

La persona aceptó la decisión tal como se propuso (2026-12-09). Las tres preguntas abiertas quedan así:

1. El defecto es polkit en el asiento. El móvil emparejado no entra en el defecto (paso 7, solo si se pide).
2. La excepción para binarios de desarrollo existe, apagada por defecto e imposible de encender con un token de forja de producción (paso 6).
3. El nivel medio (enviar mensajes, editar memoria) se queda sin diálogo.

## Evidencia

- `crates/omabotd/src/server.rs` (UID) y `crates/omabotd/src/hub/merge.rs` (nombre de `hello`).
- `docs/invariantes.md`, hueco «Autorización local».
- `docs/adr/0005-merge-humano-ligado-a-sha.md` y `docs/adr/0006-secretos-en-llavero.md`.
- `docs/amenazas.md` (bóveda y API local: el mismo UID ya se declara fuera de su protección).
- `crates/omabot-engines/src/process.rs` y `install.rs` para la contención y para no ejecutar instaladores todavía.
- Issue #451, issue #502, PR #511.
