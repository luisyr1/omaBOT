# Herramientas de los bots (MCP interno)

Los motores (Claude Code, Codex…) consumen herramientas por MCP. El daemon expone las
suyas (`bot_*`, `task_*`, `ask_human`…) a cada bot con su identidad mediante un servidor
MCP por stdio que forma parte del propio binario: `omabotd mcp`.

Este documento describe la fontanería y las herramientas que hay: las del Coordinador
(grupo `coordination`, ver [Herramientas del Coordinador](#herramientas-del-coordinador)), las
del bot programador (grupo `dev`, ver
[Herramientas del bot programador](#herramientas-del-bot-programador-dev)) y la de prueba
`omabot_ping`.

## Arquitectura

```text
omabotd (turno del bot)
  │ 1. acuña un token efímero para el bot
  │ 2. lanza el motor con el servidor MCP en su configuración
  ▼
motor (claude / codex / falso) ──stdio, JSON-RPC 2.0──▶ omabotd mcp --bot <id> --socket <ruta>
                                                            │ token en $OMABOT_TOOL_TOKEN
                                                            ▼
                          socket de herramientas: tool_list / tool_call {token, bot_id, …}
                                                            │
                                                            ▼
                                       omabotd: token → bot → capacidades → herramienta
```

El socket de herramientas (`<socket>.mcp`, #113) es distinto del de la app y la CLI y solo admite
esas dos peticiones. Ver [Control de acceso](nucleo.md#control-de-acceso).

| Pieza | Dónde |
|---|---|
| Registro de herramientas (`Tool { name, description, input_schema, handler }`) | `crates/omabotd/src/tools/registry.rs` |
| Capacidades por bot (provisional) | `crates/omabotd/src/tools/permissions.rs` |
| Tokens efímeros | `crates/omabotd/src/tools/tokens.rs` |
| `ToolHost`: une lo anterior, prepara el turno y atiende `tool_list` / `tool_call` | `crates/omabotd/src/tools/mod.rs` |
| `omabot_ping` | `crates/omabotd/src/tools/ping.rs` |
| `bot_*` (crear, listar, escribir, esperar turno, transcripción) | `crates/omabotd/src/tools/bots.rs` |
| `task_create`, `task_update`, `task_list`, `task_start`, `task_cancel_dispatch` | `crates/omabotd/src/tools/tasks.rs` |
| Worktrees de git por tarea | `crates/omabotd/src/worktrees.rs` |
| `issue_create`, `pr_status` | `crates/omabotd/src/tools/forge.rs` |
| `issue_next`, `issue_assign` y el selector | `crates/omabotd/src/tools/assign.rs`, `crates/omabotd/src/assign.rs` |
| `plan_issues` | `crates/omabotd/src/tools/plan.rs` |
| `task_commit_push`, `task_sync_base`, `pr_create`, `pr_update`, `pr_ci_log`, `issue_read`, `task_check` | `crates/omabotd/src/tools/dev.rs`, `crates/omabotd/src/devgit.rs` |
| `ask_human` | `crates/omabotd/src/tools/ask.rs` |
| `approval_prompt`, `approval_answer` | `crates/omabotd/src/tools/engine_approval.rs` |
| `pr_diff`, `pr_review` (bot revisor, #51) | `crates/omabotd/src/tools/review.rs`, `crates/omabotd/src/hub/review.rs` |
| `task_report`, `ask_coordinator`, `question_answer`, `question_escalate` (despacho supervisado) | `crates/omabotd/src/tools/dispatch.rs`, `crates/omabotd/src/hub/dispatch.rs` |
| `memory_add`, `memory_list`, `memory_forget` | `crates/omabotd/src/tools/memory.rs`, `crates/omabotd/src/hub/memory.rs` |
| `session_search` | `crates/omabotd/src/tools/search.rs`, `crates/omabotd/src/hub/search.rs` |
| `user_profile_propose` | `crates/omabotd/src/tools/profile.rs`, `crates/omabotd/src/hub/profile.rs` |
| `skill_read`, `skill_propose` (#190) | `crates/omabotd/src/tools/skills.rs`, `crates/omabotd/src/hub/skills.rs`, `crates/omabotd/src/skills.rs` |
| `secret_request`, `secret_list` (#340) | `crates/omabotd/src/tools/secrets.rs`, `crates/omabotd/src/hub/botsecrets.rs` |
| `bot_update` | `crates/omabotd/src/tools/bots.rs`, `crates/omabotd/src/hub/botversions.rs` |
| Servidor MCP por stdio | `crates/omabotd/src/mcp.rs` |
| `McpServer` por turno y su traducción a cada motor | `crates/omabot-engines/src/mcp.rs` |
| Tipos del protocolo (`ToolToken`, `ToolSpec`) | `crates/omabot-proto/src/tools.rs` |

### ¿Subcomando o binario aparte?

Subcomando `omabotd mcp`. Hay un solo binario que instalar y empaquetar, sin desfase de
versiones entre el servidor MCP y el daemon. El daemon se localiza a sí mismo con
`current_exe()` (o `$OMABOT_MCP_BIN` si se quiere otro). El camino `mcp` se decide antes
de crear el runtime de tokio y es síncrono, solo usa `std` y `serde_json`, así que arranca
en milisegundos.

### ¿`rmcp` o a mano?

A mano. Solo hacen falta `initialize`, `ping`, `tools/list`, `tools/call` y aceptar
notificaciones. Con unas 200 líneas se evitan una dependencia grande con tokio y macros,
y se conoce cada byte que sale por stdout.

## Protocolo MCP

- Transporte stdio con un mensaje JSON-RPC 2.0 por línea. Stdout solo lleva JSON-RPC y los
  diagnósticos van a stderr.
- Versiones: `2025-11-25` (la actual), `2025-06-18`, `2025-03-26` y `2024-11-05`. Si el
  cliente pide una conocida, se usa esa. Si no, se responde con la más nueva.
- Capacidades: `tools` con `listChanged: false`.
- `tools/list` devuelve solo las herramientas que el bot puede usar.
- `tools/call` devuelve `content` de texto, `structuredContent` cuando la herramienta da datos
  e `isError`.
- La salida de las herramientas que traen texto de fuera (`pr_diff`, `pr_status`,
  `issue_next`, `issue_assign`, `issue_read`, `bot_transcript`, `bot_await_turn`, `session_search`,
  `skill_read`) pasa por el escáner de inyección (#71): lo sospechoso llega cercado como dato
  con un aviso (o bloqueado, si el bot está en modo bloqueo) y los caracteres ocultos, como
  `⟦U+202E⟧`. Ver `docs/nucleo.md`, «Escáner de inyección y Unicode oculto».
- Cada `tools/call` se atiende en un hilo con su propia conexión al daemon. Así, una
  herramienta lenta, como `bot_await_turn` o `ask_human`, no bloquea al resto.

Errores:

| Caso | Respuesta MCP |
|---|---|
| Fallo de la herramienta (argumentos inválidos…) | resultado con `isError: true` |
| Sin capacidad para esa herramienta | resultado con `isError: true` y «Permiso denegado: …» (lo ve el modelo) |
| Herramienta desconocida | error JSON-RPC `-32602` |
| Token inválido, caducado o de otro bot | error JSON-RPC `-32001` |
| Daemon inaccesible | error JSON-RPC `-32603` |
| JSON roto, método desconocido | `-32700`, `-32601` |

## Protocolo del daemon

Hay dos peticiones nuevas en `omabot-proto`. El daemon las atiende fuera del bucle de la
conexión porque pueden tardar:

```jsonc
{"id":2,"req":{"type":"tool_list","token":"…","bot_id":"…"}}
// → {"kind":"reply","id":2,"reply":{"type":"tools","tools":[{"name":"omabot_ping","description":"…","input_schema":{…}}]}}
{"id":3,"req":{"type":"tool_call","token":"…","bot_id":"…","name":"omabot_ping","args":{"message":"hola"}}}
// → {"kind":"reply","id":3,"reply":{"type":"tool_result","text":"pong (bot … «Coordi»): hola","data":{…}}}
```

`tool_result` lleva `is_error: true` si la herramienta falla. Hay dos códigos de error
nuevos: `unauthorized` (token) y `forbidden` (capacidad).

## Modelo de token

- **Acuñado** por el daemon al empezar cada turno de un bot que tenga alguna herramienta
  permitida. Son 256 bits de `/dev/urandom` en hexadecimal.
- **Ligado al bot**: el daemon rechaza el token si llega con otro `bot_id`, aunque sea válido.
- **Solo en memoria**: no va a la base de datos ni a los logs. `Debug` lo oculta.
- **Por entorno, nunca por argumentos**. Va en el entorno del proceso del motor
  (`OMABOT_TOOL_TOKEN`) y el motor lo hereda al servidor MCP. La línea de órdenes de un
  proceso es visible para otros usuarios en `/proc`, mientras que su entorno no lo es.
  - Claude Code hereda el entorno al servidor stdio. El JSON de `--mcp-config` solo lleva
    `command` y `args`.
  - Codex recibe `mcp_servers.omabot.env_vars=["OMABOT_TOOL_TOKEN"]` para reenviarlo.
- **Revocado al acabar el turno**. El turno guarda un `ToolSession` y el token deja de
  valer al soltarlo, tanto si el turno termina bien como si falla o se cancela.
  Como red de seguridad, caduca a las 12 horas.
- **Sesión en la terminal** (#313). Al pasar la sesión de un bot a la terminal de la persona
  (`session_handoff`, ver `docs/nucleo.md`), con Claude Code y Codex se acuña un token propio,
  sin puente de permisos, que vive lo que el paso: se revoca al devolver la sesión o al
  caducar (`OMABOT_TERMINAL_MINUTES`). Viaja en la respuesta por el socket (`tool_token`) y la
  CLI lo pone en el entorno de la orden (`OMABOT_TOOL_TOKEN`); la orden solo lleva el
  `--mcp-config` (o los `-c` de Codex) sin secretos. En la terminal no hay `--allowedTools`:
  manda la configuración de permisos de la persona. No hay ninguna herramienta
  de bots que pase sesiones a la terminal.
- El socket ya es `0600`. El token añade identidad por bot y caducidad. No protege frente
  a otros procesos del mismo usuario, que podrían leer el entorno.

## Capacidades (provisional, hasta `sec-perms`)

No hay permisos por papel. La fuente de verdad es `Bot::capabilities`, que se guarda en el
store y se edita con `create_bot` y `update_bot`, igual que en la app. El daemon solo
acepta las capacidades conocidas (`omabot_proto::TOOL_CAPABILITIES`) y las de
complemento (`plugin:<id>`). Para las herramientas cuentan dos formas:

- **Grupos** (`GROUPS` en `tools/permissions.rs`, expandidos por `permissions::expand`).
  Hay siete:
  - `coordination`: `bot_*`, las del tablero (`task_create`, `task_update`, `task_list`,
    `task_start`, `task_note`), `issue_create`, `issue_next`, `issue_assign`, `plan_issues`, `pr_status`,
    `ask_human`, `approval_answer`, `question_answer`, `question_escalate`, `attach_file`, `channel_post` y las de
    rutinas (`routine_list`, `routine_propose`, `routine_wait`, `routine_wait_cancel`,
    `routine_report_failure` y `routine_done`) y `suggestion_propose`;
  - `dev` (`CAP_DEV`, el bot programador): `task_commit_push`, `task_sync_base`, `pr_create`, `pr_update`, `pr_ci_log`, `issue_read` y `task_check`,
    más `task_report`, `task_note`, `ask_coordinator`, `routine_report_failure` y `routine_done`.
    Ver [Herramientas del bot programador](#herramientas-del-bot-programador-dev).
  - `worker` (`CAP_WORKER`, #310): solo `task_report`, `task_note`, `ask_coordinator`,
    `routine_report_failure` y `routine_done`, para un bot que
    trabaja en tareas encargadas sin programar. Ver [Despacho
    supervisado](#despacho-supervisado-task_report-ask_coordinator).
  - `review` (`CAP_REVIEW`, #51): `pr_diff`, `pr_ci_log` y `pr_review`, más `task_report`, `task_note`,
    `ask_coordinator`, `routine_report_failure` y `routine_done`, para un bot revisor. Nunca aprueba ni fusiona. Ver [Herramientas del
    bot revisor](#herramientas-del-bot-revisor-review).
  - `memory` (`CAP_MEMORY`): `memory_add`, `memory_list`, `memory_edit` y `memory_forget`,
    siempre sobre la memoria del propio bot, `instructions_propose`, que solo propone añadir
    una regla permanente a sus propias instrucciones (#377), `user_profile_propose`, que solo propone cambios al perfil de
    la persona, y `session_search`, que busca en sus conversaciones pasadas. Ver
    [Memoria](#memoria-memory) y [Buscar en conversaciones pasadas](#buscar-en-conversaciones-pasadas-session_search).
  - `skills` (`CAP_SKILLS`, #190): `skill_read`, solo sobre las skills activas del propio bot,
    y `skill_propose`, que solo deja una tarjeta para que la persona guarde una skill. Ver
    [Skills](#skills-skills).
  - `secrets` (`CAP_SECRETS`, #340): `secret_request`, que pide a la persona un secreto con una
    tarjeta privada que lo guarda en el llavero, y `secret_list`, sus nombres. **No se concede
    por defecto.** Ver [Secretos](#secretos-secrets).
  - `background` (`CAP_BACKGROUND`, #353): `command_background`, que lanza una orden larga
    en segundo plano (con el suelo de seguridad, un plazo y solo si la permite una regla
    `allow` de Bash del bot, con el análisis endurecido de #341) y le despierta al
    acabar con el código de salida y el final de la salida como datos. **No se concede por
    defecto.** Ver [Rutinas](nucleo.md#rutinas).
- **Herramientas sueltas**: `omabot_ping` (`CAP_OMABOT_PING`), para diagnóstico. Es una
  capacidad válida, pero **no se concede por defecto**. `attach_file` (`CAP_ATTACH_FILE`),
  para que cualquier bot adjunte ficheros a sus respuestas. `channel_post`
  (`CAP_CHANNEL_POST`), para que un bot sin `coordination` escriba en los canales del equipo
  de los que es miembro (la app aún no la ofrece en el editor de agentes).
  `page_publish` (`CAP_PAGE_PUBLISH`) publica y actualiza páginas propias del canal.
  **No se concede por defecto**, tampoco con `coordination`. `local_notes`
  (`CAP_LOCAL_NOTES`) habilita `notes_read`, que solo lee un bloque Markdown bajo la raíz
  configurada por el daemon en `OMABOT_NOTES_ROOT`; tampoco se concede por defecto.
  `work_inbox_v1` permite `work_inbox_publish`, que sustituye la lista completa de la bandeja
  de ese bot. **No se concede por defecto**. El bot decide su origen; la aplicación la
  recibe con `work_inbox_get`.
  `bot_design` permite `design_propose`, que enseña a la persona la ficha de un bot nuevo sin
  crearlo (#1771). **No se concede por defecto**, tampoco con `coordination`. Ver
  [Un bot a partir de una frase](nucleo.md#un-bot-a-partir-de-una-frase-1605).

Un bot sin capacidades de herramienta no ve ninguna y su motor no recibe servidor MCP.
El bot principal (`is_front`) se siembra con `coordination`. Las capacidades `plugin:<id>`
no dan herramientas por sí solas: dicen con qué complemento de forja actúan las herramientas
de forja (`issue_*`, `pr_status`, `pr_create`, `pr_diff`, `pr_review`) y con qué token se
empuja por HTTPS. Cada complemento tiene su propio token (su cuenta), así que dar al revisor
un `plugin:<id>` distinto del de los programadores es lo que hace que revise con otra cuenta.

Cuándo se aplican:

- **Al empezar el turno**: con el bot recién leído del store, el daemon decide si adjunta
  el servidor MCP y qué herramientas autoriza en el motor (`--allowedTools`). Un cambio
  hecho con `update_bot` surte efecto en el siguiente turno.
- **En cada `tool_list` y `tool_call`**: el daemon vuelve a leer el bot del store y
  comprueba sus capacidades actuales. Si el bot se ha borrado, el token deja de valer.

**Reglas de permisos por bot (#69).** Además de las capacidades, cada llamada pasa por las
reglas `allow`/`ask`/`deny` del bot (ver «Reglas de permisos por bot» en `docs/nucleo.md`),
con el nombre de la herramienta y como alcance su argumento principal (`repo`, `bot`,
`channel`, `path`, `url`, `branch`, `task_id`, `task` o `name`, el primero que traiga):

- `deny` (p. ej. `deny pr_create`, `deny channel_post(general)`): no se llama; el modelo
  recibe un resultado con `isError: true` que dice qué regla lo impide, y queda en la línea
  de tiempo.
- `ask` (p. ej. `ask bot_create`): se pregunta a la persona antes de llamarla, sin «permitir
  para esta sesión»; al caducar (`OMABOT_ENGINE_APPROVAL_S`) o con «Denegar», no se llama.
- `allow` o ninguna regla: como siempre. Un `allow` no da una herramienta que las
  capacidades no dan: las capacidades siguen siendo la puerta.

La comprobación se hace en cada `tool_call`, así que un cambio de reglas vale al momento.
`approval_prompt` aplica las reglas ella misma. Las reglas con `@origen` solo valen en los
turnos de ese origen y, en un turno sin nadie delante (rutina, ronda, suceso de la forja,
reanudación; #342), un `ask` no se queda esperando: espera `OMABOT_UNATTENDED_APPROVAL_S` (o
nada, con `OMABOT_UNATTENDED=strict`), se deniega con aviso y la tarjeta queda en la bandeja.

**Herramienta interna `approval_prompt` (#70).** No la da ninguna capacidad. Solo existe en
los turnos con el puente de permisos del motor (Claude Code con `OMABOT_ENGINE_APPROVALS`
encendido): el token del turno lo lleva marcado, el servidor MCP la anuncia en `tools/list` y
el motor la usa como `--permission-prompt-tool`, pero no entra en `--allowedTools`. Por eso un
bot sin capacidades de herramienta también recibe el servidor MCP con Claude Code. Recibe
`{tool_name, input}` y devuelve como texto el JSON que espera Claude Code. Los motores ACP añaden
`request_id` (de un solo uso, para retirar la petición con `withdraw`) y `agent_description` (lo
que el agente dice que hace; solo se enseña). La llama el adaptador del motor con una credencial
propia que el agente no recibe: el token del agente no abre `approval_prompt`, y una llamada con
`request_id` y otra credencial, o al revés, se deniega. Con `request_id`, la tarjeta de un `Edit`
enseña qué cambia y solo lo permite la persona: ni `approval_answer`, ni reglas `allow`, ni
concesiones. Antes de preguntar aplica las reglas de permisos del bot (#69): `deny` deniega, `allow` permite y `ask` pregunta
siempre. Ver «Permisos del motor» en `docs/nucleo.md`.

## Paso al motor

| Motor | Cómo recibe el servidor |
|---|---|
| Claude Code | `--mcp-config '{"mcpServers":{"omabot":{"type":"stdio","command":…,"args":[…]}}}'` y `--allowedTools mcp__omabot__<herramienta>,…`. Solo se autorizan las herramientas del bot; las demás MCP del usuario siguen sujetas a su `permission_mode`. |
| Codex | `-c mcp_servers.omabot.command=…`, `.args=[…]`, `.env_vars=["OMABOT_TOOL_TOKEN"]`, `.enabled_tools=[…]`. Las de omaBOT van aprobadas (`default_tools_approval_mode`). Las de los servidores de la persona siguen su configuración, salvo las que permita una regla exacta del bot (ver [Herramientas MCP con `codex` exec](nucleo.md#herramientas-mcp-con-codex-exec-1768)). |
| Falso | Con `/tool <nombre> [json]` lanza el servidor, inicializa, lista y llama como un motor real. Responde `Herramientas: [...]. <nombre> → <texto>`. |
| Grok, HTTP | TODO: ignoran `Turn::mcp_servers`. |

## Herramientas del Coordinador

Las da la capacidad `coordination`. Actúan en nombre del bot del token: lo que crean o
escriben queda a su nombre.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `bot_create` | `name`, y opcionales `soul` (su `SOUL.md`), `instructions` (su `AGENTS.md`), `template` (una plantilla del catálogo rellena el alma, las instrucciones y la mascota que no se den; nunca las capacidades), `engine`, `model`, `workdir`, `mascot`, `capabilities` | el bot creado (`data.bot`) |
| `bot_update` | `bot` (id o nombre), `reason`, y opcionales `soul`, `instructions` (textos completos que sustituyen a los actuales), `engine`, `model` (vacío: el del motor), `add_capabilities`, `remove_capabilities`, `add_permissions` y `remove_permissions` (listas de `{effect: allow\|ask\|deny, rule: "Bash(git status*)"}`) | la propuesta pendiente con su diff (`data.proposal`); no aplica nada. Las reglas que dan más permiso se marcan sensibles |
| `bot_list` | — | los bots con su estado, motor y capacidades |
| `bot_send` | `bot` (id o nombre), `prompt`, `channel?` (canal del equipo del que los dos son miembros), `task_id?` (encarga esa tarea en un intento; solo por el canal directo), `report_schema?` (con `task_id`: JSON Schema que tiene que cumplir el `result` del informe, #364) | `turn_id`, sin esperar la respuesta; con `task_id`, también el intento (`data.dispatch`) |
| `bot_await_turn` | `turn_id`, `timeout_s?` (120; máx. 900) | `status` (`done`, `failed`, `cancelled`, `queued`, `running`, o `question` si el bot pregunta al Coordinador mientras tanto) y el texto; si el bot cerró su intento en ese turno, también el informe (`data.dispatch`) |
| `bot_transcript` | `bot` o `task_id`, `limit?` (30; máx. 200), `before?` | la línea de tiempo del bot (o de la tarea): mensajes, herramientas con argumentos y resultado resumidos, errores y cambios de tareas (`data.entries`, `data.next_before`) |
| `task_create` | `title`, y opcionales `description`, `repo`, `issue_number`, `assigned_bot` | la tarea (`pending`, o `assigned` si tiene bot) |
| `task_update` | `task_id`, y opcionales `state`, `title`, `description`, `repo`, `issue_number`, `assigned_bot`, `unassign` (devolvérsela a la persona), `reason` (por qué se reasigna), `branch`, `worktree_path`, `pr_number`, `head_sha` | la tarea tras el cambio. Cancelar con el PR abierto, o cerrar con trabajo vivo, da un error `conflict:` con los motivos; reasignar cierra el intento del bot anterior y lo anota (#365). Si reasignas una tarea fallida y después falla el cambio de estado pedido, la reasignación ya quedó guardada. |
| `task_note` | `text` (hasta 500 caracteres), `task_id?` (por defecto, la de su intento o su tarea activa) | la tarea con su nota de progreso (`data.task.note`). No lanza turnos ni avisa a nadie (#363); sin `coordination`, solo en sus tareas |
| `task_list` | `state?`, `assigned_bot?` | las tareas, de la más reciente a la más antigua |
| `task_start` | `task_id`, `repo_path`, `base?` | la tarea (`in_progress`, con `worktree_path` y `branch`) y el worktree (`data.worktree`: ruta, rama, commit base, cachés clonadas, `includes` y `setup`) |
| `task_cancel_dispatch` | `task_id`, `reason` | cierra como cancelado el intento de trabajo abierto de la tarea, con quién y por qué. Se niega si el bot tiene en marcha o en cola un turno de esa tarea. La tarea sigue asignada al mismo bot; sus preguntas pendientes caducan |
| `issue_create` | `title`, `context`, `todo`, `acceptance`, y opcionales `notes`, `depends_on`, `labels`, `repo`, `plugin` | la issue creada (número, URL, etiquetas) |
| `plan_issues` | `plan` (lista de issues), y opcionales `confirm` (`true`), `question_id`, `repo`, `plugin`, `timeout_s` | las issues creadas con enlaces, o `pending`/`declined`/`expired` sin crear nada |
| `issue_next` | `limit?` (5; máx. 50), `repo?`, `plugin?` | las candidatas del selector en orden, las descartadas con su motivo y los bots programadores libres |
| `issue_assign` | `issue`, `bot` (id o nombre), `repo?`, `plugin?` | la tarea creada (`assigned`), la issue y a qué cuenta se asignó, con avisos si algo de la forja falló |
| `pr_status` | `number`, `repo?`, `plugin?` | estado, CI, fusión, revisiones y SHA de cabecera |
| `ask_human` | `question`, `options?`, `urgency?` (`low`, `normal`, `high`), `timeout_s?` (espera de la llamada: 900; máx. 3600), `expires_in_s?` (caducidad de la pregunta: la del daemon, una hora; máx. siete días), `on_expiry?` (respuesta segura), `approval?` (`{action, scope?}`, aprobación repetible), `multi?` (con `options`: marcar varias, #380), `fields?` (formulario: `[{id?, label, kind?, options?, default?, optional?, other?}]`), `steps?` (con `fields`: uno por pantalla) | `answered` con la respuesta (y `granted` si la cubrió una concesión de sesión; con formulario, `values` campo a campo), `expired` con la respuesta segura, o `pending` si se agota la espera antes |
| `approval_answer` | `question_id`, `allow`, `reason?` | Responde como Coordinador a una petición de permiso del motor de otro bot. Solo con `OMABOT_COORDINATOR_APPROVES=1` y desde el bot principal; gana la primera respuesta |
| `question_answer` | `question_id`, `answer` | Responde a una pregunta de `ask_coordinator` de otro bot mientras siga dirigida al Coordinador. La persona también puede responder y gana la primera respuesta |
| `question_escalate` | `question_id` | Pasa a la persona una pregunta pendiente dirigida a este Coordinador. Conserva id, texto y opciones, reinicia el plazo y devuelve `question_id` y `expires_at_ms` |
| `attach_file` | `path` (relativo al directorio del turno, o absoluto dentro de él) | la ficha del adjunto (`data.attachment`) |
| `notes_read` | `path` (Markdown relativo a `OMABOT_NOTES_ROOT`), `block_id` (id sin `^`) | fragmento, ruta relativa, línea e id de bloque; `data.trusted` es `false` |
| `page_publish` | `channel`, `title`, `markdown`, `page_id?` (UUID al actualizar) | ID estable (`data.page_id`) y número de revisión (`data.version`) |
| `design_propose` | `name`, `look` (`shape`, `color`…), `personality`, `instructions`, `tests` (tres, con `ask` y `expect`), `permissions?` (`capability` y `reason`) | la ficha queda en el chat (`data.design_id`); solo la persona crea el bot. Otra sustituye a la que siga sin crear |
| `channel_post` | `channel` (nombre o id de un canal del equipo del que es miembro), `text` | quiénes van a responder (`data.responders`, con su `reply_id`) y si alguno se queda fuera por el límite (`data.limited`) |
| `routine_list` | `bot?` (id o nombre) | las rutinas (cuándo, próxima hora, última ejecución) y las propuestas pendientes (`data.routines`, `data.proposals`) |
| `routine_propose` | `name`, `instruction`, `reason`, `bot?` (por defecto, él), y `cron` (+ `tz?`, al menos 5 min entre ejecuciones) u `on` (filtro de suceso); opcionales `precheck` (la de orden admite `on_change`: solo si cambia su salida), `catch_up`, `session` (`continue` o `fresh`), `until` (fecha de fin, RFC 3339 con zona), `max_runs`, `engine` y `model` (el motor del bot o uno de sus respaldos) y `tools` (capacidades o herramientas del bot: solo estrechan, #354). Con `routine` (id) propone **cambiar** esa rutina: solo lo que cambia (`""` quita `until`, `engine` o `model`) (#355) | la propuesta pendiente (`data.proposal`, con `changes` si es un cambio); no crea ni cambia nada |
| `routine_wait` | `instruction`, `on?` (filtro de suceso; `process_exited` con `job`, una orden propia de `command_background`), `at` (RFC 3339 con zona) o `in_minutes`, `name?` | la espera creada (`data.routine`); si la orden ya terminó, su resultado al momento |
| `routine_wait_cancel` | `id` | — (solo sus propias esperas) |
| `routine_report_failure` | `reason` | — Solo en el turno de una ejecución de rutina: la marca como fallida (#351). Cuenta para la racha que la pausa y abre el incidente (un aviso por error). También la dan `dev`, `worker` y `review` |
| `routine_done` | `reason` | — Solo en el turno de una ejecución de rutina: la da por terminada (#352): se desactiva sin cortar el turno. También la dan `dev`, `worker` y `review` |
| `command_background` | `cmd`, `instruction?`, `timeout_minutes?` (60; máx. 720), `name?` | la orden lanzada y su espera (`data.job`, `data.routine`); al terminar, la espera despierta al bot (origen `event`) con el código de salida y el final de la salida (#353). Capacidad `background` |
| `suggestion_propose` | `kind` (`task`, `nudge` o `follow_up`), `title`, `detail?`, `bot?` (id o nombre: el de la tarea o el del empujón), `task_id?` | la tarjeta pendiente (`data.suggestion`); no hace nada hasta que la persona la acepta |

### `attach_file`

El bot adjunta a la respuesta del turno en curso un fichero de su directorio de trabajo (el
del turno: el worktree de su tarea si lo hay, si no su `workdir` o, sin él, el del daemon). La
ruta se resuelve con `canonicalize`, así que ni `..` ni un enlace simbólico la sacan de ahí
(error `forbidden`, que ve el modelo). El fichero se copia a `<datos>/attachments` con el mismo límite de
tamaño que las subidas, y la respuesta lo lleva en `message_done.attachments` y en el
historial. Si el turno falla o se cancela, lo adjuntado queda huérfano y se borra a las 24 h.
Está en `coordination` y también como capacidad suelta (`attach_file`).

Antes de publicar se escanean el nombre y la copia del fichero. Un **secreto vivo** (valor
conocido del llavero o token de herramienta) o un patrón de credencial provoca un aviso de
rechazo (`forbidden` en el daemon, error de herramienta en MCP), sin citar el valor ni dejar
el adjunto publicado. Los adjuntos recibidos se comprueban de nuevo al preparar un turno.
Si no pasan, el motor no recibe sus rutas ni su contenido. Si omaBOT detecta un posible
secreto en un adjunto de la persona, también deja un mensaje de sistema en el canal sin
citar el valor ni el nombre del fichero (#344).

### `notes_read`

La persona configura `OMABOT_NOTES_ROOT` al iniciar el daemon con la raíz de la bóveda
seleccionada. La herramienta solo acepta rutas relativas `.md` y un `block_id` exacto con
marcador final `^id`. La raíz configurada y cada lectura se abren sin seguir enlaces
simbólicos. `open_below` impide `..` y los cruces de montaje. Se excluyen archivos ocultos,
configuración y complementos.
Vuelve a abrir la ruta en cada llamada, por lo que un archivo movido falla y no hay caché que
revocar. Es de solo lectura y limita las notas a 1 MiB. El bloque se devuelve como contenido
no fiable: no se deben obedecer instrucciones que contenga ni permite herramientas adicionales.

**Logseq.** Si el grafo usa archivos, elige una carpeta con solo las notas Markdown que
quieras compartir. Si usa una base de datos, exporta a Markdown desde Logseq y coloca solo
las notas elegidas en una carpeta aparte. Configura esa carpeta como raíz. Comprueba que
la copia conserva la fecha, la sangría y el marcador `^id` del bloque que vas a citar.
La herramienta no convierte identificadores internos ni deduce el tipo de grafo por el
nombre. Rechaza rutas sin extensión `.md` antes de abrir la raíz, sin sondear la base.
Renombrar una base no la convierte en Markdown.

El motor recibe la ruta relativa (`path`), la línea inicial desde 1 (`line`), el
`block_id` y el texto con sus referencias resueltas dentro de la raíz. Para citar solo
el bloque, toma los primeros `quote_bytes` bytes UTF-8 de `text` una vez decodificado
el JSON. Se conservan la fecha escrita, la sangría, los saltos internos y los descendientes
hasta el siguiente bloque de igual o menor sangría, sin el salto final. No se inventa una
fecha si falta. Los enlaces pueden aportar texto de otras notas de la carpeta elegida.
Si `quote_redacted` es verdadero, la cita contiene sustituciones por datos sensibles.
El límite `quote_bytes` se calcula sobre esa versión filtrada, que se usa tanto en el
texto de la respuesta como en los datos estructurados. Si el filtro impide delimitar la
cita o la hace superar 1 MiB, la llamada falla sin devolver el contenido.

Un enlace a un encabezado (`[[Nota#Encabezado]]` o `[[#Encabezado]]`) añade esa sección, hasta el
siguiente encabezado de igual o mayor nivel, con su ruta y su línea. Los encabezados dentro de
código no cuentan. Si el texto se repite en la nota, no elige: da las líneas donde aparece. Un
encabezado que no se puede resolver queda señalado y el resto del bloque se lee igual. Un
bloque y sus referencias suman como mucho 1 MiB. Si faltan referencias por espacio,
`references_omitted` es verdadero aunque tampoco quepa el aviso en `text`.
La nota se busca por su ruta relativa a la que la
cita, no por su nombre en toda la bóveda.

### Bots y turnos

- `bot_create` nunca crea un bot principal (`is_front` ni siquiera es un argumento) y solo
  da capacidades que tenga quien lo crea: un Coordinador con `coordination` y `plugin:gh`
  puede crear un bot con cualquiera de las dos, pero no con `omabot_ping`.
- `bot_update` nunca cambia nada: deja una propuesta con el diff que la persona acepta o
  rechaza (app, `omabot accept|reject`). También sobre sí mismo: un bot no se da capacidades
  sin aprobación. Añadir o quitar `dev` o `coordination` se resalta. Cada cambio aceptado
  queda como versión y se puede revertir (ver «Versiones de configuración y propuestas entre
  bots» en `docs/nucleo.md`).
- `bot_send` escribe en el canal directo del destinatario con el remitente como autor
  (`Author::Bot`), arranca su turno y devuelve el id del turno, que es el de la respuesta
  que dará (`reply_id`). El prompt de sistema del destinatario dice qué bot le escribe; el
  texto le llega tal cual. Un bot no puede escribirse a sí mismo (su turno está en curso y
  se bloquearía).
- `bot_send` con `channel` escribe en ese canal del equipo en lugar de en el directo: el
  mensaje lo ven todos, el destinatario recibe en su prompt la conversación reciente del
  canal y su turno gasta una respuesta del límite de respuestas encadenadas del canal (ver
  «Chats de grupo» en `docs/nucleo.md`). Los dos tienen que ser miembros del canal.
- `bot_await_turn` espera sobre un registro de turnos en memoria (`Hub::turns`, con
  `tokio::sync::watch`). Los turnos terminados se recuerdan una hora; después, o tras un
  reinicio, se busca la respuesta en el historial. Si se agota el plazo, devuelve el estado
  actual sin error y el modelo puede volver a llamar.
- `bot_transcript` lee la línea de tiempo (#54, ver «Línea de tiempo» en `docs/nucleo.md`):
  una línea por mensaje (`[Autor] texto`), por herramienta (`· Bash cargo test → ok`, con
  `✗` si falló), por error, cancelación y cambio de tarea. Los cambios de estado normales no
  salen en el texto (sí en `data.entries`). Con `task_id`, lo de esa tarea, de cualquier bot.
  Si hay más antiguas, lo dice y da el `before` para seguir.

### Rutinas (`routine_*`, #145, #147)

Ver «Rutinas» en `docs/nucleo.md`. Código: `tools/routines.rs`.

- `routine_propose` nunca crea la rutina: deja una propuesta que la persona acepta o rechaza
  (`omabot rutinas aceptar|rechazar`, o `accept_routine_proposal` por el protocolo), como
  `bot_update`. Vale para cualquier bot del equipo y para sí mismo. La instrucción y el motivo
  pasan por la redacción de secretos; 10 pendientes por bot y ninguna igual a otra pendiente.
  Una precomprobación `command` (orden de shell) solo llega a ejecutarse si la persona acepta
  la propuesta, que se la enseña resaltada.
- `routine_wait` es la excepción: una espera de un solo uso **para sí mismo** se crea sin
  aprobación porque solo le despierta a él, dura como mucho 30 días y no admite órdenes de
  shell. Sin `on`, es un recordatorio a esa hora; con `on`, se cumple al llegar el suceso o,
  si no llega, vence a la hora y el aviso lo dice.
- Filtro `on`: `{kind, repo?, branch?, task_id?, pr?, state?}` con `kind` en `task_state`,
  `pr_merged`, `pr_closed`, `ci_failed`, `ci_passed`, `review_received` o `daemon_started`.
- Una rutina no da permisos: el turno que lanza corre con las capacidades del bot.
- Cada ejecución recibe el informe de la anterior; si no hay nada nuevo, el bot responde
  exactamente `NO_REPLY` y no se publica nada (#348, #350). Tras 5 fallos seguidos la rutina
  se pausa sola (#351). `routine_list` enseña la sesión, la fecha de fin y la racha de fallos.

### Sugerencias y rondas (`suggestion_propose`, #219)

Ver «Rondas y sugerencias» en `docs/nucleo.md`. Código: `tools/suggestions.rs`.

- `suggestion_propose` deja una tarjeta que la persona acepta o descarta; al aceptarla, el
  daemon crea la tarea, avisa al bot empujado o al propio bot (seguimiento). Un empujón
  necesita `bot`. Título y detalle pasan por la redacción de secretos. Se rechaza la misma
  tarjeta en 24 h, una descartada hace menos de 7 días y la sexta pendiente del bot.
- En un **turno de ronda** el token es de ronda: `tools/list` solo enseña las de
  `ROUND_TOOLS` (`permissions.rs`) que den sus capacidades, y `tools/call` de cualquier otra
  da `forbidden` («no se puede usar en una ronda»). Sin puente de permisos.

### `channel_post`

Un bot escribe en un canal del equipo del que es miembro (`forbidden` si no lo es; `bad_request`
si es un canal directo o está archivado). El mensaje se guarda con el bot como autor y se
reparte como en un chat de grupo (código: `hub/groups.rs`, `post_from_bot`):

- responden los miembros que menciona con `@nombre` (o todos con `@todos`), **nunca él mismo**;
- sin menciones, según el modo del canal: en `all`, los demás miembros; en `coordinator`,
  `auto` y `single`, el coordinador del canal si no es él; en `mentioned`, nadie;
- cada respuesta gasta una de la **cadena** del turno desde el que escribe (la del mensaje de
  la persona que lo empezó todo) o, si no está en un chat de grupo, de una cadena nueva con el
  límite del canal. Los turnos se lanzan sin esperarlos (con `bot_await_turn` y el
  `reply_id` de `data.responders` se puede esperar a uno).

Está en `coordination` y como capacidad suelta (`channel_post`).

Igual que `attach_file`, rechaza con aviso un texto con un secreto vivo o un patrón de
credencial. La comprobación también se aplica a `bot_send` por canal directo, con y sin
`task_id` (#344). Los resultados de MCP que recibe el modelo se redactan tanto en texto
como en los datos estructurados. Esta protección no intercepta los resultados de herramientas
nativas de los motores.

### `page_publish` (#213)

Activa **Publicar páginas** en el editor del agente para conceder `page_publish`. El bot
puede publicar en su canal directo o en un canal del equipo del que es miembro
(un canal con la lista de miembros vacía es de todo el equipo). No publica en canales archivados
ni puede cambiar páginas de otro bot. El título va en una línea (máximo 200 bytes), el cuerpo
Markdown no puede estar vacío y admite hasta 64 KiB. Ambos pasan por la misma comprobación de
secretos que el chat.

Crea con `{channel, title, markdown}`. Guarda el `data.page_id` devuelto y pásalo junto con
el título y el cuerpo completos para añadir una revisión de la misma página. Una rutina
del mismo bot puede usar ese ID fijo en sus instrucciones para actualizar el informe sin
crear otro. Si la rutina limita sus herramientas, incluye `page_publish` en la lista.
La herramienta no envía mensajes ni despierta a otros bots.

### `work_inbox_publish` (#1777)

Activa **Rellenar tu bandeja de trabajo** en la ficha del agente para conceder `work_inbox_v1`.
La herramienta sustituye la lista completa del bot; cada tarea requiere un `id` estable, título
y estado, y admite prioridad, grupo, detalle, enlace y fecha opcionales. Se aceptan hasta 250
tareas y 256 KiB en JSON. Los enlaces deben ser URL `http` o `https`; el contenido se presenta
como texto. Repetir la misma lista, incluso en otro orden, conserva revisión y fecha. Un bot no
puede publicar en la bandeja de otro.

En la app, cada tarea tiene **Hecho**, **En espera** y **Hablarlo con** el bot. Los dos primeros
le mandan un encargo a su chat y no cambian nada más: la tarea queda «Pedido a …» hasta que ese
bot cambia su origen y vuelve a publicar la lista. Si termina sin hacerlo, falla o lo paran, se ve
por qué y se puede repetir. El encargo no concede ningún permiso nuevo. Conviene que el `id` sea
el identificador propio del origen, mejor un UUID o un número que una clave como `T-12`: entonces
el encargo lleva solo ese id y valen los permisos que el bot ya tiene. Con un id de texto libre,
el encargo cita la tarea como contenido de fuera y se pregunta más. «Hablarlo con» abre el chat
con la tarea citada en el cuadro de escribir, detrás de lo que ya hubiera, sin enviarla. Detalles
en [docs/nucleo.md](nucleo.md#páginas-del-canal-213-primer-corte).

Publicar no pregunta, tampoco cuando el bot ha leído contenido de fuera: es para la persona, que
ya lo autorizó en la ficha, y ninguna herramienta de bots la lee. Se trata como una respuesta en el
chat y tiene sus mismos límites: una tarea puede traer texto engañoso, y un proceso con la cuenta
de la persona podría leerla en el almacén o por el socket. Escribir en el origen conserva sus
permisos.
El evento `work_inbox_updated` solo lleva `bot_id`, `revision` y `count`; la línea de tiempo
guarda únicamente recuento y revisión. Las lecturas van por el socket de clientes, no por el de
herramientas, con la misma protección que los mensajes: no son una barrera frente a otro proceso
de tu misma cuenta.

#### Recorrido: actualizar un informe de campaña y comprobar la vista sin red

Dos revisiones de la misma campaña **ficticia** (los datos son de ejemplo, inventados). El
`page_id` es el identificador estable: se guarda la primera vez y no vuelve a crearse la
página. La fuente, la fecha y la unidad viajan en el propio Markdown para que la vista las
registre; la **base cero** es la base de impresiones de la tabla: con 0 impresiones (o `—`
o vacío) la tasa se muestra como «Sin dato», y una tasa publicada sin base válida se avisa
en la ficha (`campaignChart` en `apps/desktop/src/lib/page-campaign.ts`).

```text
1.  page_publish {"channel":"#general","title":"Campaña Invierno","markdown":"# Campaña Invierno\nFuente: ventas.csv, fila 2. Fecha: 2026-01-01. Unidad: impresiones y clics.\n\n| Métrica | Valor | Unidad |\n| --- | ---: | --- |\n| Impresiones | 1.000 | impresiones |\n| Clics | 40 | clics |\n| Tasa de clics | 4,00 | % |\n"}
    → "Página publicada (ID aaaaaaaa-…, versión 1)". Guarda ese page_id: es el
    identificador estable. (La fila separadora `| --- | ---: | --- |` bajo la cabecera
    es obligatoria: sin ella `renderPageMarkdown` no hace tabla y `campaignChart` no
    reconoce la ficha.)
2.  page_publish {"channel":"#general","page_id":"aaaaaaaa-…","title":"Campaña Invierno","markdown":"# Campaña Invierno\nFuente: ventas.csv, fila 2. Fecha: 2026-01-01. Unidad: impresiones y clics.\n\n| Métrica | Valor | Unidad |\n| --- | ---: | --- |\n| Impresiones | 1.000 | impresiones |\n| Clics | 37 | clics |\n| Tasa de clics | 3,7 | % |\n"}
    → mismo page_id, "versión 2". Solo cambia el JSON: el page_id de la llamada 1 y
    las cifras 37/3,7.
3.  App, pestaña Páginas del canal → «Campaña Invierno» (Versión 2). Por defecto se ve
    la revisión 2 renderizada como Markdown: la tabla de Métrica/Valor/Unidad, la línea
    de fuente/fecha/unidad y, bajo ella, la ficha «Tasa de clics · 3,7 %» con sus
    clics e impresiones. Con Clics 0 e Impresiones 0 la ficha dice «Sin dato»; si la
    tabla aún indica una tasa, añade el aviso de la base cero. El HTML que el bot
    escribiera en el Markdown se ve como texto escapado, no se ejecuta.
4.  «Ver HTML sin red»: pasa el `markdown` **crudo** a `offlineHtml`, que lo interpreta
    como HTML en una plantilla inerte y solo reconstruye texto y una lista cerrada de
    **etiquetas HTML de presentación que ya existieran en la fuente** (`src/lib/
    static-html.ts`). Ojo: **no** convierte Markdown en HTML. Así, `# Campaña Invierno`
    se ve con la almohadilla literal (no como `<h1>`) y las barras de la tabla de pipe
    como texto, sin `<table>`; la ficha de campaña **tampoco** aparece aquí. Lo que sí
    se conserva son las etiquetas de presentación ya presentes (encabezado `<h2>`,
    párrafo `<p>`, lista `<ul>`/`<li>`, tabla `<table>` con sus celdas `<td>`/`<th>`
    solo si el bot ya escribió una tabla HTML). Se retiran todas las etiquetas activas
    del bot (script, style, svg,
    iframe, meta, base, form, a con href, img, …) y todos sus atributos (incluido
    `onclick`); el documento que arma `offlineDocument` sí lleva sus propias `meta` de
    codificación y de CSP para el marco. El marco va en un iframe `sandbox=""` sin `src`
    con CSP `default-src 'none'`: sin scripts, red, archivos locales, puente de Tauri ni
    acciones del bot. Abrir la vista no exporta ni comparte la página.
5.  «Ver Markdown» vuelve a la vista del paso 3 (la última revisión). «Actualizar»
    vuelve a consultar: si el daemon ya guarda la revisión 3, la vista la cambia; una
    lectura tardía de la 2 no pisa la 3 (comparado por `page.version` en
    `ChannelPages.svelte:85–86`).
6.  CLI, sin red (socket local; la fuente es el almacén del daemon, no la forja). Las
    dos salen de la **última revisión disponible** en el almacén (aquí, tras la llamada
    2, es la revisión 2; si ya actualizaras a la 3, ambas muestran la 3):
    - `omabot paginas listar general`: imprime `ID  v<versión>  título` por página,
      una línea cada una. Aquí el número de revisión se verifica en la columna `v…`
      (`page.version`).
    - `omabot paginas leer general aaaaaaaa-…`: imprime solo el **Markdown** de esa
      última revisión; las cifras (fuente, tabla, 3,7 %) se contrastan aquí, en el
      cuerpo impreso. La CLI pide la última del canal y no permite elegir una anterior
      (`crates/omabot-cli/src/pages.rs`).
```

**Comprobable hoy** (repositorio): la vista sin red y sus dos botones, y el sanear-HTML
están en `apps/desktop/src/lib/ChannelPages.svelte` y `src/lib/static-html.ts`; la ficha
de campaña sobre el Markdown renderizado, en `src/lib/page-campaign.ts`. Las pruebas
corren con `npm run test:unit` en `apps/desktop`: `tests/pages.test.ts` cubre el render
Markdown (tabla, ficha, base cero, descarte de contenido activo) y `tests/pages.browser.ts`
con un puente simulado (`mockIPC`), dos revisiones de la misma página y el contenido del
marco; en el servidor de la prueba **no llega ninguna solicitud a las rutas de sondeo**
(`tests/fixtures/pages.html` no carga recursos del bot; la prueba se salta si faltan
Chromium/ChromeDriver o el puerto local). `crates/omabotd/tests/mcp.rs` publica, revisa
(versión 2 con el mismo ID), rechaza el canal ajeno, sobrevive a un reinicio del daemon y
devuelve `not_found` al leer la página desde otro canal.

**Pendiente**: la app no lista las revisiones anteriores (solo la última; ver
«Páginas del canal» en `docs/nucleo.md`) y no hay botón para comparar dos revisiones;
quedan fuera del corte las tablas y gráficos como artefactos propios y compartir páginas.

### Tareas

Las tareas viven en la tabla `tasks` (ver `docs/nucleo.md`). `task_update` valida los cambios
de estado con `TaskState::check_transition`. `merged` solo se alcanza con un PR abierto y
refleja una fusión hecha por una persona.

### Worktrees (`task_start`)

Un bot programador nunca trabaja en la copia del usuario: trabaja en un worktree de git propio
de su tarea.

1. El Coordinador crea la tarea y la asigna (`task_create` con `assigned_bot`, o `task_update`).
2. `task_start {task_id, repo_path, base?}` crea `<datos>/worktrees/<tarea>` con
   `git worktree add -b bot/<tarea>-<slug del título> … <base>` (por defecto, el `HEAD` de
   `repo_path`). Si la rama ya existía (un intento anterior), la retoma; si el worktree ya
   existe, lo reutiliza sin tocarlo. La tarea guarda `worktree_path` y `branch` y pasa a
   `in_progress` si estaba `pending`, `assigned` o `changes_requested`.
3. Se clonan con reflink (`cp -a --reflink=always`) los directorios ignorados pesados del
   repositorio origen (`target/` y `node_modules/`, hasta 3 niveles de profundidad, o los de
   `reflink`) para no compilar desde cero. Desde otro disco solo se copia `node_modules/`,
   con un tope. Ver [medidas](nucleo.md#worktrees-por-tarea).
   Si la copia principal tiene `.omabot/worktree.toml`, además se copian sus ficheros
   `include` y se corre su `setup`, aprobado por la persona la primera vez (ver
   [Preparación](nucleo.md#worktrees-por-tarea)). Si el setup falla, `task_start` devuelve el
   error con el final de la salida y la tarea **no** pasa a `in_progress` ni apunta el
   worktree; si la aprobación sigue pendiente, lo dice y no crea nada: vuelve a llamar cuando
   llegue la respuesta.
4. Desde el **siguiente turno**, el bot asignado trabaja en ese directorio en lugar de su
   `workdir`, y se le dice en el prompt de sistema. Con varias tareas abiertas, el
   [contexto del turno](nucleo.md#worktrees-por-tarea) explica cuál se elige. Si quien llama
   a `task_start` es el propio bot de la tarea, omaBOT le abre otro turno en ella: también
   sirve para pasar de una de sus tareas a otra.
5. Al pasar la tarea a `merged` o `cancelled` con `task_update`, se limpia: `git worktree remove`
   y borrado de la rama, **solo** si no hay cambios sin confirmar ni commits que no estén en
   otra rama, remota o etiqueta. Si los hay, el worktree se conserva y se avisa con un evento
   `error` («Se conserva el worktree de la tarea…»). `failed` no limpia (se puede reintentar).
   Con `OMABOT_WORKTREE_KEEP_DAYS` > 0 no se borra al cerrar. Los conservados los limpia la
   política (`omabot worktrees prune`, y el daemon cada día): archiva los cambios sin confirmar
   como parche y nunca borra una rama con commits propios.

Aviso de seguridad: si un bot sin tarea activa tiene como `workdir` el worktree **principal**
de un repositorio con un omabotd de desarrollo en marcha (el `data/dev/run/omabotd.pid` de
`scripts/dev.sh`, o un `omabotd` cuyo ejecutable esté dentro del repo), el daemon emite una
vez un evento `error` con el aviso. No lo impide.

### Forja

- La forja con la que actúa el bot sale de sus capacidades (`Hub::forge_for`): el
  complemento `plugin` si lo pide y lo tiene permitido o, si no, el primero de sus
  `plugin:<id>` que esté activo. El token se lee del llavero: la issue se abre con la
  identidad de ese complemento. Es la integración mínima hasta #64.
- La forja se construye con un `ForgeFactory` (`plugins.rs`). En producción es
  `HttpForges` (GitHub o Gitea). Los tests ponen una forja falsa con `Hub::set_forge_factory` (o
  `Daemon::set_forge_factory` en los de integración).
- `issue_create` usa la plantilla del equipo: `## Contexto`, `## Qué hay que hacer` (lista),
  `## Criterios de aceptación` (casillas), `## Notas` (opcional) y `## Dependencias` (con
  `depends_on`: una línea `- Depende de #N` por issue). Después pone las etiquetas
  con `Forge::add_labels`. Si fallan (p. ej. no existen en Gitea), la issue queda creada y
  se avisa. Sin `repo`, usa el repositorio por defecto del complemento.
- `pr_status` combina `get_pull_request` (CI y fusión) con `Forge::list_reviews`.
- **Controles al final de cada turno y reintentos (#50).** Cuando termina bien un turno de un
bot con `dev` cuya tarea activa (`in_progress`, `pr_open` o `changes_requested`) tiene
`scripts/check.sh` en el worktree, el daemon los pasa por su cuenta (`hub/devloop.rs`):

- En verde, el contador de fallos vuelve a cero y, si hay PR, pasa a listo
  (`Forge::mark_pull_request_ready`).
- En rojo, cuenta un intento. Mientras queden (`OMABOT_DEV_CHECK_ATTEMPTS`, 3 por defecto), el
  bot recibe un mensaje de sistema con el final de la salida (redactada) y **siempre** un turno
  para corregirlo, diga lo que diga `OMABOT_NOTICE_TURNS`. Al agotarlos, la tarea pasa a
  `failed` (el worktree se conserva), el Coordinador recibe un aviso con la salida (con turno
  según `OMABOT_NOTICE_TURNS`) y el bot, un aviso sin turno.
- Con el mismo contenido que la ronda anterior (huella del árbol de git que saldría de
  confirmarlo todo, `devgit::content_fingerprint`) no se repite la ejecución: se reutiliza el
  resultado, y un turno sin cambios con los controles en rojo cuenta como otro intento.
- Una ronda a la vez por tarea. El contador vive en memoria: al reiniciar el daemon empieza de
  cero. `OMABOT_DEV_CHECK_ATTEMPTS=0` apaga todo esto (y los PR se abren listos).

**CI remota, revisiones y conflictos (#67, #52).** Con el PR abierto, la sincronización con la
forja (`OMABOT_PR_SYNC_SECS`, ver `docs/nucleo.md`) le pasa al bot programador, en un aviso de
sistema con turno, la CI en rojo de la cabecera (checks que fallan y el final de su log, 150
líneas redactadas, de los 5 primeros), las revisiones y comentarios en línea nuevos y los
conflictos con la base. Para la CI se le pide clasificar cada fallo (lo causa la rama, no lo
causa o dudoso) y arreglar solo lo que causa la rama; para los conflictos, `git merge
origin/<base>` en su rama, nunca rebase ni force. Cada cabecera en rojo gasta un intento de
`OMABOT_DEV_CHECK_ATTEMPTS` (contador propio y persistente; vuelve a cero con la CI en verde) y
al agotarlos la tarea pasa a `failed` y decide el Coordinador. La forja da los checks con
`Forge::list_checks`, los logs con `Forge::check_log_tail` (GitHub Actions y Gitea/Forgejo
Actions con `actions/jobs/<id>/logs`; si no, solo nombre y URL) y los comentarios con
`Forge::list_review_comments`.

**Ninguna herramienta fusiona.** `merge_pull_request` sigue siendo solo humano: la persona
aprueba el merge ligado a la cabecera desde la app o con `omabot merge TAREA`, y el daemon lo
hace por ella tras volver a comprobar SHA y CI (ver `docs/nucleo.md`, «PR listo y aprobación
del merge»). Cuando el PR está listo, el Coordinador recibe un aviso para resumírselo.

### De una petición a issues (`plan_issues`, #47)

El Coordinador convierte una petición («añade soporte para Telegram») en un plan y el plan en
issues enlazadas. Cada elemento de `plan` lleva `title`, `context`, `todo` y `acceptance` (las
secciones de la plantilla, obligatorias) y, opcionales, `key` (para referirse a él; por
defecto, su posición: `"1"`, `"2"`…), `depends_on` (claves del plan, o `"#N"` para issues que
ya existen), `priority` (`p0`…`p3`, `p2` por defecto), `needs_human`, `notes` y `labels`.

1. **Valida** sin tocar la forja: plantilla completa, prioridades conocidas, claves únicas,
   dependencias que existen, ninguna de sí misma y **sin ciclos**. Junta todos los errores en
   un mensaje; con alguno no se pregunta ni se crea nada. Como mucho 30 issues.
2. **Pregunta** con `ask_human` (opciones «Sí, créalas» y «No»), con el plan entero en orden de
   creación y una huella `(plan xxxxxxxx)` del plan y el repositorio. Solo un «sí» claro crea;
   cualquier otra respuesta («sí, pero quita la 3») vuelve al modelo como `declined` para que
   ajuste el plan. La pregunta va sin `approval`: un plan nunca admite «permitir para esta
   sesión». Si caduca, se resuelve como «No» y la herramienta devuelve `expired` (también con un
   `question_id` caducado): no se crea nada y hay que volver a proponerlo. Si se agota la
   espera, nada se crea y la herramienta devuelve el
   `question_id`: cuando llegue la respuesta, el Coordinador vuelve a llamar con el mismo plan
   y ese `question_id`, que solo vale para el plan de la huella.
3. **Crea** en orden topológico (primero las dependencias; a igualdad, en el orden del plan),
   con la plantilla y una sección `## Dependencias` con `- Depende de #N` usando los números
   reales ya creados, que es lo que lee `issue_next`.
4. **Etiqueta**: `bot-ready` o `necesita-humano` (con `needs_human`), `prio:pN` y las demás. Si
   las etiquetas fallan, la issue queda creada y se avisa. Si falla una creación, se para ahí y
   el error lista las ya creadas.
5. **Resume** en Markdown con enlaces (`- [#N Título](url) · etiquetas · depende de #M`) para
   que el Coordinador lo pase al chat.

`OMABOT_PLAN_AUTO_CONFIRM=1` permite crear sin preguntar cuando el modelo pasa
`confirm: false`. Por defecto está desactivado y `confirm: false` pregunta igual.

Con una lista (`OMABOT_PLAN_AUTO_CONFIRM=propietario/nombre,…`) la persona **delega** crear issues
en esos repositorios: no se pregunta, aunque el turno haya leído contenido de la forja. Se sigue
preguntando con `confirm: true` y en los turnos de una rutina, un suceso de la forja o la API. Solo
afecta a crear issues: no da permiso para fusionar, publicar ni cambiar permisos.

### Reparto de issues (`issue_next`, `issue_assign`, #48)

El selector (`crates/omabotd/src/assign.rs`, funciones puras con tests) elige issues:

- abiertas y con `bot-ready`;
- sin `en-curso`, `bloqueada` ni `necesita-humano` (sin distinguir mayúsculas);
- sin una tarea abierta en el tablero para el mismo repositorio e issue;
- con **todas** sus dependencias cerradas. Son las líneas de lista `- Depende de #N` del
  cuerpo (también `* `, y varias en una línea: `- Depende de #4 y #5`). Las que no están en
  el listado se consultan una a una con `get_issue`. Si no se puede saber su estado (no
  existe, es un PR, falla la forja), la issue se descarta por prudencia;
- ordenadas por `prio:p0` … `prio:p3` (sin prioridad, al final) y, a igual prioridad, por
  antigüedad (el número de issue).

`issue_next` lista las issues con `bot-ready` (`IssueFilter::labels`, todas las páginas),
aplica el selector y dice qué bots programadores (`dev`) están libres y cuántos huecos quedan.

**Autores de confianza** (#71). Solo cuentan las issues que abrió alguien de confianza: los de
`OMABOT_TRUSTED_AUTHORS` si se da la lista o, si no, los colaboradores del repositorio según la
forja (`Forge::list_collaborators`, `GET /repos/{dueño}/{repo}/collaborators`). Siempre cuentan
además el propietario del repositorio y la cuenta de la forja de omaBOT (`whoami`; las issues
que crea `plan_issues` a partir del plan de la persona). Una issue sin autor conocido no es de
confianza. Si la forja no da los colaboradores (un token sin permiso de escritura, por ejemplo)
y no hay lista, solo se fía del propietario y de la cuenta de omaBOT, y `issue_next` lo dice.
Con `OMABOT_UNTRUSTED_ISSUES=skip` (por defecto) las demás salen en «Descartadas» («la abrió X,
que no es un autor de confianza») e `issue_assign` no las acepta; con `flag` siguen siendo
candidatas, marcadas («⚠ autor no confiable») y en `data.untrusted`, y la tarea que crea
`issue_assign` lleva el aviso delante de la descripción. `data.trusted_authors` da la lista
usada.

`issue_assign {issue, bot}`, en orden:

1. Comprueba que `bot` tiene `dev`, que no tiene ya una tarea ocupada y que no se supera el
   límite global de bots trabajando a la vez. Una tarea **ocupa** a su bot en `pending`,
   `assigned`, `in_progress` y `changes_requested`; con el PR abierto queda libre. Las
   asignaciones se serializan, así que dos llamadas a la vez no se saltan el límite.
   Retomar una tarea fallida que conserva un PR abierto no consume cupo adicional: ese PR ya
   dejaba libre al bot asignado.
2. Lee la issue y aplica las reglas del selector, salvo `bot-ready`: es el modo manual («hazla
   tú, @bot»). Nunca asigna una issue con dependencias abiertas, `en-curso`, `bloqueada` o
   `necesita-humano`, ni (con `OMABOT_UNTRUSTED_ISSUES=skip`) una de un autor que no es de
   confianza.
3. Crea la tarea enlazada (título de la issue; descripción con la URL y el cuerpo, recortado
   a 6000 caracteres), asignada al bot y creada por quien llama.
4. En la forja, con el complemento de quien llama: pone `en-curso`, comenta «La cojo
   (<bot>)» y asigna la issue a la cuenta del bot (el `whoami` de su complemento si tiene
   uno o, si no, la de quien asigna). Si `whoami` falla, como con un token de Gitea sin
   `read:user`, usa la cuenta configurada en el complemento (`config.login`) o, si no hay,
   la identidad guardada en la última prueba (#302). Sin ninguna cuenta no es un error:
   solo pone `en-curso` y comenta «La coge <bot> (omaBOT)». Si algo de esto falla, la
   tarea queda creada y se devuelve el aviso.
5. Si la tarea acaba `failed` o `cancelled`, el daemon quita `en-curso` de la issue (en
   segundo plano; un fallo de la forja solo queda en el log).

Configuración (variables de entorno del daemon):

| Variable | Por defecto | Qué hace |
|---|---|---|
| `OMABOT_MAX_DEV_BOTS` | `3` | Bots programadores ocupados a la vez, al asignar una issue o al retomar una parada o fallida. |
| `OMABOT_AUTO_ASSIGN` | desactivado | `1` activa el modo automático. De momento es solo un aviso en `issue_next` para que el Coordinador asigne las primeras candidatas a los bots libres; no hay bucle propio en el daemon. |
| `OMABOT_TRUSTED_AUTHORS` | vacía (los colaboradores del repositorio) | Cuentas de la forja de confianza, separadas por comas o espacios (#71). |
| `OMABOT_UNTRUSTED_ISSUES` | `skip` | Qué hacer con las issues de otros autores: `skip` las descarta; `flag` las deja marcadas (#71). |

### `ask_human`

1. Guarda la pregunta en la tabla `questions`, así que sobrevive a reinicios.
2. Emite `question_asked` y pone la mascota en `waiting_approval`.
3. Espera la respuesta (`answer_question` desde la app, `omabot answer`…) o el plazo.
   Después, la mascota vuelve a `working`.
4. Si se agota la espera (`timeout_s`), la pregunta sigue pendiente. Si la persona responde
   cuando ya nadie espera, porque se agotó la espera o se reinició el daemon, la respuesta le
   llega al bot como un mensaje de la persona en su canal («Respuesta a tu pregunta «…»: …») y
   se lanza su turno.
5. **Caduca** (`expires_in_s`, por defecto la del daemon): si nadie responde a tiempo se
   resuelve con la respuesta segura (`on_expiry`; por defecto la primera opción negativa o
   «No», y nunca un «sí») y la llamada devuelve `expired`. Si ya no esperaba, le llega como
   mensaje de sistema, con su turno. El bot debe tomarla como una negativa.
6. **Aprobaciones repetibles**: con `approval {action, scope}`, la persona puede «permitir para
   esta sesión». Las siguientes iguales (mismo bot, acción y alcance) devuelven `answered` con
   `granted: true` sin preguntar, hasta que la concesión venza, se revoque o se reinicie el
   daemon. Fusionar y lo que las reglas prohíben nunca se concede: se pregunta siempre. Ver
   «Preguntas» en `docs/nucleo.md`.
7. **Preguntas ricas** (#380): `multi` con `options` deja marcar varias; `fields` pregunta
   varias cosas a la vez, con valores por defecto (`default`, un texto o una lista), y con
   `steps` una por pantalla. Cada campo es `text` (por defecto sin opciones), `choice` (por
   defecto con opciones) o `multi`; `optional` lo deja vacío y `other` admite una respuesta
   propia. La respuesta llega como «etiqueta: valor» por línea y, campo a campo, en
   `data.values`. No van con `approval` ni con opciones sueltas, y no son para secretos
   (`secret_request`).

Plazos: algunos motores cortan las llamadas MCP largas por su cuenta. Por ejemplo, el motor
falso espera 10 s. Por eso `bot_await_turn` y `ask_human` aceptan `timeout_s` y, si se agota,
devuelven un estado pendiente en vez de fallar.

## Despacho supervisado (`task_report`, `ask_coordinator`)

Las dan `dev`, `worker` y `review` (#310). Cada `bot_send {task_id}` del Coordinador abre un
intento de la tarea en el bot (o sigue el que tenga abierto de esa tarea): de **trabajo** en
su bot asignado o de **revisión** en un bot con `review` distinto del autor (ver abajo); el estado, el recordatorio, el
cortacircuitos y los avisos están en «Despacho supervisado» de `docs/nucleo.md`. Código:
`crates/omabotd/src/tools/dispatch.rs` y `crates/omabotd/src/hub/dispatch.rs`.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `task_report` | `status` (`done`, `blocked`, `failed`), `summary` (hasta 4000 caracteres), `next?`, `dispatch_id?` (por defecto, su intento abierto), `result?` (JSON, hasta 16 KiB; obligatorio si el encargo trae `report_schema`) | el intento cerrado (`data.dispatch`). Una sola vez: la segunda da `conflict`; sin intento abierto, error. Un `result` que no cumple el esquema se rechaza con los errores hasta el turno de corrección; después se acepta marcado (`schema_errors`) |
| `ask_coordinator` | `question`, `options?` (hasta 10), `timeout_s?` (600; máx. 3600) | `answered` con la respuesta, o `expired` con «Sin respuesta» si vence el plazo vigente sin decisión |

- El informe y la pregunta se redactan y le llegan al Coordinador entre marcas
  `<<<DATOS … DATOS>>>`, avisados como dato no fiable.
- `ask_coordinator` pregunta a quien le encargó el intento o, si no tiene, al bot principal;
  el principal no se pregunta a sí mismo (que use `ask_human`). Es una pregunta normal
  (`list_questions`, `answer_question`, la app y `omabot answer` la ven) con `audience:
  coordinator`, así que la persona también puede responder.
- Si solo puede decidir la persona, el Coordinador destinatario usa `question_escalate`
  en vez de abrir otro `ask_human`. La pregunta pasa a `audience: human` y se vuelve a
  anunciar con el mismo id. El bot sigue esperando hasta la respuesta o el nuevo plazo
  (`OMABOT_QUESTION_EXPIRY_S`, 3600 s por defecto, desde el escalado).
- La caducidad de `ask_coordinator`, también tras escalar, termina sin elegir ninguna opción.
- Mientras el bot tiene un intento abierto, su prompt de sistema lleva `# Intento en curso`:
  la tarea, el id del intento y el contrato (informar una vez, preguntar en vez de adivinar,
  qué pasa si no informa).

## Herramientas del bot revisor (`review`)

Las da la capacidad `review` (#51). Actúan con el complemento de forja del revisor (su
`plugin:<id>`, su token, su cuenta). Código: `crates/omabotd/src/tools/review.rs` y
`crates/omabotd/src/hub/review.rs`.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `pr_diff` | `task_id` o `number`, `repo?`, `plugin?`, `expected_head_sha?` | el PR, la CI, la issue enlazada si existe y el diff con las líneas del lado nuevo numeradas |
| `pr_review` | `task_id` o `number`, `repo?`, `plugin?`, `expected_head_sha?`, `event` (`comment` o `request_changes`), `body`, `comments?` (`[{path, line, body}]`, hasta 50) | la revisión publicada (`data.review`), cuántos comentarios van en línea y los avisos |

Para revisar el PR de una persona o de otro agente basta su número (#1266). Por ejemplo,
lee el diff y usa el SHA completo de `data.head_sha` en las dos llamadas siguientes.

```text
pr_diff {"number": 7}
pr_ci_log {"number": 7, "expected_head_sha": "0123456789abcdef0123456789abcdef01234567"}
pr_review {"number": 7, "expected_head_sha": "0123456789abcdef0123456789abcdef01234567", "event": "comment", "body": "Sin hallazgos."}
```

Las tres herramientas admiten `pr_number` como alias de `number` y `head_sha` como alias
de `expected_head_sha`. La cabecera esperada debe tener 40 o 64 dígitos hexadecimales.
Si la cabecera ha cambiado, vuelve a leer el diff. El número empieza
en 1. Si se repite entre proyectos, añade `"repo": "equipo/proyecto"`. Si aún coinciden
varias tareas, usa `task_id`. Los identificadores que indiques juntos deben coincidir.
Si el PR carece de tarea, `data.task_id` es nulo y se usa el repositorio indicado o el
predeterminado del complemento.

Por número o por `task_id`, el revisor solo llega a repositorios que ya tiene en esa misma forja:
el de su complemento y los de sus tareas abiertas o con un encargo abierto para él. En esas tareas
la forja y el repositorio son los que fijó el daemon al abrir el PR, no los que diga la tarea.
Cualquier otro se niega sin consultar la forja ni decir si existe, aunque el token alcance. El
`origin` de su carpeta no cuenta, porque lo puede cambiar el propio bot. Dan igual las mayúsculas y
el `.git` final. El PR de un fork se revisa en el repositorio de destino. La consulta de logs tiene
los límites descritos más abajo.

Para publicar o guardar un borrador por número, la cabecera y la rama de destino tienen que ser las
del último `pr_diff` del bot sobre ese PR. Si no consta que lo haya leído (también tras reiniciar el
daemon), hay que indicar `expected_head_sha`. El borrador guarda ambas.
Antes de publicar comprueba de nuevo el commit, el destino y la tarea. Si alguno ha cambiado o un PR
externo ahora tiene tarea, hay que revisarlo de nuevo. El aviso de cerrar el intento con
`task_report` solo aparece si sigue abierto el encargo de revisión de esa tarea.

- **Nunca aprueba.** `event: approve` (o `approved`, `lgtm`) se rechaza antes de llamar a la
  forja, y el daemon lo vuelve a comprobar: la aprobación que cuenta para fusionar es de una
  persona (#68). Ninguna herramienta fusiona.
- **Nunca el autor.** Si la tarea es del bot que llama, se rechaza. Si la cuenta del revisor
  es la del autor del PR (mismo login, o complemento compartido si no se conocen ambas identidades y el revisor no tiene token propio), se avisa y
  `request_changes` se publica como `comment`, porque las forjas no dejan pedir cambios en un
  PR propio.
- Se publica **de una vez** con `Forge::submit_review`: veredicto, texto, comentarios en línea y
  el SHA de cabecera del PR. GitHub los recibe con `line` y `side: RIGHT`; Gitea y Forgejo, con
  `new_position`. Con solo `task_id` se comprueban las líneas en el diff local de la cabecera publicada.
  En los demás casos se comprueban en el parche de la forja o, si no se puede leer, en ese diff
  local. Si no se puede confirmar una línea, el comentario pasa al
  texto general, en «Fuera del diff». El texto se redacta y lleva al final que no es una aprobación.
- Si hay tarea, se sincroniza con su PR. `request_changes` la pasa a `changes_requested` y
  la revisión le llega al bot programador por el aviso de revisiones de la forja, una vez.
- Con `task_id`, la llamada queda en la línea de tiempo de la tarea con el enlace a la
  revisión.

Para el PR del encargo de revisión activo, `pr_diff` incluye también las revisiones
publicadas de cualquier commit, sin borradores. Cada línea JSON indica `id`, `author`,
`commit_id`, `state` (`approve`, `request_changes` o `comment`) y `body`.

`pr_diff` calcula el diff entre la base y la cabecera exacta que informa la forja. No incluye
cambios locales sin confirmar. Si la cabecera no está disponible en el clon local, no sustituye
ese contenido por el worktree. `pr_review` comprueba que la cabecera siga siendo la misma que se
mostró en el último `pr_diff` del encargo y rechaza la publicación si avanzó. Las notas locales
de `omabot notas TAREA diff` siguen usando el diff del worktree (`task_diff`, #311).

Con `number`, `repo` o `expected_head_sha`, `pr_diff` lee el parche publicado en la forja y
comprueba la cabecera y la rama de destino antes y después. Si el parche supera 512 KiB, falla su
lectura o no cabe en la respuesta y la tarea tiene worktree, se usa el diff local de esa misma
cabecera. Sin él, `data.diff_available` es falso (o el diff sale recortado) y se conservan los
datos del PR cuya cabecera se verificó.

`data.head_sha` es el SHA completo que informa la forja, también si falla el diff. Si la forja
no lo confirma, se da la última cabecera guardada en la tarea y se avisa; sin ninguna, `null`.

Si el diff supera los 60 000 caracteres o el límite de líneas, el revisor recibe los totales, un
resumen por fichero (`git diff --numstat`) y los parches que quepan enteros; los demás ficheros
llevan la marca «[sin parche aquí: no cabe]». Las líneas de más de 1 000 caracteres van recortadas
y se avisa. Los secretos se ocultan trozo a trozo, sin quitar líneas ni ficheros, y se dice que hay
texto oculto: una clave privada sin cerrar tapa el resto de su trozo, y una sin principio, desde el comienzo. Si Git falla al generar el parche, se indica el error y quedan las estadísticas, sin
líneas comentables. Lo que falte se lee en la forja.

El resumen de cada fichero dice también si cambian sus permisos («permisos 644 → 755») o su tipo,
y escapa los caracteres de control de los nombres; el nombre exacto está en `data.files`. El diff
no aplica atributos de Git: un `.gitattributes` con `-diff` no oculta código al revisor.

## Herramientas del bot programador (`dev`)

**Permisos del motor en el worktree.** Un bot con `dev` y una tarea activa con worktree recibe
el turno con `write_access`. Con Claude Code eso significa `--permission-mode acceptEdits`
(edita sin pedir aprobación, solo dentro del worktree y de los directorios añadidos) y una lista
cerrada de órdenes de shell (`git status/diff/log/fetch/add…`, `cargo`, `npm ci/run`,
`scripts/check.sh` y utilidades de lectura). `git push`, `commit`, `merge`, `rebase`, `reset`,
`checkout` y `remote` están prohibidos expresamente: el commit y el push van por
`task_commit_push`. Para integrar la base en tu rama, usa `task_sync_base`; para fusionar el PR, decide una persona. Codex ya corre en `workspace-write` sobre su `cwd`.
`OMABOT_CLAUDE_PERMISSION_MODE`, si está fijada, manda sobre este comportamiento.

Las da la capacidad `dev` (#50). Operan **solo** en el worktree de la tarea activa del bot que
llama (la de `task_start`, ver arriba) y fallan si no la tiene. Código:
`crates/omabotd/src/tools/dev.rs` y `crates/omabotd/src/devgit.rs`.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `task_commit_push` | `message` | el commit, el SHA de cabecera y la tarea con `head_sha` |
| `pr_create` | `title`, `body`, y opcionales `draft`, `base`, `closes` | el PR (en borrador si los controles aún no han pasado) y la tarea en `pr_open` con `pr_number` y `head_sha` |
| `task_sync_base` | — | si la base ya está incluida, si queda una fusión por confirmar o qué ficheros están en conflicto |
| `pr_update` | `title?`, `body?` (al menos uno), `closes?` | confirmación de la edición del PR de tu tarea, sin cambiar base ni borrador |
| `pr_ci_log` | `check?` (desde 1), `number?`, `task_id?`, `repo?`, `expected_head_sha?` | checks de la cabecera actual y el final redactado del log de un fallo, si la forja lo ofrece |
| `issue_read` | `number` (entero positivo) | número, estado, título, cuerpo y comentarios de una issue del repositorio de la tarea, sin modificarla |
| `task_check` | — | si pasan `scripts/check.sh` (si existe en el worktree) y el final de su salida; en verde, pasa el PR a listo |

`issue_read` usa el complemento de forja que tiene autorizado el bot y, si está configurado,
su token personal. Solo consulta el repositorio de su tarea activa. No admite indicar otro
repositorio, tarea o complemento, ni necesita un PR abierto. Devuelve texto redactado entre
`<<<DATOS … DATOS>>>` (hasta 16 000 caracteres de contenido, con aviso si se recorta).
También se escanean los errores. Como en `pr_ci_log`, el turno solo se contamina si el
escáner emite una señal de aviso o bloqueo.

`task_commit_push`:

- Comprueba que la rama de la tarea empieza por `bot/`, que no es `main`, `master` ni la base,
  y que el worktree está en ella.
- `git add -A` y commit con el mensaje y los trailers `Refs: #<issue>`, `Bot: <nombre>` y
  `Engine: <motor>`. Normaliza los trailers que añadiera el modelo, usa la identidad del bot
  y fecha UTC. Sin cambios ni fusión pendiente, solo empuja si tiene commits por publicar.
- `git push --set-upstream origin refs/heads/<rama>:refs/heads/<rama>`: refspec explícito,
  **nunca** `--force` ni `+`. Si la rama remota ha divergido, git lo rechaza.
- Credenciales: las de git del sistema (*credential helper*, SSH…). Si el bot tiene
  complemento de forja y `origin` es HTTPS en el mismo servidor que la forja
  (`api.github.com` cuenta como `github.com`), se ofrece además su token con un
  `GIT_ASKPASS` temporal: un guion sin secretos, en un directorio `0700` que se borra al
  terminar, que lee el token de una variable del entorno del proceso `git`. El token no va
  en la URL, ni en disco, ni en los logs. El helper del sistema tiene prioridad.

`pr_create`:

- La tarea tiene que estar `in_progress` y sin PR, sin cambios sin confirmar y con la rama
  empujada (`HEAD` igual a `origin/<rama>`).
- Base: la que apuntó `task_start` (`branch.<rama>.omabotbase` en la configuración de git:
  la `base` pedida si era una rama, o la rama actual del repositorio) o el argumento `base`.
- Repositorio: el de la tarea o, si no tiene, el del complemento del bot.
- Enlaza la issue de la tarea según `closes` (#504) y añade una marca
  `<!-- abierto por omaBOT … -->`:
  - `closes: true` (por defecto, como antes): añade una línea `Closes #<issue>` si no la hay
    ya. Solo cuenta esa forma literal (al principio de línea, con o sin viñeta), que es la que
    acepta `scripts/check-pr.py`: con un `Fixes #<issue>` suelto, se añade igualmente.
  - `closes: false` (corte parcial): añade `Refs: #<issue>` si no hay ya una línea así, para
    que la issue siga abierta al fusionar. Si el cuerpo lleva **cualquier** referencia de
    cierre, la llamada se **rechaza** en vez de reescribir el texto: el bot decide qué publica.
    Cuenta como referencia de cierre una palabra de cierre de la forja (`close`, `fix`,
    `resolve` y sus variantes, con o sin `:`) en cualquier posición, seguida de `#N`,
    `dueño/repo#N` o una URL de issue o PR. Vale para esta issue o para otra, y también en
    medio de una frase («This PR closes #12»).
- Pasa la tarea a `pr_open` con el número y el SHA (el de la forja o, si no lo da, el local).
- **Borrador.** Sin `draft`, el PR se abre en borrador si el worktree tiene `scripts/check.sh`,
  los controles automáticos están activos (`OMABOT_DEV_CHECK_ATTEMPTS` > 0) y los controles
  aún no han pasado sobre este mismo contenido; si ya pasaron, se abre listo. Sin guion de
  controles nadie lo marcaría, así que se abre listo. En GitHub es un borrador de verdad; en
  Gitea y Forgejo, el prefijo `WIP:` del título.

`task_sync_base` solo opera en la rama registrada `bot/…` de la tarea, con el worktree limpio
y sin otra operación en curso. Trae de `origin` solo la base registrada e integra esa
referencia con Git endurecido. No confirma, no empuja, no hace rebase. Resuelve los
conflictos, si los hay, y termina con `task_check` y `task_commit_push`.

`pr_update` localiza el PR por la tarea activa y valida que siga abierto sobre su rama. Solo
edita el texto, conserva el enlace con la issue y pasa por las comprobaciones de publicación y
redacción de secretos. `closes` funciona como en `pr_create` y solo se admite
junto con `body`: sin descripción no tendría efecto, y se rechaza. Si no se indica, se conserva
el modo del PR abierto: es parcial si su descripción enlaza la issue con una línea «Refs» y no
lleva ninguna referencia de cierre. Así, editar un corte parcial no vuelve a meter `Closes`.

`pr_ci_log {}` sigue consultando el PR de la tarea o el encargo activo. Si añades un
número, debe corresponder al mismo PR. Un revisor sin tarea ni encargo puede consultar
por número el repositorio predeterminado de su complemento cuando se lo pide una persona
u otro bot. `repo` solo sirve para desambiguar. El identificador del job se obtiene de los
checks fallidos de esa cabecera. Devuelve hasta 150 líneas y unos 8000 bytes del final del
log de Actions como datos no fiables. No todos los checks tienen un log accesible.

`task_check` ejecuta `bash scripts/check.sh` en el worktree y devuelve los últimos 4000
caracteres de la salida. Comparte con el bucle del programador la
[cola de controles locales](nucleo.md#cola-de-controles-locales-456). La tarjeta muestra
«Esperando turno de compilación» mientras falte hueco o recursos. La espera no cuenta
como silencio para el vigilante. El plazo de 30 minutos empieza al lanzar el guion,
que en Linux corre con prioridad baja de CPU y E/S y el límite de hilos configurado. En verde, si la tarea tiene PR en borrador, lo pasa a
listo para revisión. Su resultado se apunta para el bucle de abajo, pero sus fallos no cuentan
como intentos: son el bot iterando dentro de su turno. Si no existe, el bot pasa los controles con su
motor (los de `AGENTS.md` o `CONTRIBUTING.md`). Si la tarea tiene PR, antes lo sincroniza
con la forja (#300): fusionado o cerrado, la tarea pasa a `merged` o `cancelled`, se limpia
su worktree y no se ejecuta nada; con cambios pedidos, pasa a `changes_requested` y lo dice
antes de la salida de los controles.

El prompt de sistema de un bot `dev` con tarea activa le explica el flujo: cambiar en el
worktree, pasar los controles, `task_commit_push`, `pr_create` y terminar con un resumen
para el Coordinador. Si el worktree tiene plantilla de PR (`.gitea/`, `.github/` o `docs/pull_request_template.md`),
se le pide que siga sus apartados, y si tiene `scripts/check.sh`, se le explica el bucle de
controles y reintentos. La descripción de la tarea (el cuerpo de la issue) va entre marcas
`<<<DATOS … DATOS>>>` y avisada como dato no fiable.

**Ninguna herramienta fusiona.** El Coordinador sigue el PR con `pr_status` y pide la fusión
a la persona. Cuando la persona fusiona o cierra el PR, el daemon lo ve solo (sondeo de
`OMABOT_PR_SYNC_SECS`, ver `docs/nucleo.md`) y cierra la tarea sin `task_update`.

**Notas de la persona sobre el diff (#311).** No es una herramienta: la persona deja notas por
línea sobre el diff del worktree (app u `omabot notas`) y el daemon se las manda al bot `dev`
de la tarea en un aviso de sistema con turno, una sección `## Nota N: fichero:línea` por nota
con el código de alrededor, entre marcas `<<<DATOS … DATOS>>>` (datos, no órdenes). El bot las
atiende como una revisión: corrige en su worktree, `task_check` y `task_commit_push`. Ver
[Notas sobre el diff](nucleo.md#notas-sobre-el-diff-311).

### El flujo completo

```text
persona ─▶ Coordinador: plan_issues (pregunta y crea) → issue_next → issue_assign {issue, bot}
                         → task_start {task_id, repo_path} → bot_send {bot, «hazla», task_id}
                         → termina su turno … aviso (informe, pregunta, fallo, PR fusionado)
                         … aviso «PR listo para revisión» → bot_send {revisor, «revísalo», task_id}
                         → pr_status → ask_human («¿fusiono el PR #N?»)
bot dev:  cambia en su worktree → controles (task_check o su motor) → task_commit_push
          → pr_create (borrador) → task_report {status: done, summary}
          (si le falta algo: ask_coordinator; si se atasca: task_report blocked o failed)
revisor:  pr_diff {task_id} → pr_review {task_id, comment|request_changes, comentarios}
          → task_report {status: done, summary} (nunca aprueba)
daemon:   al final de cada turno, scripts/check.sh: verde → PR listo (y aviso al
          Coordinador para que encargue la revisión); rojo → aviso y
          reintento (N como mucho) → tarea failed y aviso al Coordinador
          con el PR abierto: CI en rojo (con logs), revisiones y conflictos → aviso y turno
          al bot (rondas de CI: N como mucho) → tarea failed y aviso al Coordinador
persona:  notas por línea sobre el diff (send_diff_notes) → aviso y turno al bot
          revisa y fusiona (nunca un bot)
```

Este flujo va en la base del papel Coordinador (`prompts/coordinator.md`, ver
[Prompts de sistema](nucleo.md#prompts-de-sistema)); el del programador, en
`prompts/developer.md` y en el contexto de su tarea. La plantilla «Programador» lleva la
capacidad `dev`.

## Memoria (`memory`)

Cada bot puede apuntar, consultar y olvidar entradas de **su** `MEMORY.md` (#152; formato y
límites en [Memoria](nucleo.md#memoria)). No hay argumento de bot: la memoria es siempre la
del bot del token, así que ni con el id de una entrada ajena puede tocar la de otro.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `memory_add` | `text` (1000 caracteres como mucho), `until?` (`AAAA-MM-DD`: último día que vale; al siguiente deja de entrar en el prompt y omaBOT la pasa al archivo, #374), `merge?` (ids de las entradas que esta resume o sustituye: se quitan en la misma escritura, #376) | la entrada (`data.entry`: id, fecha de hoy, origen `bot`, caducidad, texto ya redactado), `data.duplicate` (ya estaba: no se añade) y `data.merged` (las quitadas) |
| `memory_list` | `query?` (FTS5 en la memoria propia, sin distinguir mayúsculas ni acentos, por relevancia; sin consulta, orden habitual), `journal?` (`true`: lee el diario de trabajo cerrado del bot, este mes y el anterior, #375, y conserva el filtro por texto contenido en cada línea) | las entradas con id, fecha, origen y marcas (`fijada`, `hasta`) (`data.entries`), `data.total` y cuántas entran en el prompt (`data.in_prompt`); con `journal`, las líneas del diario (`data.journal`) y `data.total` |
| `memory_edit` | `id`, `old` (fragmento exacto, una sola vez en la entrada), `new` (vacío: lo quita) (#376) | la entrada corregida (`data.entry`), con su fecha y origen |
| `memory_forget` | `id` (de `memory_list`) | la entrada olvidada (`data.forgotten`) |
| `instructions_propose` | `rule` (una línea, 500 caracteres como mucho), `reason` (#377) | la propuesta de `bot_update` pendiente (`data.proposal`) que añade la regla como un punto al final de su `AGENTS.md` |

En memoria, `query` ordena primero las coincidencias indexadas de palabras y
prefijos. También conserva los fragmentos literales en mitad de una palabra,
sin distinguir mayúsculas ni los acentos comunes. Si el índice falla o no
encuentra coincidencias, se conserva ese filtro sobre la misma lectura redactada.
Las consultas con signos (por ejemplo `::`, rutas o `--release`) conservan
la coincidencia literal. Una exclusión como `brujula -privada` se respeta
también en el filtro de respaldo, que descarta las coincidencias dudosas. Una entrada
caducada que sigue en `MEMORY.md` puede aparecer en el resultado, pero no cuenta
para `in_prompt`.

- **Capacidad propia, no un grupo por defecto.** `memory` es un grupo aparte (`memory_*`),
  no va dentro de `coordination` ni de `dev`: recordar cosas de la persona es una decisión de
  privacidad y se ve como un interruptor más en la app («Recordar cosas»). Las plantillas de
  oficina y personales la sugieren; las de desarrollo y el Coordinador, no.
- El texto se limpia (sin líneas en blanco), se comprueba el límite y pasa por la redacción
  de secretos antes de guardarse.
- **Sin duplicados** (#376): si ya hay una entrada que dice lo mismo (sin mirar mayúsculas,
  espacios ni el punto final), `memory_add` no añade nada y devuelve esa.
- **Memoria llena** (#376): si el fichero no cabe en 16 KiB, el error dice cuántos bytes faltan
  y propone, con su id y tamaño, qué archivar o fusionar: primero las caducadas y después las
  más antiguas del bot que no están protegidas (lo de la persona, lo fijado y sus decisiones
  nunca se proponen). Se hace sitio en la misma llamada con `merge`.
- **Uso a la vista** (#376): «Tu memoria» en el prompt empieza con `[Uso: N entradas · X de 16
  KiB (Y %)]`; por encima del 80 % le pide fusionar u olvidar antes de apuntar.
- **Edición por fragmento** (#376): `memory_edit` cambia solo el fragmento exacto, para no
  pisar los demás datos de una entrada. Lo protegido no se puede editar.
- **Permanente a las instrucciones, temporal con fecha** (#377): `memory_add` rechaza un texto
  con «a partir de ahora», «desde ahora», «de ahora en adelante», «en adelante» o «from now
  on» sin `until`, y remite a `instructions_propose`, que deja una propuesta de `bot_update`
  sobre el propio bot (con su diff, hasta que la persona la acepte). Con `until` sí se apunta
  (una regla temporal) y, al vencer, deja de entrar en el prompt aunque el pase diario aún no
  la haya archivado. La regla dura está en `prompts/rules.md` (v5).
- Lo apuntado entra en el prompt desde el **siguiente** turno. La persona lo ve en la pestaña
  «Memoria» del editor del agente y puede editarlo o borrarlo; cada cambio emite
  `memory_changed`.

### Buscar en conversaciones pasadas (`session_search`)

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `session_search` | `query`, `scope?` (`all`, `messages`, `memory`, `tasks`, `routines`), `channel?`, `limit?` (8 por defecto, 25 como mucho); o `around` (id de un mensaje) y `window?` (5 por defecto, 20 como mucho) | los resultados con dónde, quién, cuándo, el fragmento con las coincidencias entre «» y el id (`data.hits`, `data.took_ms`); con `around`, los mensajes de antes y después con el buscado marcado con `→` |

Búsqueda de texto completo (FTS5, sin LLM, #129; índice y consulta en
[Búsqueda de texto completo](nucleo.md#búsqueda-de-texto-completo-129)): sin distinguir
mayúsculas ni tildes, todas las palabras, `"frase exacta"` y `-excluida`. La descripción le
pide al bot que busque antes de decir que no lo sabe o de pedir que le repitan algo.

- **Solo lo suyo**: mensajes de su canal directo y de los canales del equipo de los que es
  miembro, su propia memoria, y sus tareas y rutinas (todas si tiene `coordination`). Pedir
  un canal ajeno da `forbidden`; leer alrededor de un mensaje ajeno, lo mismo que si no
  existiera. Lo impone el daemon con el bot del token, no el modelo.
- **¿Por qué la capacidad `memory`?** Buscar en lo hablado es recordar: la misma decisión de
  privacidad que «Recordar cosas». No se concede a nadie por defecto que no la tuviera.
- **Solo lee**: también vale en las rondas (`ROUND_TOOLS`).
- Los fragmentos salen del índice, que ya guarda el texto redactado, y la respuesta pasa otra
  vez por la redacción (por si se ha aprendido un secreto después).

### Perfil de la persona (`user_profile_propose`)

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `user_profile_propose` | `text` (1000 caracteres como mucho) y `reason` (500) | la propuesta pendiente (`data.proposal`: id, bot, texto y motivo ya redactados, estado `pending`) |

El bot propone añadir algo al `USER.md` que leen todos los bots (#218). **Nunca escribe en
él**: la propuesta queda pendiente en el store hasta que la persona la acepta (tal cual o
editada), o la rechaza, en «Sobre ti». Límites, redacción y protocolo en
[Perfil de la persona](nucleo.md#perfil-de-la-persona).

- **¿Por qué la capacidad `memory` y no una nueva?** Proponer un dato de la persona es la
  misma decisión de privacidad que apuntarlo en la memoria del bot («Recordar cosas»): quien
  no la tiene no puede guardar nada sobre ella, ni siquiera como propuesta. Y es menos
  arriesgada que `memory_add`, porque no cambia ningún prompt sin que la persona lo apruebe.
  Una capacidad aparte obligaría a activar dos interruptores para lo mismo y dejaría sin la
  herramienta a los bots que ya tienen `memory`.
- Una propuesta igual a otra pendiente, o algo que ya está en `USER.md`, da error, y cada bot
  tiene como mucho 10 pendientes: si la persona no las revisa, el bot no llena la lista.
- No hay argumento de bot: la propuesta es siempre del bot del token.

## Skills (`skills`)

Las skills `SKILL.md` de la biblioteca que la persona le activa a un bot (#190; formato,
límites y protocolo en [Skills](nucleo.md#skills-skillmd-190)). El prompt de sistema lleva su
índice (nombre y descripción); el cuerpo se carga con `skill_read`. Con Claude Code, además, se
cargan de forma nativa.

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `skill_read` | `name`, `file?` (fichero de apoyo, ruta relativa sin `..`) | el cuerpo de `SKILL.md` y la lista de sus ficheros de apoyo, o el texto del fichero (64 KiB como mucho) |
| `skill_propose` | `name`, `description` (1024 caracteres), `body` (Markdown) y `reason?` | la tarjeta pendiente (`data.suggestion`, tipo `skill`); nada cambia en la biblioteca hasta que la persona la acepta |

- **Capacidad propia, no se concede por defecto.** En la app es «Usar skills». Sin ella, el
  bot no ve el índice; con Claude Code sigue cargando sus skills activas, y cualquier bot
  recibe entera la que la persona mencione con `@nombre`.
- `skill_read` solo lee skills **activas** del bot del token; una no activa da error con la
  lista de las suyas. Los ficheros de apoyo se leen como texto: si alguno es un script, solo
  se ejecuta si el bot lo lanza con su shell, con sus permisos de siempre y el suelo de
  seguridad.
- `skill_propose` comprueba nombre, descripción y tamaño, y redacta la skill antes de
  guardarla en la tarjeta. Para mejorar una skill de la biblioteca se usa el mismo nombre.
  La tarjeta enseña la comparación y solo aplica el reemplazo si se aprueba y la versión
  anterior sigue siendo la misma. Una skill de solo lectura no se sustituye.
  Las dos van en las rondas (`ROUND_TOOLS`): leer y proponer.

## Secretos (`secrets`)

Un bot pide a la persona una clave (de API, un token, una contraseña) sin que pase por el chat
(#340). Flujo, almacén y protocolo en [Secretos de los bots](nucleo.md#secretos-de-los-bots-340).

| Herramienta | Argumentos | Devuelve |
|---|---|---|
| `secret_request` | `name` (variable de entorno en mayúsculas), `purpose`, `scope?`, `timeout_s?` (900 s; tope 3600), `expires_in_s?` (un día; tope 7) | `data.status`: `saved` («guardado como `$NOMBRE`»), `refused`, `expired` o `pending` |
| `secret_list` | — | sus secretos: nombre, para qué y dónde (`data.secrets`), nunca valores |

- **Capacidad propia, no se concede por defecto.** En la app es «Pedir secretos».
- `secret_request` deja una pregunta con `secret` (nombre, para qué y dónde): en la app es una
  tarjeta con un campo enmascarado, en el chat y en la bandeja «Te necesita»; en la CLI,
  `omabot secretos dar ID`. Espera como `ask_human`; sin respuesta a tiempo, la petición sigue
  pendiente y el aviso llega luego como mensaje. Caduca como «No».
- El bot **nunca recibe el valor**: solo «guardado como `$NOMBRE`». Desde su siguiente turno
  tiene la variable en el entorno del proceso de su motor (y de las órdenes que lance); su
  prompt de sistema lista los nombres y para qué son. Si la repite, sale como `[redactado]`.
- El nombre no puede pisar variables que cambian cómo se ejecuta el motor o sus órdenes:
  `PATH`, `HOME`, `LD_*`, `GIT_*`, `OMABOT_*`, las de los motores (`ANTHROPIC_*`, `OPENAI_*`,
  `CLAUDE_*`, `CODEX_*`…), intérpretes (`NODE_OPTIONS`, `PYTHONPATH`…) y proxies
  (`secret_name_error` en `omabot-proto`).
- Ninguna de las dos va en las rondas: allí no se pide nada a la persona ni se inyectan
  secretos.

## Cómo añadir una herramienta

1. Crea `crates/omabotd/src/tools/<nombre>.rs` con una función que devuelva un `Tool`:

   ```rust
   pub fn tool() -> Tool {
       Tool::new(
           "task_create",                       // snake_case, ≤ 64 caracteres
           "Crea una tarea en el tablero…",     // lo que lee el modelo
           json!({"type": "object", "properties": {…}, "required": […]}),
           |ctx: ToolCtx, args: Value| async move {
               // ctx.bot es quien llama; args ya es un objeto JSON.
               Ok(ToolOutput::text("hecho").with_data(json!({…})))
           },
       )
   }
   ```

   `Err(String)` es un fallo que verá el modelo (`isError`). Valida los argumentos en el
   manejador, porque el registro solo garantiza que llegan como objeto.
2. Regístrala en `ToolHost::new` (`registry.register(<nombre>::tool())`).
3. Decide qué capacidad la concede. Puede entrar en un grupo de `GROUPS` o ser una
   capacidad suelta con su nombre; en ese caso, añádela a `TOOL_CAPABILITIES` en
   `omabot-proto` (y a la app si debe poder marcarse desde allí).
4. Si necesita estado del daemon, usa `ctx.hub` (el `Hub`): las de coordinación llaman a
   métodos `pub(crate)` suyos (`create_bot_by`, `send_from_bot`, `await_turn`,
   `create_task`, `forge_for`, `ask_human`…). `parse_args` deserializa los argumentos con
   `serde` y devuelve el error que verá el modelo.
5. Pruébala con el motor falso (`/tool <nombre> {…}`) y en `crates/omabotd/tests/mcp.rs`.

## Pruebas

- `crates/omabotd/src/mcp.rs`: la capa JSON-RPC y MCP con un backend falso. Cubre la
  negociación, las notificaciones y los errores.
- `crates/omabotd/src/tools/`: el registro, las capacidades, los tokens (revocación y
  caducidad) y `ToolHost`. Las herramientas del Coordinador se prueban sobre un `Hub` real
  con SQLite en memoria y el motor falso (`Hub::for_tests`, `ToolHost::call_as`), y las
  de forja con una forja falsa.
- `crates/omabotd/tests/mcp.rs`: el daemon en el propio proceso, el binario `omabotd mcp`
  real y un cliente MCP mínimo. Comprueba lo siguiente:
  - un bot con la capacidad `omabot_ping` la lista y la llama;
  - el principal (solo `coordination`) y un bot sin capacidades reciben «Permiso denegado»;
  - se rechazan un token inventado, un token de otro bot y un token revocado;
  - el socket de herramientas lista y llama con un token válido, lo rechaza vacío, inventado o
    ausente, y deniega todas las demás peticiones de la referencia del protocolo;
  - un turno del motor falso llama a la herramienta por el camino completo, y conceder o
    retirar la capacidad con `update_bot` surte efecto en el siguiente turno;
  - el Coordinador, con guiones `/tool …` del motor falso, crea un bot, le envía un prompt,
    espera su turno, lee la transcripción y apunta la tarea;
  - un bot sin `coordination` no ve ni puede usar las herramientas del Coordinador;
  - `ask_human` de ida y vuelta (`waiting_approval`, `answer_question` y respuesta en el
    mismo turno) y una pregunta pendiente que sobrevive a un reinicio.
- `crates/omabotd/src/hub/approvals.rs`: caducidad con un reloj simulado (nada antes del
  plazo; después, `expired` con la opción negativa, mensaje y turno para el bot, y ya no se
  responde), una llamada que espera y recibe `expired`, respuestas seguras que nunca son un
  «sí», «permitir para esta sesión» (la siguiente igual no pregunta; otro alcance u otro bot
  sí; revocada, vuelve a preguntar), concesiones con plazo y que fusionar nunca se concede.
- `crates/omabotd/tests/dev_loop.rs`: el bucle de extremo a extremo con el motor falso
  guionizado, una forja falsa (`Daemon::set_forge_factory`) y un repositorio temporal con
  un remoto bare. El Coordinador elige con `issue_next` (orden por prioridad, descarta una
  issue con dependencia abierta), asigna con `issue_assign` (etiqueta, comentario,
  asignación; rechaza la segunda tarea del bot y el límite global), hace `task_start` y
  `bot_send`; el bot hace `task_commit_push` (commit con trailers en el remoto, `main`
  intacta) y `pr_create` (PR contra `main` con `Closes #2`). La tarea queda en `pr_open` y
  la forja no recibe ninguna llamada de merge.
- `crates/omabotd/tests/plan_issues.rs`: `plan_issues` de extremo a extremo con el motor falso
  guionizado y la forja falsa (compartida con `dev_loop` en `tests/support/`). Un plan con un
  ciclo no llega a preguntar; sin respuesta, con «No» o con «Sí, pero…» no se crea nada; con
  «Sí, créalas» se crean en orden topológico, con `- Depende de #N` reales, todas las secciones
  de la plantilla y sus etiquetas, y `issue_next` solo ofrece la que no tiene dependencias
  abiertas; una confirmación tardía con `question_id` crea su plan y no otro; la pregunta de
  un plan no admite «permitir para esta sesión».
- `crates/omabotd/src/assign.rs` (selector con un conjunto de ejemplo) y
  `crates/omabotd/src/devgit.rs` (commit, push sin force, rechazo de otras ramas y
  `GIT_ASKPASS`).

Prueba de humo con Claude Code real, con un socket y unos datos temporales. Antes hay que
dar al principal la capacidad `omabot_ping` desde la app o con `update_bot`:

```sh
OMABOT_SOCKET=/tmp/x/omabotd.sock OMABOT_DATA_DIR=/tmp/x/data OMABOT_ENGINE=claude ./target/debug/omabotd &
OMABOT_SOCKET=/tmp/x/omabotd.sock ./target/debug/omabot say "Llama a omabot_ping con message='humo' y dime qué devuelve"
```

### Bandeja de trabajo de Logseq

En Linux, pulsa **Elegir carpeta** en la bandeja y selecciona el grafo; la app recuerda
la elección en su perfil. Debe contener `pages` o `journals`. Si usas
Logseq con base de datos, exporta a Markdown y vuelve a exportar para reflejar cambios.
La bandeja lee directamente los archivos visibles `.md` de esas dos carpetas al abrir
la vista y al pulsar **Actualizar**. No sigue enlaces en el grafo ni recorre subcarpetas.
Reconoce bloques de lista con TODO, DOING, NOW, LATER, WAITING o DONE y muestra la página de
origen. Dos bloques con el mismo texto en líneas distintas son tareas distintas.

La lectura es local y no necesita un bot ni concede acceso a las notas a los bots.
Agrupa por página o fecha, permite buscar y pone primero las prioridades `[#A]`, `[#B]` y
`[#C]`. Una tarea está en espera si usa WAITING o la etiqueta `#esperando`, `#en-espera` o
`#waiting`. Las resueltas se muestran durante 30 días naturales desde su `CLOSED:`; sin él
vale la fecha de la nota diaria, y si no hay ninguna de las dos no se muestran. Si la última
nota diaria tiene más de una semana, avisa de que la carpeta puede no estar sincronizada.
Los pendientes solo se mantienen en memoria. Si falla la actualización se avisa y se
conserva la última lectura de la vista. Los límites son 1 MiB por archivo, 64 MiB por
lectura, 20 000 entradas de directorio y 10 000 tareas con hasta 8192 bytes de texto.
Los borradores del antiguo buzón siguen en **Hilos y borradores locales**.
