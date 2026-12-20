# Referencia del protocolo local

Esta referencia cubre las tramas del socket Unix de omaBOT. Los ejemplos usan
datos ficticios y, salvo los intercambios descritos en el texto, son
independientes. Un ejemplo que se puede deserializar no implica que la
operación vaya a tener éxito sin los bots, canales u otros recursos indicados.
El [esquema JSON](protocol.schema.json) define también los campos opcionales y
tipos anidados. Para descubrir el socket de la instancia y configurar el daemon,
consulta [Núcleo](nucleo.md).

## Encuadre y compatibilidad

Un objeto JSON UTF-8 por línea, terminado en salto de línea. El cliente manda
`id` y `req`; la réplica con `kind: "reply"` tiene ese mismo `id` y su
`reply`. Las notificaciones llevan `kind: "event"` y `event`, no un ID de
petición. No se correlaciona por posición: las peticiones lentas pueden
responder fuera de orden y un evento puede intercalarse.

Envía `hello` primero. Los clientes propios solicitan v1; un daemon con
negociación devuelve la versión elegida en `protocol_version`, el mínimo
en `min_supported` y las capacidades del cable en `capabilities`. Si la
versión no es compatible, devuelve `protocol_mismatch` y cierra la conexión.
Un saludo anterior puede omitir el mínimo y las capacidades. No deduzcas que
una operación nueva existe solo por haber negociado v1: consulta las
capacidades anunciadas cuando haya una para ella. Para operaciones sin
indicador de soporte, el cliente debe conocer la versión de su daemon o
degradar ante una petición no reconocida. No repitas una mutación cuyo
resultado no se conoce.

Un cliente que admita extensiones ignora campos nuevos y tipos de evento
desconocidos, pero no trata como válido un evento conocido malformado. Conserva
el cursor de un evento desconocido correctamente encuadrado. Un daemon
anterior puede omitir campos opcionales como `active_replies` en el historial,
`responders` en la aceptación, `last_seq` en la suscripción o `seq` en los
eventos. Si una función depende de ellos, usa una lectura de estado o desactiva
esa función en lugar de suponer que está disponible.

En `merge_readiness.jobs`, `skipped_names` también es opcional: ausente significa
que el detalle de los omitidos no se conoce, mientras que una lista vacía confirma
que no hubo omitidos. La lista se limita a 50 nombres; `skipped_names_truncated`
indica si se recortó. Ambos campos son opcionales: clientes anteriores los ignoran
y daemons anteriores pueden no enviarlos.

## Herramientas y autorización

La columna «Soporte o acceso» señala el indicador de soporte negociado o un
requisito particular. «—» significa que no hay un indicador propio, no que la
petición esté exenta de autorización o validación. Las capacidades del saludo
no conceden permisos. Las peticiones del cliente local no necesitan una
capacidad de bot por el mero hecho de usar el socket; el daemon valida el
destino, la acción y las restricciones que correspondan.

`tool_list` y `tool_call` sí exigen un token de sesión del bot indicado.
`tool_list` devuelve el subconjunto accesible en esa sesión. Al invocar una
herramienta ordinaria, el servidor vuelve a comprobar la capacidad de esa
herramienta y las restricciones de la sesión, como las de una ronda. Consulta
[Herramientas](herramientas.md) para el reparto por capacidad. Las sesiones de
adaptador y el puente de aprobaciones tienen restricciones propias. Un token
inválido da `unauthorized`; una herramienta conocida pero no permitida,
`forbidden`.

El puente `omabotd mcp` las manda por un socket aparte, `<socket>.mcp`, que solo
admite estas dos peticiones y no necesita `hello`. Cualquier otra de esta
referencia recibe ahí `forbidden`, y una trama sin el campo `token`,
`bad_request`. El socket principal las sigue admitiendo todas, también estas dos.

## Secuencia de un turno

1. Un `send_message` ordinario devuelve `message_accepted`. `message_id`
   identifica la entrada y `reply_id` identifica el turno de respuesta. En un
   grupo, `responders` puede enumerar varios pares de bot y turno. El daemon
   guarda y publica la entrada con `message_created` antes de lanzar el
   motor; una suscripción puede ver esa publicación antes de la aceptación
   por el socket.
2. Un bot ocupado puede aceptar con `delivery: "queued"`. Es la cola de
   mensajes del bot: observa `queue_changed` o lee `list_queue`. Todavía no
   es un mensaje publicado en el canal. Al sacar la cola se publican las
   entradas con `message_created`; varias compatibles pueden ir juntas al
   último turno del lote. No esperes un `message_done` independiente por
   cada entrada agrupada. `send_queued_now` adelanta un elemento si el daemon
   anuncia esa capacidad. Una aceptación `steered` orienta el turno en curso,
   no inicia otro; `stopped` tampoco promete una respuesta nueva.
3. La cola de plazas del daemon (#619) es distinta. Un turno que ya tiene
   entrada publicada puede esperar plaza y mostrar `sleeping`. Al conseguirla,
   pasa a ejecutar. Algunas esperas de herramientas, preguntas o controles
   ceden la plaza. Antes de devolver el resultado al motor, el mismo turno
   tiene que ser readmitido; no hay otro `message_accepted` ni se duplica
   la entrada. El plazo de `bot_await_turn` incluye la readmisión: si vence
   mientras espera, se cancela el turno que llamó. Una cancelación o el
   apagado interrumpen la admisión sin borrar lo ya guardado; las plazas no
   se restauran tras reiniciar. Puedes ver actividad, cambios de estado o
   preguntas entre los fragmentos. Sus estados no son un reloj del turno.
4. Los `message_delta` se acumulan por `message_id` de la respuesta; el
   `message_done` lleva el texto final completo que sustituye lo mostrado en
   vivo. Un fallo o cancelación puede producir un evento `error` o
   `turn_cancelled` en vez del final normal. No supongas que todo turno
   produce texto: los turnos que terminan en silencio no tienen por qué
   producir una burbuja final. Los otros turnos pueden intercalar eventos.

La implementación de referencia está en el [hub](../crates/omabotd/src/hub.rs),
la [cola de mensajes](../crates/omabotd/src/hub/busy.rs) y la
[cola de plazas](../crates/omabotd/src/hub/turn_queue.rs).

## Reconexión

1. Guarda el último `seq` que hayas procesado, incluidos los eventos futuros
   que se puedan ignorar. Un evento sin `seq` no avanza el cursor. Los deltas
   y las instantáneas efímeras no se recuperan del log.
2. Abre otra conexión, renegocia `hello` y manda `subscribe` con
   `after_seq`. La respuesta `subscribed.last_seq` delimita la foto de la
   suscripción. Después de esa respuesta llegan los eventos guardados con
   `after_seq < seq <= last_seq` en orden, y luego los vivos. No adelantes tu
   cursor hasta `last_seq` antes de procesar el replay.
3. Con `resync_required` no se reproduce el tramo perdido. Reconstruye estado
   con listados e historial, usa la frontera anunciada para la sesión nueva y
   no trates los deltas perdidos como texto completo. Haz una resincronización
   similar si el daemon anterior no anuncia una frontera o si avisa de que la
   suscripción se quedó atrás. `events_after` permite leer por páginas el log
   cuando se anuncia esa capacidad.
4. Perder el socket no cancela un turno aceptado y lanzado. Al volver, consulta
   el historial y, si está disponible, `active_replies`; `list_queue` muestra
   entradas aún en espera en el bot. Un reinicio del daemon no equivale a
   reconectar al mismo proceso. Si se perdió la respuesta de una petición
   mutante, consulta el estado antes de reenviarla.

La reanudación vive en el [servidor del socket](../crates/omabotd/src/server.rs)
y el [puente de escritorio](../apps/desktop/src-tauri/src/bridge.rs).

### Concesiones de tarea

Para estas concesiones, la tarea está en marcha mientras esté en progreso, con
el PR abierto o en revisión, con cambios pedidos o a la espera de fusión. Solo
puede usarlas el mismo bot asignado en un turno acreditado de esa tarea. El bot
revisor no hereda la concesión por revisar el PR.

La concesión se liga a la ruta y a la identidad del directorio del worktree. Si
al comprobarlo falta el directorio, no se puede abrir sin seguir un enlace
simbólico o ya no es el mismo, se revoca el permiso de tarea.
La identidad se toma al preparar cada turno, no al crear el worktree.

## Peticiones

| Variante | Ejemplo JSON | Significado | Soporte o acceso |
| --- | --- | --- | --- |
| `list_receipts` | `{"id":1,"req":{"type":"list_receipts"}}` | Página reciente (por defecto) o ascendente desde `after`, para exportar. | — |
| `verify_receipts` | `{"id":1,"req":{"type":"verify_receipts"}}` | Comprueba la integridad de la cadena de recibos. | — |
| `get_task_goal` | `{"id":1,"req":{"type":"get_task_goal","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Consulta la última ejecución del modo objetivo de una tarea. | — |
| `start_task_goal` | `{"id":1,"req":{"type":"start_task_goal","spec":{"criteria":"ejemplo","max_cost_micros":1,"max_iterations":1,"objective":"ejemplo","timeout_s":1},"task_id":"018f0000-0000-7000-8000-000000000006"}}` | La persona fija el objetivo y arranca una ejecución acotada. | — |
| `list_bot_library` | `{"id":1,"req":{"type":"list_bot_library","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Biblioteca local de un bot (distinta de los ficheros de identidad). | — |
| `read_bot_library_file` | `{"id":1,"req":{"type":"read_bot_library_file","bot_id":"018f0000-0000-7000-8000-000000000002","file":{"path":"docs/ejemplo.md","source":"workspace"}}}` | Lee un fichero autorizado a trozos para previsualizarlo o abrir una copia. | — |
| `export_office_report_docx` | `{"id":1,"req":{"type":"export_office_report_docx","bot_id":"018f0000-0000-7000-8000-000000000002","title":"Informe de ejemplo","revision":2,"markdown":"## Resumen\\nBalance: 1.234,56 €.","allowed_origins":["https://ejemplo.test"]}}` | Genera un DOCX local de la revisión indicada, conserva las versiones anteriores y devuelve avisos de saneado, fuentes cambiadas o fuentes no incrustadas. `allowed_origins` limita los enlaces de citas admitidos. | — |
| `export_office_report_pdf` | `{"id":1,"req":{"type":"export_office_report_pdf","bot_id":"018f0000-0000-7000-8000-000000000002","title":"Informe de ejemplo","revision":2,"markdown":"## Resumen\\nBalance: 1.234,56 €.","allowed_origins":["https://ejemplo.test"]}}` | Genera un PDF local con el mismo saneado que DOCX, conserva las versiones anteriores y devuelve avisos sobre saneado y la fuente estándar Helvetica no incrustada. `allowed_origins` limita los enlaces de citas admitidos. Para revisarlo, selecciónalo en la Biblioteca del bot y pulsa «Abrir en el sistema» para usar el visor PDF configurado. | — |
| `import_minutes` | `{"id":1,"req":{"type":"import_minutes","source":"acta.txt","version":"sha256:…","source_text":"ACUERDO: Enviar el resumen","partial_transcript":false,"entries":[{"status":"accepted","text":"Enviar el resumen","line_start":1,"line_end":1,"excerpt":"ACUERDO: Enviar el resumen"}]}}` | Valida las citas contra el texto original y devuelve un `proposal_id` temporal del daemon. La propuesta conserva la fuente y la selección revisada; no crea tareas hasta `confirm_minutes_import`. El daemon calcula la versión SHA-256 y guarda la fuente exacta al importar. | `minutes_prepared` |
| `confirm_minutes_import` | `{"id":1,"req":{"type":"confirm_minutes_import","proposal_id":"018f0000-0000-7000-8000-000000000006"}}` | Confirma una propuesta pendiente guardada por el daemon y devuelve tareas nuevas, diferencias y si esa versión ya se había importado. | `minutes_imported` |
| `export_csv_xlsx` | `{"id":1,"req":{"type":"export_csv_xlsx","bot_id":"018f0000-0000-7000-8000-000000000002","title":"Datos de campaña","csv":"Gasto,Ingresos\\n80,240"}}` | Genera un libro XLSX nuevo con las hojas Origen, Cálculos y Resumen desde CSV, y lo conserva como una nueva versión de la Biblioteca. Los valores importados son datos inertes; solo las métricas generadas incluyen fórmulas. | — |
| `export_pptx` | `{"id":1,"req":{"type":"export_pptx","bot_id":"018f0000-0000-7000-8000-000000000002","presentation":{"title":"Resultados","objective":"Evaluar la campaña","results":[{"label":"Conversión","value":"12,5","unit":"%","source":"conjunto ficticio A","period":"mayo de 2026"}],"explanation":"Muestra ficticia","proposals":["Validar"],"decision":"Aprobar","assumptions":[]},"order":["objective","results","explanation","proposals","decision"]}}` | Genera una presentación editable de cinco secciones con notas, y conserva cada exportación como una versión nueva de la Biblioteca. `order` puede omitirse o ir vacío para usar el orden predeterminado; si se indica, debe incluir cada sección una vez. | — |
| `hello` | `{"id":1,"req":{"type":"hello","protocol_version":1,"client":"cliente de ejemplo","client_version":"1.0.0"}}` | Negocia la versión. Enviar antes de las demás peticiones. | — |
| `status` | `{"id":1,"req":{"type":"status"}}` | Lee la instantánea básica del daemon: versión, motor y recuentos. | — |
| `list_clients` | `{"id":1,"req":{"type":"list_clients"}}` | Conexiones abiertas con el daemon y el cliente que se presentó en cada una (#187). | — |
| `doctor` | `{"id":1,"req":{"type":"doctor"}}` | Diagnóstico del entorno del daemon (#26): datos, base de datos, motores, forjas, repositorios, log y llavero. Comprueba versiones y conexiones; no lanza turnos. | — |
| `check_keyring` | `{"id":1,"req":{"type":"check_keyring"}}` | Comprueba la colección predeterminada sin abrir diálogos. | — |
| `bug_report` | `{"id":1,"req":{"type":"bug_report"}}` | Material para un informe de fallo local (#27): versiones, log y errores recientes, redactados. `log_lines` por defecto `DEFAULT_BUGREPORT_LOG_LINES`, como mucho `MAX_BUGREPORT_LOG_LINES`. | — |
| `list_bots` | `{"id":1,"req":{"type":"list_bots"}}` | Lista los bots activos y su ficha de configuración. | — |
| `create_bot` | `{"id":1,"req":{"type":"create_bot","name":"Ejemplo"}}` | Crea un bot (y su canal directo). Solo `name` es obligatorio. | — |
| `create_initial_team` | `{"id":1,"req":{"type":"create_initial_team","request_id":"018f0000-0000-7000-8000-000000000001","members":[{"template":"writer"}]}}` | Crea o reutiliza un bot activo por plantilla. Repetir el UUID y los mismos miembros devuelve el resultado original. | `create_initial_team` en `hello.capabilities`. |
| `update_bot` | `{"id":1,"req":{"type":"update_bot","id":"018f0000-0000-7000-8000-000000000001","name":"Ejemplo"}}` | Sustituye la configuración de un bot. El principal no puede dejar de serlo sin más: hay que marcar otro como principal. | — |
| `dismiss_onboarding` | `{"id":1,"req":{"type":"dismiss_onboarding","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Cierra la guía de primer arranque para el bot indicado, en una conexión identificada y ligada a su proceso. | Conexión ligada a su proceso. |
| `delete_bot` | `{"id":1,"req":{"type":"delete_bot","id":"018f0000-0000-7000-8000-000000000001"}}` | Retira un bot del equipo (su historial se conserva). El principal solo se puede retirar si a la vez se designa otro con `new_front`. | — |
| `set_front` | `{"id":1,"req":{"type":"set_front","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Convierte a `bot_id` en el bot principal (el anterior deja de serlo). La capacidad `coordination` no se traspasa sola: con `grant_coordination` se le da también. Responde `Reply::Bot` con el nuevo principal. | — |
| `get_bot_files` | `{"id":1,"req":{"type":"get_bot_files","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Ficheros de identidad de un bot (`BOT_FILES`). Responde `Reply::BotFiles`. | — |
| `put_bot_file` | `{"id":1,"req":{"type":"put_bot_file","bot_id":"018f0000-0000-7000-8000-000000000002","content":"ejemplo","name":"Ejemplo"}}` | Escribe uno de los ficheros de identidad de un bot (`name`: uno de `BOT_FILES`). Responde `Reply::BotFile`. | — |
| `get_user_file` | `{"id":1,"req":{"type":"get_user_file"}}` | `USER.md`, común a todos los bots. Responde `Reply::UserFile`. | — |
| `put_user_file` | `{"id":1,"req":{"type":"put_user_file","content":"ejemplo"}}` | Escribe `USER.md`. Responde `Reply::UserFile`. | — |
| `list_memory` | `{"id":1,"req":{"type":"list_memory","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Entradas de la memoria (`MEMORY.md`) de un bot. Responde `Reply::Memory`. | — |
| `add_memory` | `{"id":1,"req":{"type":"add_memory","bot_id":"018f0000-0000-7000-8000-000000000002","text":"Hola, revisa el ejemplo."}}` | Apunta una entrada a mano (origen `persona`, fecha de hoy). Responde `Reply::Memory` y emite `memory_changed`. | — |
| `update_memory` | `{"id":1,"req":{"type":"update_memory","bot_id":"018f0000-0000-7000-8000-000000000002","id":"ejemplo","text":"Hola, revisa el ejemplo."}}` | Cambia el texto de la entrada `id` (conserva fecha y origen). Responde `Reply::Memory`; si la entrada ya no está así, `not_found`. | — |
| `forget_memory` | `{"id":1,"req":{"type":"forget_memory","bot_id":"018f0000-0000-7000-8000-000000000002","id":"ejemplo"}}` | Borra la entrada `id`. Responde `Reply::Memory`. | — |
| `clear_memory` | `{"id":1,"req":{"type":"clear_memory","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Borra toda la memoria del bot (deja `MEMORY.md` vacío). Responde `Reply::Memory`. | — |
| `pin_memory` | `{"id":1,"req":{"type":"pin_memory","bot_id":"018f0000-0000-7000-8000-000000000002","id":"ejemplo","pinned":true}}` | Fija (o suelta) la entrada `id` (#374): el ordenado no toca las fijadas. Con `until`, además, le pone caducidad (`""` la quita). Responde `Reply::Memory`. | — |
| `get_memory_tidy` | `{"id":1,"req":{"type":"get_memory_tidy","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Ordenado de la memoria de un bot (#374): configuración, última pasada y copias para deshacer. → `Reply::MemoryTidy`. | — |
| `set_memory_tidy` | `{"id":1,"req":{"type":"set_memory_tidy","bot_id":"018f0000-0000-7000-8000-000000000002","config":{"enabled":true,"every_days":1}}}` | Cambia la configuración del ordenado. → `Reply::MemoryTidy` y emite `memory_tidy_changed`. | — |
| `run_memory_tidy` | `{"id":1,"req":{"type":"run_memory_tidy","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Ordena ya la memoria del bot (aunque no haya cambiado ni toque). Corre en segundo plano: → `Reply::MemoryTidy` con `running`; el final llega en `memory_tidy_changed` (y la propuesta, en `suggestion_changed`). `conflict` si ya hay una en marcha o sin decidir. | — |
| `undo_memory` | `{"id":1,"req":{"type":"undo_memory","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Deshace el último cambio automático de la memoria (un ordenado aceptado o las caducadas): vuelve a la copia de antes. → `Reply::Memory`. | — |
| `list_profile_proposals` | `{"id":1,"req":{"type":"list_profile_proposals"}}` | Propuestas de los bots para `USER.md`: las pendientes (o todas con `all`), de la más antigua a la más nueva. Responde `Reply::ProfileProposals`. | — |
| `accept_profile_proposal` | `{"id":1,"req":{"type":"accept_profile_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Acepta una propuesta pendiente: añade su texto (o `edited_text`, si la persona lo ha cambiado) al final de `USER.md`. Responde `Reply::ProfileProposalAccepted` y emite `profile_proposal_changed`. Si ya estaba decidida, `conflict`. | — |
| `reject_profile_proposal` | `{"id":1,"req":{"type":"reject_profile_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Rechaza una propuesta pendiente (`USER.md` no cambia). Responde `Reply::ProfileProposal` y emite `profile_proposal_changed`. | — |
| `list_bot_proposals` | `{"id":1,"req":{"type":"list_bot_proposals"}}` | Propuestas de cambio de configuración entre bots (`bot_update`, #201): las pendientes (o todas con `all`), de la más antigua a la más nueva; con `bot_id`, solo las de ese bot. Responde `Reply::BotProposals`. | — |
| `accept_bot_proposal` | `{"id":1,"req":{"type":"accept_bot_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Acepta una propuesta pendiente: aplica sus cambios y registra una versión nueva. Responde `Reply::BotProposalAccepted` y emite `bot_proposal_changed` y `bot_updated`. Si ya estaba decidida, o la configuración ha cambiado desde entonces, `conflict`. | — |
| `reject_bot_proposal` | `{"id":1,"req":{"type":"reject_bot_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Rechaza una propuesta pendiente (la configuración no cambia). Responde `Reply::BotProposal` y emite `bot_proposal_changed`. | — |
| `list_bot_versions` | `{"id":1,"req":{"type":"list_bot_versions","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Historial de configuración de un bot, de la versión más nueva a la más antigua, con el diff de cada una respecto a la anterior. Responde `Reply::BotVersions`. | — |
| `revert_bot` | `{"id":1,"req":{"type":"revert_bot","bot_id":"018f0000-0000-7000-8000-000000000002","version":1}}` | Vuelve a la configuración de la versión `version`, lo que crea una versión nueva. Responde `Reply::BotReverted` y emite `bot_updated`. | — |
| `list_permission_rules` | `{"id":1,"req":{"type":"list_permission_rules","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Reglas de permisos de un bot (#69), en orden. Responde `Reply::PermissionRules`. | — |
| `set_permission_rules` | `{"id":1,"req":{"type":"set_permission_rules","bot_id":"018f0000-0000-7000-8000-000000000002","rules":[]}}` | Sustituye las reglas de permisos de un bot (añadir, editar, quitar y ordenar se hacen mandando la lista entera). Queda como versión de su configuración. Responde `Reply::PermissionRules` y emite `permission_rules_changed`. | — |
| `apply_developer_permission_rules` | `{"id":1,"req":{"type":"apply_developer_permission_rules","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Añade las reglas de serie que le falten a un bot programador, sin quitar ni reordenar las suyas. Con otro papel, `bad_request`. Responde `Reply::PermissionRules`. | — |
| `get_approval_description` | `{"id":1,"req":{"type":"get_approval_description"}}` | Estado de la explicación orientativa de órdenes desconocidas (#554). | — |
| `get_utility_models` | `{"id":1,"req":{"type":"get_utility_models"}}` | Sin argumentos. | `utility_models` |
| `set_utility_model` | `{"id":1,"req":{"type":"set_utility_model","choice":{"kind":"inherit"},"usage":"general"}}` | Campos del ejemplo: `choice`, `usage`. | `utility_models` |
| `test_utility_model` | `{"id":1,"req":{"type":"test_utility_model","usage":"general"}}` | Campos del ejemplo: `usage`. | `utility_models` |
| `set_approval_description` | `{"id":1,"req":{"type":"set_approval_description","enabled":true}}` | Activa o desactiva la explicación orientativa (#554). | — |
| `get_approval_review` | `{"id":1,"req":{"type":"get_approval_review","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Estado del interruptor de auto-revisión del bot (#209). | — |
| `set_approval_review` | `{"id":1,"req":{"type":"set_approval_review","bot_id":"018f0000-0000-7000-8000-000000000002","enabled":true}}` | Cambia el interruptor de auto-revisión del bot (#209). Solo por el socket de control. | — |
| `get_permission_mode` | `{"id":1,"req":{"type":"get_permission_mode"}}` | Modo de permisos #448. Sin bot, consulta el ajuste global. | — |
| `set_permission_mode` | `{"id":1,"req":{"type":"set_permission_mode"}}` | Modo de permisos #448. Sin modo, vuelve al valor por defecto (o a heredar). | — |
| `ask_next_automatic_permission` | `{"id":1,"req":{"type":"ask_next_automatic_permission","entry_id":1}}` | Convierte una aprobación automática de la actividad en una regla exacta de preguntar. | — |
| `get_fallback` | `{"id":1,"req":{"type":"get_fallback","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Motores de respaldo de un bot (#40). → `Reply::Fallback`. | — |
| `set_fallback` | `{"id":1,"req":{"type":"set_fallback","bot_id":"018f0000-0000-7000-8000-000000000002","fallback":{}}}` | Cambia los motores de respaldo de un bot. → `Reply::Fallback`. | — |
| `get_injection_mode` | `{"id":1,"req":{"type":"get_injection_mode","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Modo del escáner de inyección de un bot (#71). → `Reply::InjectionMode`. | — |
| `set_injection_mode` | `{"id":1,"req":{"type":"set_injection_mode","bot_id":"018f0000-0000-7000-8000-000000000002","mode":"warn"}}` | Cambia el modo del escáner de inyección de un bot. → `Reply::InjectionMode`. | — |
| `list_channels` | `{"id":1,"req":{"type":"list_channels"}}` | Lista los canales activos visibles para el cliente. | — |
| `list_channel_pages` | `{"id":1,"req":{"type":"list_channel_pages","channel":"#general"}}` | Páginas del canal (nombre o UUID). `before` pagina usando el último ID recibido. | — |
| `get_channel_page` | `{"id":1,"req":{"type":"get_channel_page","channel":"#general","page_id":"018f0000-0000-7000-8000-000000000001"}}` | Última revisión de una página del canal. | — |
| `create_channel` | `{"id":1,"req":{"type":"create_channel","name":"Ejemplo"}}` | Crea un canal del equipo. Responde `Reply::Channel` y emite `channel_created`. | — |
| `update_channel` | `{"id":1,"req":{"type":"update_channel","channel":"#general"}}` | Cambia un canal del equipo (`channel`: nombre o UUID). Los campos ausentes no se tocan; `description`, `instructions` y `workdir` vacíos se borran. `#general` no se puede renombrar. Responde `Reply::Channel` y emite `channel_updated`. | — |
| `archive_channel` | `{"id":1,"req":{"type":"archive_channel","channel":"#general"}}` | Archiva un canal del equipo (o lo recupera con `archived: false`). Ni `#general` ni los directos se archivan. Responde `Reply::Channel` y emite `channel_updated`. | — |
| `get_channel` | `{"id":1,"req":{"type":"get_channel","channel":"#general"}}` | Un canal con sus instrucciones (`CHANNEL.md`). Responde `Reply::ChannelInfo`. | — |
| `list_templates` | `{"id":1,"req":{"type":"list_templates"}}` | Catálogo de plantillas de bots. Responde `Reply::Templates`. | — |
| `export_template` | `{"id":1,"req":{"type":"export_template","source":{"id":"018f0000-0000-7000-8000-000000000001","kind":"bot"}}}` | Campos del ejemplo: `source`. | — |
| `preview_external_agent` | `{"id":1,"req":{"type":"preview_external_agent","source":{"content":"ejemplo","format":"claude_code"}}}` | Convierte y revisa ficheros externos sin crear objetos en omaBOT. | — |
| `prepare_external_draft` | `{"id":1,"req":{"type":"prepare_external_draft","preview_id":"ejemplo","source":{"content":"ejemplo","format":"claude_code"}}}` | Devuelve un JSON de omaBOT solo si coincide con la vista previa sin bloqueos. | — |
| `preview_template` | `{"id":1,"req":{"type":"preview_template","document":"ejemplo"}}` | Campos del ejemplo: `document`. | — |
| `import_template` | `{"id":1,"req":{"type":"import_template","document":"ejemplo","grants":[],"preview_id":"ejemplo"}}` | Campos del ejemplo: `document`, `grants`, `preview_id`. | — |
| `send_message` | `{"id":1,"req":{"type":"send_message","channel":"#general","text":"Hola"}}` | `channel` admite nombre (`general` o `#general`) o UUID. `attachments`: adjuntos ya subidos con `Request::UploadAttachment` y aún sin mensaje. Con adjuntos, `text` puede ir vacío. | — |
| `orient_turn` | `{"id":1,"req":{"type":"orient_turn","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","text":"Hola, revisa el ejemplo.","turn_id":"018f0000-0000-7000-8000-000000000004"}}` | Dirige un turno concreto. No interpreta menciones ni encola si el turno ya no coincide. | `orient_turn` |
| `run_message` | `{"id":1,"req":{"type":"run_message","bot_id":"018f0000-0000-7000-8000-000000000002","text":"Hola, revisa el ejemplo."}}` | Envía un mensaje literal al bot en su canal, en un turno independiente de CI. Responde con `MessageAccepted`, después `RunEvent` y finalmente `RunFinished` con el mismo id de petición. No requiere suscripción global. | — |
| `apply_team` | `{"id":1,"req":{"type":"apply_team","team":{"bots":[]}}}` | Compara o aplica una configuración declarativa sin retirar entidades no listadas. | — |
| `upload_attachment` | `{"id":1,"req":{"type":"upload_attachment","name":"ejemplo.txt","size":4,"data":"SG9sYQ==","offset":0,"last":true}}` | Sube un trozo de un adjunto. El primero va sin `upload_id` y con `name` y `size` (el total); el daemon responde `Reply::UploadProgress` con el `upload_id` que llevan los demás. `offset` es la posición del trozo (tiene que ser lo ya recibido) y `data` sus bytes en base64 (como mucho `MAX_UPLOAD_CHUNK`). El trozo con `last` cierra la subida y devuelve `Reply::Attachment`. | — |
| `get_attachment` | `{"id":1,"req":{"type":"get_attachment","id":"018f0000-0000-7000-8000-000000000001"}}` | Lee un adjunto a trozos: `length` bytes (como mucho `MAX_DOWNLOAD_CHUNK`) desde `offset`. Responde `Reply::AttachmentData`. | — |
| `subscribe` | `{"id":1,"req":{"type":"subscribe","after_seq":40}}` | Recibe eventos en vivo y, con el cursor opcional, los guardados desde él. | — |
| `events_after` | `{"id":1,"req":{"type":"events_after","seq":1}}` | Eventos guardados en el log con `seq` posterior al dado, en orden, hasta `limit` (`DEFAULT_EVENTS_LIMIT` por defecto, como mucho `MAX_EVENTS_LIMIT`). Los deltas de texto no se guardan: el texto completo va en `message_done`. | `events_after` |
| `list_messages` | `{"id":1,"req":{"type":"list_messages","channel":"#general"}}` | Historial de un canal: los últimos `limit` mensajes en orden cronológico. `channel` admite nombre o UUID; `limit` por defecto `DEFAULT_HISTORY_LIMIT`. | — |
| `last_bot_message` | `{"id":1,"req":{"type":"last_bot_message","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Vista redactada del último mensaje del bot principal en #general. El id debe coincidir con el principal actual. | `last_bot_message` |
| `list_messages_around` | `{"id":1,"req":{"type":"list_messages_around","message_id":"018f0000-0000-7000-8000-000000000005"}}` | Historial alrededor de un mensaje (p. ej. un resultado de `Request::Search`), para saltar a él: `before` mensajes antes (por defecto `DEFAULT_HISTORY_LIMIT`), él y todos los de después, hasta `MAX_HISTORY_LIMIT` en total (si hay más después, los más recientes se quedan fuera). Responde `Reply::Messages` con su canal. | — |
| `search` | `{"id":1,"req":{"type":"search","query":"ejemplo"}}` | Búsqueda de texto completo (#129) en mensajes, memoria de los bots, tareas, rutinas y skills de la biblioteca (#412) (FTS5, sin LLM; ver `search`). `query`: palabras (todas tienen que aparecer, sin distinguir mayúsculas ni tildes), `"frase exacta"` y `-excluida`. `scope` por defecto `all`; `channel` (nombre o UUID) limita a los mensajes de ese canal; `limit` por defecto `DEFAULT_SEARCH_LIMIT`, como mucho `MAX_SEARCH_LIMIT`. Ordena por relevancia. Responde `Reply::SearchResults`. | — |
| `bot_states` | `{"id":1,"req":{"type":"bot_states"}}` | Lee los estados actuales de los bots. Útil al conectar o resincronizar. | — |
| `list_engines` | `{"id":1,"req":{"type":"list_engines"}}` | Catálogo de motores. Se detecta una vez y se guarda; `refresh` vuelve a detectar. | — |
| `set_engine_config` | `{"id":1,"req":{"type":"set_engine_config","engine_id":"ejemplo"}}` | Configura un motor de API. `api_key`: nueva clave (va al llavero); `clear_api_key`: borrarla. `attempt_id` es un UUID opcional que identifica el intento de guardar la clave. | — |
| `check_engine_key_save` | `{"id":1,"req":{"type":"check_engine_key_save","engine_id":"ejemplo","attempt_id":"018f0000-0000-7000-8000-000000000005"}}` | Consulta un intento sin escribir ni acceder al llavero. Devuelve `engine` si se confirmó y su clave sigue configurada, o `done` si no puede acreditarlo. | — |
| `set_claude_setup_token` | `{"id":1,"req":{"type":"set_claude_setup_token"}}` | Guarda en el llavero el token de `claude setup-token`. Sin token, lo revoca. | — |
| `test_engine` | `{"id":1,"req":{"type":"test_engine","engine_id":"ejemplo"}}` | Prueba un motor con los valores dados o, si faltan, con los guardados. | — |
| `list_plugins` | `{"id":1,"req":{"type":"list_plugins"}}` | Sin argumentos. | — |
| `save_plugin` | `{"id":1,"req":{"type":"save_plugin","display_name":"ejemplo","kind":"github"}}` | Crea (`id` vacío) o actualiza un complemento. `token` va al llavero. | — |
| `set_bot_forge_token` | `{"id":1,"req":{"type":"set_bot_forge_token","bot_id":"018f0000-0000-7000-8000-000000000002","plugin_id":"ejemplo"}}` | Identidad opcional de bot para operaciones de PR. Sin token, vuelve al común. | — |
| `delete_plugin` | `{"id":1,"req":{"type":"delete_plugin","id":"ejemplo"}}` | Campos del ejemplo: `id`. | — |
| `test_plugin` | `{"id":1,"req":{"type":"test_plugin","id":"ejemplo"}}` | Prueba la conexión de un complemento guardado (en forjas: `whoami`). | — |
| `tool_list` | `{"id":1,"req":{"type":"tool_list","bot_id":"018f0000-0000-7000-8000-000000000002","token":"solo-ejemplo-no-valido"}}` | Devuelve el catálogo que permite la sesión del bot. | Token de sesión; ver [Herramientas](#herramientas-y-autorización). |
| `tool_call` | `{"id":1,"req":{"type":"tool_call","bot_id":"018f0000-0000-7000-8000-000000000002","name":"omabot_ping","token":"solo-ejemplo-no-valido","args":{}}}` | Invoca una herramienta registrada con los argumentos de su esquema. | Token de sesión; ver [Herramientas](#herramientas-y-autorización). |
| `list_tasks` | `{"id":1,"req":{"type":"list_tasks"}}` | Tareas, de la más reciente a la más antigua. Filtros opcionales por estado y por bot asignado. | — |
| `get_task` | `{"id":1,"req":{"type":"get_task","id":"018f0000-0000-7000-8000-000000000001"}}` | Campos del ejemplo: `id`. | — |
| `bot_timeline` | `{"id":1,"req":{"type":"bot_timeline","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Línea de tiempo de un bot (ver `timeline`): las últimas `limit` entradas (`DEFAULT_TIMELINE_LIMIT` por defecto, como mucho `MAX_TIMELINE_LIMIT`) anteriores a `before` (un `id` de entrada), en orden cronológico. Responde `Reply::Timeline`. | — |
| `task_timeline` | `{"id":1,"req":{"type":"task_timeline","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Línea de tiempo de una tarea: lo que hicieron los bots mientras era su tarea activa y sus cambios. Mismas reglas que `Request::BotTimeline`. | — |
| `list_dispatches` | `{"id":1,"req":{"type":"list_dispatches","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Intentos (despacho supervisado, #310) de una tarea, del primero al último. Responde `Reply::Dispatches`. | — |
| `list_questions` | `{"id":1,"req":{"type":"list_questions"}}` | Preguntas de los bots a la persona: las pendientes (o todas con `all`), de la más antigua a la más nueva. | — |
| `get_approval_stats` | `{"id":1,"req":{"type":"get_approval_stats"}}` | Recuento de aprobaciones por audiencia y resultado, de hace seis días a hoy. | — |
| `answer_question` | `{"id":1,"req":{"type":"answer_question","answer":"Sí","id":"018f0000-0000-7000-8000-000000000007"}}` | Contesta una pregunta humana pendiente; una concesión opcional se valida aparte. | `approvals` para concesiones. |
| `get_task_grant_offer` | `{"id":1,"req":{"type":"get_task_grant_offer","id":"018f0000-0000-7000-8000-000000000007"}}` | Consulta si la pregunta pendiente admite una concesión para la tarea verificada → `Reply::TaskGrantOffer`. | `approvals` |
| `answer_question_for_task` | `{"id":1,"req":{"type":"answer_question_for_task","answer":"Sí","id":"018f0000-0000-7000-8000-000000000007"}}` | Responde y concede para la tarea verificada, o falla sin responder. El cliente no elige la tarea ni el alcance → `Reply::Question`. | `approvals` |
| `answer_questions` | `{"id":1,"req":{"type":"answer_questions","answer":"Sí","ids":[]}}` | Responde con la misma respuesta varias aprobaciones pendientes iguales (misma acción y alcance; «Aprobar las N» / «Denegar las N», #345), sin concesiones. Para aprobar, todas las pendientes tienen que admitirlo (`explain.groupable`). Por defecto mantiene el contrato estricto y falla si falta una pregunta o ya se respondió; con `skip_stale: true` omite las inexistentes, respondidas o caducadas y continúa con las demás. → `Reply::Questions` contiene las aplicadas; la app señala las omitidas. Denegar en grupo vale siempre. Hasta `MAX_BULK_ANSWERS`. En las tarjetas, la app agrupa solo con el mismo bot, acción, alcance y `explain.turn_id`; sin ese campo, no las agrupa. | — |
| `answer_form` | `{"id":1,"req":{"type":"answer_form","id":"018f0000-0000-7000-8000-000000000001"}}` | Responde a una pregunta con formulario (#380) campo a campo. Lo que no se manda vale su valor por defecto, así que un formulario con valores por defecto se responde en un paso (con `values` vacío, todos los por defecto). El daemon comprueba los valores, los guarda en `form.values` y responde la pregunta con su versión en texto («etiqueta: valor» por línea), que es lo que lee el bot. → `Reply::Question`. Una pregunta con formulario también se puede responder con `Request::AnswerQuestion` y texto libre (lo que hacen los clientes que no conocen `form`). | — |
| `provide_secret` | `{"id":1,"req":{"type":"provide_secret","question_id":"018f0000-0000-7000-8000-000000000007","value":"ejemplo"}}` | Da el valor de una petición de secreto pendiente (`secret_request`, #340): el daemon lo guarda en el llavero, en el espacio del bot que lo pidió, y responde la pregunta con «guardado como `$NOMBRE`» (nunca con el valor). → `Reply::Question`; emite `question_answered` y `bot_secrets_changed`. | — |
| `vault_list` | `{"id":1,"req":{"type":"vault_list"}}` | Lista la bóveda sin valores. | — |
| `vault_save` | `{"id":1,"req":{"type":"vault_save","command":{"program":"ejemplo"},"password":"solo-ejemplo-no-valido","site":"ejemplo","username":"ejemplo"}}` | Guarda o rota una credencial y fija su destino de confianza. | — |
| `vault_remove` | `{"id":1,"req":{"type":"vault_remove","site":"ejemplo"}}` | Borra una credencial y todas sus concesiones. | — |
| `vault_grant` | `{"id":1,"req":{"type":"vault_grant","allow":true,"bot_id":"018f0000-0000-7000-8000-000000000002","site":"ejemplo"}}` | Concede o revoca el uso automático para este sitio y bot. | — |
| `list_bot_secrets` | `{"id":1,"req":{"type":"list_bot_secrets","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Secretos guardados de un bot (nombre, para qué y fechas; nunca el valor) → `Reply::BotSecrets`. | — |
| `revoke_bot_secret` | `{"id":1,"req":{"type":"revoke_bot_secret","bot_id":"018f0000-0000-7000-8000-000000000002","name":"Ejemplo"}}` | Revoca un secreto de un bot: lo borra del llavero y deja de dárselo a su motor. → `Reply::BotSecrets` con los que quedan; emite `bot_secrets_changed`. | — |
| `list_grants` | `{"id":1,"req":{"type":"list_grants"}}` | Concesiones de sesión y de tarea vigentes → `Reply::Grants`. Solo las de tarea llevan `task_id`. | `approvals` |
| `revoke_grant` | `{"id":1,"req":{"type":"revoke_grant","id":"018f0000-0000-7000-8000-000000000001"}}` | Revoca una concesión → `Reply::Grants` con las que quedan. | `approvals` |
| `cancel_turn` | `{"id":1,"req":{"type":"cancel_turn"}}` | Cancela turnos: con `turn_id`, ese turno (el id es el de su respuesta, `reply_id`); con `bot_id`, el turno en curso del bot y los que tenga en cola. Hace falta uno de los dos. Responde `Reply::TurnsCancelled` cuando los procesos del motor ya han muerto. | `cancel` |
| `stop` | `{"id":1,"req":{"type":"stop"}}` | Para (#358): con `bot_id`, el turno en curso de ese bot; con `all`, los de todos. En cascada se paran también los turnos que esos turnos pusieron en marcha (`bot_send`, encargos de tareas) y se descarta lo que encargaron y aún esperaba en cola; los mensajes de la persona en cola se quedan. Las tareas que se movían quedan `stopped` (se retoman con `Request::ResumeTask`) y se cierran sus peticiones de permiso. Hace falta uno de los dos. Responde `Reply::Stopped` cuando los procesos del motor ya han muerto. | — |
| `resume_scheduler` | `{"id":1,"req":{"type":"resume_scheduler"}}` | Reanuda las rutinas y las rondas que dejó en pausa «parar todo» (#358). Lo que tocaba mientras tanto no se recupera. → `Reply::SchedulerResumed`. | — |
| `resume_task` | `{"id":1,"req":{"type":"resume_task","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Retoma una tarea parada (#358) o una fallida con PR abierto y worktree (#476). Conserva la rama y avisa al bot con turno. → `Reply::Task`. | — |
| `check_task_resume` | `{"id":1,"req":{"type":"check_task_resume","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Comprueba si una tarea fallida se puede retomar, sin cambiarla ni dar turno. → `Reply::Task` si se puede, o `Reply::Error` con el motivo. | — |
| `retry_turn` | `{"id":1,"req":{"type":"retry_turn","message_id":"018f0000-0000-7000-8000-000000000005"}}` | Reintenta un turno que terminó sin respuesta (#360). `message_id` es el del aviso que dejó el daemon en el canal (un mensaje de sistema con `in_reply_to`, que es también el id del turno fallido): el mismo bot vuelve a responder al mismo mensaje en un turno nuevo. → `Reply::TurnRetried`. | — |
| `side_question` | `{"id":1,"req":{"type":"side_question","bot_id":"018f0000-0000-7000-8000-000000000002","question":"¿Continuamos?"}}` | Pregunta lateral a un bot (#362): se contesta en un turno aparte, sin herramientas de omaBOT, con su conversación y su actividad recientes como contexto. Ni la pregunta ni la respuesta entran en su canal ni en la sesión de su motor, y no corta el turno en curso. Responde al momento con `Reply::SideQuestionStarted`; la respuesta llega después con `Event::SideAnswer` y el mismo `id`. | — |
| `new_conversation` | `{"id":1,"req":{"type":"new_conversation","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Nueva conversación con un bot (#378): olvida la sesión del motor del bot en ese canal (sin `channel_id`, su canal: el directo o `#general` si es el principal) y deja un aviso del daemon que hace de separador (`NEW_CONVERSATION_MARK`). El historial sigue visible; la memoria, los ficheros, las rutinas y la configuración no cambian. No lanza ningún turno. → `Reply::ConversationReset`; emite `message_created`. | — |
| `get_compaction_threshold` | `{"id":1,"req":{"type":"get_compaction_threshold","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Consulta el umbral automático de un bot (porcentaje; 0 lo desactiva). | — |
| `set_compaction_threshold` | `{"id":1,"req":{"type":"set_compaction_threshold","bot_id":"018f0000-0000-7000-8000-000000000002","percent":1}}` | Ajusta el umbral automático de un bot. | — |
| `compact_context` | `{"id":1,"req":{"type":"compact_context","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Compacta ahora la conversación del bot (sin canal, el directo). | — |
| `undo_compaction` | `{"id":1,"req":{"type":"undo_compaction","bot_id":"018f0000-0000-7000-8000-000000000002","message_id":"018f0000-0000-7000-8000-000000000005"}}` | Deshace la compactación indicada, si aún no se ha abierto su sesión nueva. | — |
| `list_queue` | `{"id":1,"req":{"type":"list_queue"}}` | Cola de mensajes de un bot (#357), en el orden en que se atenderán; sin `bot_id`, la de todos → `Reply::Queue`. | — |
| `edit_queued` | `{"id":1,"req":{"type":"edit_queued","id":"018f0000-0000-7000-8000-000000000001","text":"Hola, revisa el ejemplo."}}` | Cambia el texto de un mensaje de la persona que sigue en cola → `Reply::Queue` con la cola de su bot. | — |
| `remove_queued` | `{"id":1,"req":{"type":"remove_queued","id":"018f0000-0000-7000-8000-000000000001"}}` | Quita un elemento de la cola: un mensaje de la persona se descarta; un turno de otro origen se cancela sin llegar a empezar → `Reply::Queue` con la cola de su bot. | — |
| `send_queued_now` | `{"id":1,"req":{"type":"send_queued_now","id":"018f0000-0000-7000-8000-000000000001"}}` | Adelanta un mensaje de la persona que sigue en cola: pasa a ser el primero y se para el turno en curso de su bot → `Reply::Queue` con la cola de su bot. | `send_queued_now` |
| `clear_queue` | `{"id":1,"req":{"type":"clear_queue","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Vacía la cola de un bot (no toca su turno en curso) → `Reply::Queue` (vacía). | — |
| `list_worktrees` | `{"id":1,"req":{"type":"list_worktrees"}}` | Worktrees de las tareas en `<datos>/worktrees` (ver `worktrees`) → `Reply::Worktrees`. | — |
| `prune_worktrees` | `{"id":1,"req":{"type":"prune_worktrees"}}` | Limpia los worktrees según la política (`OMABOT_WORKTREE_KEEP_DAYS`, `OMABOT_WORKTREE_FAILED_DAYS`); `keep_days` y `failed_days` la cambian solo para esta llamada. Por defecto es un simulacro (`dry_run: true`): solo dice qué haría. Nunca borra un worktree de una tarea activa ni pierde cambios: los sin confirmar se archivan como parche y las ramas con commits propios se conservan. → `Reply::WorktreesPruned`. | — |
| `disk_status` | `{"id":1,"req":{"type":"disk_status"}}` | Espacio libre de los discos de omaBOT (ver `system`); con `breakdown`, también lo que más ocupa (siempre que haya poco disco). → `Reply::Disk`. | — |
| `set_disk_thresholds` | `{"id":1,"req":{"type":"set_disk_thresholds"}}` | Cambia el umbral del aviso de poco disco (lo que falte se queda como está). → `Reply::Disk`. | — |
| `set_check_settings` | `{"id":1,"req":{"type":"set_check_settings","settings":{}}}` | Ajustes de compilación de la persona en el socket local, no una herramienta de bots. Solo disponible si `Status` anuncia `check_settings`. | — |
| `free_space` | `{"id":1,"req":{"type":"free_space"}}` | «Liberar espacio» (#388). Por defecto, simulacro: dice qué borraría. Para borrar, `dry_run: false` con las rutas que la persona ha confirmado en `paths` (se borran solo esas, y solo si siguen cumpliendo las condiciones). Nunca toca un worktree con cambios sin confirmar o commits sin empujar, ni de una tarea abierta; `include_targets` añade los `target/` de los worktrees que nadie está usando. → `Reply::SpaceFreed`. | — |
| `list_processes` | `{"id":1,"req":{"type":"list_processes"}}` | Procesos vivos que lanzó omaBOT por los bots (#389). → `Reply::Processes`. | — |
| `stop_processes` | `{"id":1,"req":{"type":"stop_processes"}}` | Para procesos de `Request::ListProcesses`: los `pids` indicados, los de `bot_id` o, con `leftovers`, los que ya no son de nada en marcha. Solo se toca lo que lanzó este daemon (se vuelve a comprobar cada proceso antes de mandarle la señal): SIGTERM y, si sigue vivo tras una gracia, SIGKILL. → `Reply::ProcessesStopped`. | — |
| `list_routines` | `{"id":1,"req":{"type":"list_routines"}}` | Rutinas (#145): todas o, con `bot_id`, las de ese bot. → `Reply::Routines`. | — |
| `create_routine` | `{"id":1,"req":{"type":"create_routine","routine":{"bot_id":"018f0000-0000-7000-8000-000000000002","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"}}}}` | Crea una rutina (la persona). → `Reply::Routine` y emite `routine_changed`. | — |
| `update_routine` | `{"id":1,"req":{"type":"update_routine","id":"018f0000-0000-7000-8000-000000000001","routine":{"bot_id":"018f0000-0000-7000-8000-000000000002","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"}}}}` | Sustituye la definición de una rutina (también para activarla o desactivarla). → `Reply::Routine` y emite `routine_changed`. Con `expected_updated_at_ms` (si se anuncia `routine_expected_version`), `conflict` sin hacer nada si la rutina ya no está en la versión que leyó el cliente. | — |
| `set_routine_enabled` | `{"id":1,"req":{"type":"set_routine_enabled","enabled":true,"id":"018f0000-0000-7000-8000-000000000001"}}` | Activa o desactiva la definición vigente de una rutina sin sustituirla. → `Reply::Routine`. | `set_routine_enabled` |
| `delete_routine` | `{"id":1,"req":{"type":"delete_routine","id":"018f0000-0000-7000-8000-000000000001"}}` | Borra una rutina y su historial. → `Reply::RoutineDeleted` y emite `routine_deleted`. Admite `expected_updated_at_ms`, como `update_routine`. | — |
| `run_routine_now` | `{"id":1,"req":{"type":"run_routine_now","id":"018f0000-0000-7000-8000-000000000001"}}` | La dispara ya, sin precomprobación. → `Reply::RoutineRun` con la ejecución en marcha; si la anterior sigue en marcha, `conflict`. Admite `expected_updated_at_ms`, como `update_routine`; el turno usa la definición comprobada. | — |
| `list_routine_runs` | `{"id":1,"req":{"type":"list_routine_runs","id":"018f0000-0000-7000-8000-000000000001"}}` | Historial de ejecuciones de una rutina, de la más nueva a la más antigua. → `Reply::RoutineRuns`. | — |
| `list_routine_proposals` | `{"id":1,"req":{"type":"list_routine_proposals"}}` | Rutinas que proponen los bots (`routine_propose`): las pendientes o, con `all`, todas. → `Reply::RoutineProposals`. | — |
| `accept_routine_proposal` | `{"id":1,"req":{"type":"accept_routine_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Acepta una propuesta: crea la rutina. → `Reply::RoutineProposalAccepted`. | — |
| `reject_routine_proposal` | `{"id":1,"req":{"type":"reject_routine_proposal","id":"018f0000-0000-7000-8000-000000000001"}}` | Rechaza una propuesta. → `Reply::RoutineProposal`. | — |
| `get_round` | `{"id":1,"req":{"type":"get_round","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Rondas de un bot (#219): configuración (la de fábrica si nadie la ha cambiado), `RONDA.md` y la última. → `Reply::Round`. | — |
| `set_round` | `{"id":1,"req":{"type":"set_round","bot_id":"018f0000-0000-7000-8000-000000000002","config":{"active_from":"ejemplo","active_to":"ejemplo","enabled":true,"interval_min":1}}}` | Cambia la configuración de las rondas de un bot y, con `watch`, su `RONDA.md` (`""` lo vacía). → `Reply::Round` y emite `round_changed`. | — |
| `run_round` | `{"id":1,"req":{"type":"run_round","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Lanza ya una ronda del bot (la persona), aunque esté fuera de horas o no haya señales nuevas: siempre hay turno, de solo lectura. → `Reply::RoundStarted`; `conflict` si el bot está ocupado y `bad_request` si su motor no admite turnos de solo lectura. | — |
| `list_suggestions` | `{"id":1,"req":{"type":"list_suggestions"}}` | Sugerencias de los bots (`suggestion_propose`): las pendientes o, con `all`, todas. → `Reply::Suggestions`. | — |
| `accept_suggestion` | `{"id":1,"req":{"type":"accept_suggestion","id":"018f0000-0000-7000-8000-000000000001"}}` | La persona acepta una sugerencia: el daemon hace lo que dice (crea la tarea, avisa al bot…). → `Reply::Suggestion` y emite `suggestion_changed`. | — |
| `reject_suggestion` | `{"id":1,"req":{"type":"reject_suggestion","id":"018f0000-0000-7000-8000-000000000001"}}` | La persona la descarta: no se vuelve a ofrecer en `SUGGESTION_REJECT_COOLDOWN_DAYS` días. → `Reply::Suggestion`. | — |
| `list_drafts` | `{"id":1,"req":{"type":"list_drafts"}}` | Borradores de lo que un bot enviaría en nombre de la persona (#346): los abiertos (pendientes o fallidos) o, con `all`, todos. → `Reply::Drafts`. | — |
| `send_draft` | `{"id":1,"req":{"type":"send_draft","body":"ejemplo","id":"018f0000-0000-7000-8000-000000000001"}}` | La persona envía un borrador con el título y el texto que ha revisado (editados o no): se publica exactamente eso. → `Reply::Draft` y emite `draft_changed`. `conflict` si ya no está abierto. | — |
| `discard_draft` | `{"id":1,"req":{"type":"discard_draft","id":"018f0000-0000-7000-8000-000000000001"}}` | La persona descarta un borrador: no se envía nada. → `Reply::Draft`. | — |
| `learn_skill` | `{"id":1,"req":{"type":"learn_skill","source":{"kind":"task","task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Redacta una skill a partir de trabajo terminado (#202). Solo crea una tarjeta pendiente. → `Reply::Suggestion`. | — |
| `list_skills` | `{"id":1,"req":{"type":"list_skills"}}` | Skills de la biblioteca (#190), por nombre: las de `<datos>/skills` y las de las carpetas de solo lectura (`~/.agents/skills`…). Con `bot_id`, marca las activas en ese bot (`active`). → `Reply::Skills`. | — |
| `get_skill` | `{"id":1,"req":{"type":"get_skill","name":"Ejemplo"}}` | Una skill con el cuerpo de su `SKILL.md`. → `Reply::Skill`; `not_found` si no existe. | — |
| `create_skill` | `{"id":1,"req":{"type":"create_skill","body":"ejemplo","description":"ejemplo","name":"Ejemplo"}}` | Crea una skill en la biblioteca (o la sustituye, con `overwrite`). → `Reply::Skill` y emite `skills_changed`; `conflict` si ya existe y no se pide sustituirla. | — |
| `import_skill` | `{"id":1,"req":{"type":"import_skill","path":"docs/ejemplo.md"}}` | Copia a la biblioteca una carpeta con `SKILL.md` de la máquina del daemon (una skill de Hermes, de `~/.claude/skills`…), con sus ficheros de apoyo y sin permisos de ejecución. `name` la renombra. → `Reply::Skill` y emite `skills_changed`. | — |
| `delete_skill` | `{"id":1,"req":{"type":"delete_skill","name":"Ejemplo"}}` | Borra una skill de la biblioteca (las de solo lectura, no) y la desactiva en todos los bots. → `Reply::Done` y emite `skills_changed`. | — |
| `set_bot_skills` | `{"id":1,"req":{"type":"set_bot_skills","bot_id":"018f0000-0000-7000-8000-000000000002","skills":[]}}` | Skills activas de un bot (la lista entera, sustituye a la anterior). → `Reply::Skills` con la biblioteca y sus activas marcadas; emite `skills_changed`. | — |
| `get_brief` | `{"id":1,"req":{"type":"get_brief"}}` | Parte diario (#356): el último publicado y la configuración. → `Reply::Brief`. | — |
| `list_briefs` | `{"id":1,"req":{"type":"list_briefs"}}` | Partes publicados, del más nuevo al más antiguo (`limit`, por defecto `DEFAULT_BRIEF_LIST`). → `Reply::Briefs`. | — |
| `set_brief_config` | `{"id":1,"req":{"type":"set_brief_config","config":{"at":"ejemplo","enabled":true}}}` | Cambia la configuración del parte (hora, zona, encendido, comentario). → `Reply::Brief`. | — |
| `run_brief` | `{"id":1,"req":{"type":"run_brief"}}` | El parte ya: si hoy aún no hay, lo publica; si lo hay, lo pone al día en su sitio sin esperar. Nunca lanza turnos salvo el comentario, si está encendido y el parte es nuevo. → `Reply::Brief`; `conflict` si no hay bot principal con canal. | — |
| `usage` | `{"id":1,"req":{"type":"usage"}}` | Uso de los motores (#38): tokens, coste informado y duración de los turnos en la ventana `range` (hoy por defecto; ventanas de calendario en la hora local), agrupado por `group_by` (motor por defecto). Trae también los límites de la persona y los motores que esperan al reinicio de su límite de uso. → `Reply::Usage`. | — |
| `last_usage` | `{"id":1,"req":{"type":"last_usage","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Último uso apuntado de un bot (en `channel_id`, si se indica): para el medidor de contexto del chat. → `Reply::LastUsage`. | — |
| `set_usage_budgets` | `{"id":1,"req":{"type":"set_usage_budgets","budgets":[]}}` | Sustituye los límites de uso de la persona (la lista entera; vacía, sin límites). Como mucho `MAX_USAGE_BUDGETS`. → `Reply::UsageBudgets`; `bad_request` si alguno no vale. | — |
| `session_handoff` | `{"id":1,"req":{"type":"session_handoff","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Pasa la sesión del motor de un bot a la terminal (#313): solo la persona (no es una herramienta de los bots). `channel` (nombre o id) es el canal de la sesión; sin él, el canal directo del bot. Los turnos nuevos del bot en ese canal esperan en cola hasta `Request::SessionReturn` o hasta que caduque (`minutes`, por defecto `DEFAULT_HANDOFF_MINUTES`, como mucho `MAX_HANDOFF_MINUTES`). → `Reply::SessionHandoff`; `conflict` si el bot está en un turno o la sesión ya está en la terminal; `bad_request` si su motor no lo admite. | — |
| `task_session_handoff` | `{"id":1,"req":{"type":"task_session_handoff","bot_id":"018f0000-0000-7000-8000-000000000002","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Como `session_handoff`, pero solo si la tarea sigue siendo el worktree activo del bot. | — |
| `session_return` | `{"id":1,"req":{"type":"session_return","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Devuelve a omaBOT la sesión pasada a la terminal: deja constancia en el canal y en la línea de tiempo y atiende lo que esperaba. → `Reply::SessionReturned`; `not_found` si no estaba en la terminal (o ya caducó). | — |
| `list_checkpoints` | `{"id":1,"req":{"type":"list_checkpoints","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Lista los puntos disponibles de una tarea. | — |
| `preview_checkpoint` | `{"id":1,"req":{"type":"preview_checkpoint","checkpoint_id":"018f0000-0000-7000-8000-000000000001","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Muestra el diff de deshacer, sin escribir en el worktree. | — |
| `restore_checkpoint` | `{"id":1,"req":{"type":"restore_checkpoint","checkpoint_id":"018f0000-0000-7000-8000-000000000001","task_id":"018f0000-0000-7000-8000-000000000006","token":"solo-ejemplo-no-valido"}}` | Restaura únicamente si la vista previa sigue vigente. | — |
| `task_diff` | `{"id":1,"req":{"type":"task_diff","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Diff del worktree de una tarea contra su base (#311): lo confirmado y lo que no, por ficheros y trozos, con tope de tamaño. → `Reply::TaskDiff`. | — |
| `task_worktree_files` | `{"id":1,"req":{"type":"task_worktree_files","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Enumera las rutas Git presentes del árbol de una tarea, sin leer su contenido. | — |
| `add_diff_note` | `{"id":1,"req":{"type":"add_diff_note","body":"ejemplo","line":1,"path":"docs/ejemplo.md","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Nota sobre una línea del diff de la tarea (la persona). → `Reply::DiffNote` y emite `diff_notes_changed`. | — |
| `list_diff_notes` | `{"id":1,"req":{"type":"list_diff_notes","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Notas de una tarea, de la más antigua a la más nueva, con las desfasadas marcadas. → `Reply::DiffNotes`. | — |
| `delete_diff_note` | `{"id":1,"req":{"type":"delete_diff_note","id":"018f0000-0000-7000-8000-000000000001"}}` | Borra una nota. → `Reply::DiffNoteDeleted` y emite `diff_notes_changed`. | — |
| `send_diff_notes` | `{"id":1,"req":{"type":"send_diff_notes","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Manda las notas pendientes de la tarea (y `extra`, un comentario general) al bot programador de la tarea en un solo aviso que le lanza un turno, y las marca como enviadas. → `Reply::DiffNotesSent` y emite `diff_notes_changed`. | — |
| `attention` | `{"id":1,"req":{"type":"attention"}}` | Bandeja «Te necesita» (#83): lo pendiente de la persona en todos los bots y canales, ordenado, y los no leídos de cada canal. Responde `Reply::Attention`. | — |
| `dismiss_attention` | `{"id":1,"req":{"type":"dismiss_attention","key":"ejemplo"}}` | Descarta un aviso informativo visible por su clave; un PR listo solo se descarta individualmente. Preguntas y aprobaciones no son descartables. Exige presentación con `hello`, excluye al puente MCP por su identificación y verifica el proceso del par. Solo tolera el fallo específico de ejecutable escribible (#532), sin omitir las demás comprobaciones. El descarte se guarda en el daemon y responde `Reply::Attention` actualizado. | — |
| `clear_attention` | `{"id":1,"req":{"type":"clear_attention"}}` | Descarta de una vez los avisos informativos visibles, excepto PR listos, y devuelve sus claves como `attention_cleared` para deshacer. Conserva preguntas, aprobaciones y decisiones. Usa las mismas comprobaciones de cliente que `dismiss_attention` y guarda las claves en el daemon. | — |
| `restore_attention` | `{"id":1,"req":{"type":"restore_attention","keys":["ejemplo"]}}` | Quita las marcas de descarte de las claves indicadas y responde `Reply::Attention` actualizado. Solo restaura claves marcadas y usa las mismas comprobaciones de cliente que `dismiss_attention`. | — |
| `mark_read` | `{"id":1,"req":{"type":"mark_read","channel":"#general"}}` | Marca como leído un canal (`channel`: nombre o UUID) hasta `message_id` o, sin él, hasta su último mensaje. La marca es común a todos los clientes y nunca retrocede. Responde `Reply::Unread`; si cambia la bandeja, se emite `attention_changed`. | — |
| `react` | `{"id":1,"req":{"type":"react","emoji":"ejemplo","target_id":"018f0000-0000-7000-8000-000000000001"}}` | Reacciona con un emoji (#379) a un mensaje o a la tarjeta de una pregunta (`target_id`), o quita la reacción con `remove`. Sobre una pregunta de sí o no, 👍/👎 la responden (`reaction_answer`); sobre una aprobación o un secreto, nunca. Responde `Reply::Reactions` (y `question` si la ha respondido) y emite `reactions_changed`. | — |
| `list_reactions` | `{"id":1,"req":{"type":"list_reactions","channel":"#general"}}` | Reacciones de un canal (`channel`: nombre o UUID), de la más antigua a la más nueva. → `Reply::Reactions`. | — |
| `snooze_channel` | `{"id":1,"req":{"type":"snooze_channel","channel":"#general"}}` | Pospone un chat (#381) hasta `until_ms` o, sin hora, hasta que algo suyo llegue a la bandeja; con `archive`, lo archiva (vuelve solo por la bandeja). La marca es común a todos los clientes. → `Reply::Snoozes`; emite `attention_changed`. | — |
| `wake_channel` | `{"id":1,"req":{"type":"wake_channel","channel":"#general"}}` | Devuelve un chat pospuesto o archivado a la lista. → `Reply::Snoozes`. | — |
| `merge_readiness` | `{"id":1,"req":{"type":"merge_readiness","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Cómo está el PR de una tarea para fusionarlo (#82): cabecera, CI, conflictos, cambios pedidos, la solicitud de merge con el resumen del Coordinador y las aprobaciones. Lee la forja. → `Reply::MergeReadiness`. | — |
| `approve_merge` | `{"id":1,"req":{"type":"approve_merge","head_sha":"0123456789abcdef0123456789abcdef01234567","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Solicita aprobar la fusión del PR de una tarea en la cabecera `head_sha` (#68). Exige un cliente presentado con `hello` y excluye al puente MCP por su identificación. Ese filtro no acredita que el cliente sea una persona (ADR 0007). El daemon vuelve a comprobar la cabecera y la CI antes de fusionar. Si la cabecera ha cambiado, devuelve `conflict`. → `Reply::MergeApproved` y emite `merge_changed`. | Presentación con `hello`, excluido MCP. |
| `openai_api_status` | `{"id":1,"req":{"type":"openai_api_status"}}` | Estado de las pasarelas de chat (#137): conexión, chats emparejados y rechazos. → `Reply::Gateways`. | — |
| `openai_api_configure` | `{"id":1,"req":{"type":"openai_api_configure","enabled":true}}` | Campos del ejemplo: `enabled`. | — |
| `openai_api_token` | `{"id":1,"req":{"type":"openai_api_token"}}` | Revelación explícita, solo por el socket administrativo. | — |
| `forge_webhook_status` | `{"id":1,"req":{"type":"forge_webhook_status"}}` | Sin argumentos. | — |
| `forge_webhook_enable` | `{"id":1,"req":{"type":"forge_webhook_enable","plugin":"ejemplo","repos":[],"secret":"ejemplo"}}` | Campos del ejemplo: `plugin`, `repos`, `secret`. | — |
| `forge_webhook_disable` | `{"id":1,"req":{"type":"forge_webhook_disable"}}` | Sin argumentos. | — |
| `gateway_status` | `{"id":1,"req":{"type":"gateway_status"}}` | Sin argumentos. | — |
| `gateway_configure` | `{"id":1,"req":{"type":"gateway_configure","gateway":"telegram"}}` | Configura una pasarela. `token` (opcional) va al llavero y el daemon lo comprueba con el servicio; `enabled` la enciende o la apaga; `dm_only` admite o no los grupos. Lo que no viene no cambia. → `Reply::Gateway`; emite `gateway_changed`. | — |
| `gateway_pair` | `{"id":1,"req":{"type":"gateway_pair","gateway":"telegram"}}` | Código de emparejamiento nuevo (sustituye al anterior): la persona lo manda desde el chat que quiere emparejar. Vale una hora y cinco intentos fallidos lo invalidan. → `Reply::GatewayPairing`. | — |
| `gateway_unpair` | `{"id":1,"req":{"type":"gateway_unpair","chat_id":"ejemplo","gateway":"telegram"}}` | Quita un chat emparejado: deja de atenderse. → `Reply::Gateway`. | — |
| `gateway_update_chat` | `{"id":1,"req":{"type":"gateway_update_chat","chat_id":"ejemplo","gateway":"telegram"}}` | Cambia un chat emparejado: si recibe el parte diario. → `Reply::Gateway`. | — |
| `gateway_remove` | `{"id":1,"req":{"type":"gateway_remove","gateway":"telegram"}}` | Quita la pasarela: borra el token del llavero y los chats emparejados, y la apaga. → `Reply::Gateway`. | — |

## Respuestas

| Variante | Ejemplo JSON | Significado |
| --- | --- | --- |
| `receipts` | `{"kind":"reply","id":1,"reply":{"type":"receipts","head":{"hash":"ejemplo","seq":1},"receipts":[]}}` | Campos del ejemplo: `head`, `receipts`. |
| `receipts_verified` | `{"kind":"reply","id":1,"reply":{"type":"receipts_verified","verification":{"checked":1,"head":{"hash":"ejemplo","seq":1}}}}` | Campos del ejemplo: `verification`. |
| `task_goal` | `{"kind":"reply","id":1,"reply":{"type":"task_goal"}}` | Sin campos adicionales. |
| `run_event` | `{"kind":"reply","id":1,"reply":{"type":"run_event","event":{"message":{"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","text":"Hola, revisa el ejemplo."},"type":"message_created"}}}` | Campos del ejemplo: `event`. |
| `run_finished` | `{"kind":"reply","id":1,"reply":{"type":"run_finished","outcome":{"cancelled":1,"failed":1,"failed_checks":1,"incomplete_dispatches":1,"succeeded":1}}}` | Campos del ejemplo: `outcome`. |
| `team_plan` | `{"kind":"reply","id":1,"reply":{"type":"team_plan","applied":true,"changes":[],"grants":[]}}` | Campos del ejemplo: `applied`, `changes`, `grants`. |
| `bot_library` | `{"kind":"reply","id":1,"reply":{"type":"bot_library","library":{"files":[],"limited":true,"links":[]}}}` | Campos del ejemplo: `library`. |
| `bot_library_file_data` | `{"kind":"reply","id":1,"reply":{"type":"bot_library_file_data","data":"SG9sYQ==","eof":true,"name":"Ejemplo","revision":"ejemplo","size":1}}` | Campos del ejemplo: `data`, `eof`, `name`, `revision`, `size`. |
| `office_report_docx_saved` | `{"kind":"reply","id":1,"reply":{"type":"office_report_docx_saved","file":{"source":"workspace","path":"informe-revision-2.docx"},"name":"informe-revision-2.docx","size":1234,"warnings":[]}}` | DOCX guardado como nueva entrada de la Biblioteca, con nombre, tamaño, referencia de lectura y avisos. |
| `office_report_pdf_saved` | `{"kind":"reply","id":1,"reply":{"type":"office_report_pdf_saved","file":{"source":"workspace","path":"informe-revision-2.pdf"},"name":"informe-revision-2.pdf","size":1234,"warnings":[]}}` | PDF guardado como nueva entrada de la Biblioteca, con nombre, tamaño, referencia de lectura y avisos. |
| `csv_xlsx_saved` | `{"kind":"reply","id":1,"reply":{"type":"csv_xlsx_saved","file":{"source":"workspace","path":"datos-de-campana-exportacion.xlsx"},"name":"datos-de-campana-exportacion.xlsx","size":1234}}` | XLSX guardado como nueva entrada de la Biblioteca, con nombre, tamaño y referencia de lectura. |
| `pptx_saved` | `{"kind":"reply","id":1,"reply":{"type":"pptx_saved","file":{"source":"workspace","path":"resultados-presentacion.pptx"},"name":"resultados-presentacion.pptx","size":1234}}` | PPTX guardado como nueva entrada de la Biblioteca, con nombre, tamaño y referencia de lectura. |
| `hello` | `{"kind":"reply","id":1,"reply":{"type":"hello","daemon_version":"ejemplo","protocol_version":1,"min_supported":1,"capabilities":["cancel","events_after"]}}` | Negocia la versión. Enviar antes de las demás peticiones. |
| `status` | `{"kind":"reply","id":1,"reply":{"type":"status","bots":1,"channels":1,"daemon_version":"ejemplo","default_engine":"fake","protocol_version":1,"uptime_ms":1}}` | Lee la instantánea básica del daemon: versión, motor y recuentos. |
| `check_settings` | `{"kind":"reply","id":1,"reply":{"type":"check_settings","settings":{"cpu_avg10":1,"environment":[],"jobs":1,"limits":{"jobs":1,"min_mem_mb":1,"parallel":1},"linux":true,"low_priority":true,"memory_avg10":1,"min_mem_mb":1,"parallel":1,"pressure":true,"running_parallel":1}}}` | Campos del ejemplo: `settings`. |
| `doctor` | `{"kind":"reply","id":1,"reply":{"type":"doctor","report":{"checks":[],"ok":true,"schema_version":1}}}` | Campos del ejemplo: `report`. |
| `keyring` | `{"kind":"reply","id":1,"reply":{"type":"keyring","status":"ready","message":"Llavero disponible"}}` | Resultado de `check_keyring`. |
| `bug_report` | `{"kind":"reply","id":1,"reply":{"type":"bug_report","data":{"daemon_version":"ejemplo","default_engine":"fake","latest_schema_version":1,"log_source":"ejemplo","protocol_version":1,"schema_version":1}}}` | Campos del ejemplo: `data`. |
| `bots` | `{"kind":"reply","id":1,"reply":{"type":"bots","bots":[]}}` | Campos del ejemplo: `bots`. |
| `clients` | `{"kind":"reply","id":1,"reply":{"type":"clients","clients":[]}}` | Campos del ejemplo: `clients`. |
| `bot` | `{"kind":"reply","id":1,"reply":{"type":"bot","bot":{"created_at_ms":1,"engine":"fake","id":"018f0000-0000-7000-8000-000000000001","mascot_seed":1,"name":"Ejemplo"}}}` | Campos del ejemplo: `bot`. |
| `initial_team` | `{"kind":"reply","id":1,"reply":{"type":"initial_team","request_id":"018f0000-0000-7000-8000-000000000001","members":[{"template":"writer","bot_id":"018f0000-0000-7000-8000-000000000002","name":"Redactor","created":true}]}}` | Un resultado por miembro, en el orden de petición. `created` distingue altas y reutilizaciones. |
| `channels` | `{"kind":"reply","id":1,"reply":{"type":"channels","channels":[]}}` | Campos del ejemplo: `channels`. |
| `channel_pages` | `{"kind":"reply","id":1,"reply":{"type":"channel_pages","pages":[]}}` | Campos del ejemplo: `pages`. |
| `channel_page` | `{"kind":"reply","id":1,"reply":{"type":"channel_page","page":{"id":"018f0000-0000-7000-8000-000000000001","markdown":"ejemplo","title":"Revisar el ejemplo","version":1}}}` | Campos del ejemplo: `page`. |
| `channel` | `{"kind":"reply","id":1,"reply":{"type":"channel","channel":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","name":"Ejemplo"}}}` | Campos del ejemplo: `channel`. |
| `channel_info` | `{"kind":"reply","id":1,"reply":{"type":"channel_info","channel":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","name":"Ejemplo"},"instructions":{"content":"ejemplo","exists":true,"max_bytes":1,"name":"Ejemplo","path":"docs/ejemplo.md"}}}` | Un canal y su `CHANNEL.md`. |
| `template_export` | `{"kind":"reply","id":1,"reply":{"type":"template_export","document":"ejemplo","warnings":[]}}` | Catálogo de plantillas y sus grupos, en el orden de la galería. |
| `template_preview` | `{"kind":"reply","id":1,"reply":{"type":"template_preview","blocked":true,"document":{"bots":[],"version":1},"preview_id":"ejemplo","warnings":[]}}` | Campos del ejemplo: `blocked`, `document`, `preview_id`, `warnings`. |
| `template_imported` | `{"kind":"reply","id":1,"reply":{"type":"template_imported","bots":[],"warnings":[]}}` | Campos del ejemplo: `bots`, `warnings`. |
| `templates` | `{"kind":"reply","id":1,"reply":{"type":"templates","groups":[],"templates":[]}}` | Campos del ejemplo: `groups`, `templates`. |
| `message_accepted` | `{"kind":"reply","id":1,"reply":{"type":"message_accepted","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","message_id":"018f0000-0000-7000-8000-000000000005","reply_id":"018f0000-0000-7000-8000-000000000004"}}` | El daemon aceptó la entrada. `reply_id` identifica el turno de respuesta. Una aceptación `queued` no implica que la entrada ya esté en el historial del canal. |
| `subscribed` | `{"kind":"reply","id":1,"reply":{"type":"subscribed","last_seq":42}}` | Suscripción hecha. `last_seq` es el último `seq` del log en el momento de suscribirse: todo evento posterior llegará por esta conexión (los que había entre `after_seq` y `last_seq` se reenvían justo después de esta respuesta). Con `resync_required` no se reenvía nada: el hueco es demasiado grande o `after_seq` no es de este log. |
| `events` | `{"kind":"reply","id":1,"reply":{"type":"events","events":[],"last_seq":1}}` | Respuesta a `Request::EventsAfter`. `last_seq` es el último `seq` del log. |
| `messages` | `{"kind":"reply","id":1,"reply":{"type":"messages","channel_id":"018f0000-0000-7000-8000-000000000003","messages":[]}}` | Campos del ejemplo: `channel_id`, `messages`. |
| `last_bot_message` | `{"kind":"reply","id":1,"reply":{"type":"last_bot_message","text":"Ya están las pruebas."}}` | `text` es opcional y contiene el último mensaje con los datos sensibles redactados. Si no hay mensaje, puede ser `null` u omitirse. |
| `search_results` | `{"kind":"reply","id":1,"reply":{"type":"search_results","hits":[],"took_ms":1}}` | Resultados de `Request::Search`, del más relevante al menos, y lo que tardó. |
| `bot_states` | `{"kind":"reply","id":1,"reply":{"type":"bot_states","states":[]}}` | Lee los estados actuales de los bots. Útil al conectar o resincronizar. |
| `done` | `{"kind":"reply","id":1,"reply":{"type":"done"}}` | Petición atendida sin nada que devolver. |
| `bot_files` | `{"kind":"reply","id":1,"reply":{"type":"bot_files","bot_id":"018f0000-0000-7000-8000-000000000002","files":[]}}` | Ficheros de identidad de un bot, en el orden de `BOT_FILES`. |
| `bot_file` | `{"kind":"reply","id":1,"reply":{"type":"bot_file","bot_id":"018f0000-0000-7000-8000-000000000002","file":{"content":"ejemplo","exists":true,"max_bytes":1,"name":"Ejemplo","path":"docs/ejemplo.md"}}}` | Un fichero de identidad de un bot recién escrito. |
| `user_file` | `{"kind":"reply","id":1,"reply":{"type":"user_file","file":{"content":"ejemplo","exists":true,"max_bytes":1,"name":"Ejemplo","path":"docs/ejemplo.md"}}}` | `USER.md`. |
| `memory` | `{"kind":"reply","id":1,"reply":{"type":"memory","memory":{"bot_id":"018f0000-0000-7000-8000-000000000002","bytes":1,"entries":[],"in_prompt":1,"max_bytes":1,"path":"docs/ejemplo.md","prompt_limit_chars":1}}}` | La memoria de un bot tras leerla o cambiarla. |
| `profile_proposals` | `{"kind":"reply","id":1,"reply":{"type":"profile_proposals","proposals":[]}}` | Campos del ejemplo: `proposals`. |
| `profile_proposal` | `{"kind":"reply","id":1,"reply":{"type":"profile_proposal","proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending","text":"Hola, revisa el ejemplo."}}}` | Campos del ejemplo: `proposal`. |
| `profile_proposal_accepted` | `{"kind":"reply","id":1,"reply":{"type":"profile_proposal_accepted","file":{"content":"ejemplo","exists":true,"max_bytes":1,"name":"Ejemplo","path":"docs/ejemplo.md"},"proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending","text":"Hola, revisa el ejemplo."}}}` | Propuesta aceptada y `USER.md` tal como ha quedado. |
| `bot_proposals` | `{"kind":"reply","id":1,"reply":{"type":"bot_proposals","proposals":[]}}` | Campos del ejemplo: `proposals`. |
| `bot_proposal` | `{"kind":"reply","id":1,"reply":{"type":"bot_proposal","proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending"}}}` | Campos del ejemplo: `proposal`. |
| `bot_proposal_accepted` | `{"kind":"reply","id":1,"reply":{"type":"bot_proposal_accepted","bot":{"created_at_ms":1,"engine":"fake","id":"018f0000-0000-7000-8000-000000000001","mascot_seed":1,"name":"Ejemplo"},"proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending"}}}` | Propuesta aceptada y el bot tal como ha quedado. |
| `bot_versions` | `{"kind":"reply","id":1,"reply":{"type":"bot_versions","bot_id":"018f0000-0000-7000-8000-000000000002","versions":[]}}` | Campos del ejemplo: `bot_id`, `versions`. |
| `bot_reverted` | `{"kind":"reply","id":1,"reply":{"type":"bot_reverted","bot":{"created_at_ms":1,"engine":"fake","id":"018f0000-0000-7000-8000-000000000001","mascot_seed":1,"name":"Ejemplo"},"version":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"source":"initial","version":1}}}` | Bot devuelto a una versión anterior y la versión nueva que lo registra. |
| `permission_rules` | `{"kind":"reply","id":1,"reply":{"type":"permission_rules","bot_id":"018f0000-0000-7000-8000-000000000002","rules":[]}}` | Reglas de permisos de un bot y las que se le pasan a Claude Code en `--allowedTools` (las `allow` que se traducen 1:1). |
| `utility_models` | `{"kind":"reply","id":1,"reply":{"type":"utility_models","settings":{"models":[]}}}` | Elecciones guardadas y efectivas del motor auxiliar. |
| `utility_model_test` | `{"kind":"reply","id":1,"reply":{"type":"utility_model_test","elapsed_ms":1,"text":"Hola, revisa el ejemplo."}}` | Campos del ejemplo: `elapsed_ms`, `text`. |
| `approval_description` | `{"kind":"reply","id":1,"reply":{"type":"approval_description","enabled":true}}` | Interruptor de explicación orientativa y motor utilitario destinatario. |
| `approval_review` | `{"kind":"reply","id":1,"reply":{"type":"approval_review","daily_limit":1,"enabled":true,"used_today":1}}` | Interruptor de auto-revisión y presupuesto diario compartido (#209). |
| `permission_mode` | `{"kind":"reply","id":1,"reply":{"type":"permission_mode"}}` | Ajuste global y, en una consulta de bot, su excepción y el modo efectivo. |
| `fallback` | `{"kind":"reply","id":1,"reply":{"type":"fallback","bot_id":"018f0000-0000-7000-8000-000000000002","fallback":{}}}` | Motores de respaldo de un bot (#40). |
| `injection_mode` | `{"kind":"reply","id":1,"reply":{"type":"injection_mode","bot_id":"018f0000-0000-7000-8000-000000000002","mode":"warn"}}` | Modo del escáner de inyección de un bot (#71). |
| `routines` | `{"kind":"reply","id":1,"reply":{"type":"routines","routines":[]}}` | Campos del ejemplo: `routines`. |
| `routine` | `{"kind":"reply","id":1,"reply":{"type":"routine","routine":{"bot_id":"018f0000-0000-7000-8000-000000000002","catch_up":true,"created_at_ms":1,"enabled":true,"id":"018f0000-0000-7000-8000-000000000001","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"},"updated_at_ms":1}}}` | Campos del ejemplo: `routine`. |
| `routine_deleted` | `{"kind":"reply","id":1,"reply":{"type":"routine_deleted","id":"018f0000-0000-7000-8000-000000000001"}}` | Campos del ejemplo: `id`. |
| `routine_run` | `{"kind":"reply","id":1,"reply":{"type":"routine_run","run":{"bot_id":"018f0000-0000-7000-8000-000000000002","id":"018f0000-0000-7000-8000-000000000001","reason":"schedule","routine_id":"018f0000-0000-7000-8000-000000000001","started_at_ms":1,"status":"running"}}}` | Campos del ejemplo: `run`. |
| `routine_runs` | `{"kind":"reply","id":1,"reply":{"type":"routine_runs","runs":[]}}` | Campos del ejemplo: `runs`. |
| `routine_proposals` | `{"kind":"reply","id":1,"reply":{"type":"routine_proposals","proposals":[]}}` | Campos del ejemplo: `proposals`. |
| `routine_proposal` | `{"kind":"reply","id":1,"reply":{"type":"routine_proposal","proposal":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","spec":{"bot_id":"018f0000-0000-7000-8000-000000000002","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"}},"state":"pending"}}}` | Campos del ejemplo: `proposal`. |
| `routine_proposal_accepted` | `{"kind":"reply","id":1,"reply":{"type":"routine_proposal_accepted","proposal":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","spec":{"bot_id":"018f0000-0000-7000-8000-000000000002","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"}},"state":"pending"},"routine":{"bot_id":"018f0000-0000-7000-8000-000000000002","catch_up":true,"created_at_ms":1,"enabled":true,"id":"018f0000-0000-7000-8000-000000000001","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"},"updated_at_ms":1}}}` | Propuesta aceptada y la rutina creada. |
| `round` | `{"kind":"reply","id":1,"reply":{"type":"round","round":{"bot_id":"018f0000-0000-7000-8000-000000000002","config":{"active_from":"ejemplo","active_to":"ejemplo","enabled":true,"interval_min":1}}}}` | Campos del ejemplo: `round`. |
| `memory_tidy` | `{"kind":"reply","id":1,"reply":{"type":"memory_tidy","tidy":{"bot_id":"018f0000-0000-7000-8000-000000000002","config":{"enabled":true,"every_days":1}}}}` | Campos del ejemplo: `tidy`. |
| `round_started` | `{"kind":"reply","id":1,"reply":{"type":"round_started","round":{"bot_id":"018f0000-0000-7000-8000-000000000002","config":{"active_from":"ejemplo","active_to":"ejemplo","enabled":true,"interval_min":1}},"turn_id":"018f0000-0000-7000-8000-000000000004"}}` | Ronda lanzada a mano: `turn_id` es el turno del bot (su respuesta, si no calla). |
| `suggestions` | `{"kind":"reply","id":1,"reply":{"type":"suggestions","suggestions":[]}}` | Campos del ejemplo: `suggestions`. |
| `suggestion` | `{"kind":"reply","id":1,"reply":{"type":"suggestion","suggestion":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","kind":"task","state":"pending","title":"Revisar el ejemplo"}}}` | Campos del ejemplo: `suggestion`. |
| `drafts` | `{"kind":"reply","id":1,"reply":{"type":"drafts","drafts":[]}}` | Campos del ejemplo: `drafts`. |
| `draft` | `{"kind":"reply","id":1,"reply":{"type":"draft","draft":{"body":"ejemplo","bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","kind":"issue","state":"pending","target":"ejemplo"}}}` | Campos del ejemplo: `draft`. |
| `skills` | `{"kind":"reply","id":1,"reply":{"type":"skills","skills":[]}}` | Campos del ejemplo: `skills`. |
| `skill` | `{"kind":"reply","id":1,"reply":{"type":"skill","skill":{"body":"ejemplo","description":"ejemplo","name":"Ejemplo","path":"docs/ejemplo.md","source":"library"}}}` | Campos del ejemplo: `skill`. |
| `brief` | `{"kind":"reply","id":1,"reply":{"type":"brief","config":{"at":"ejemplo","enabled":true}}}` | El parte diario: el último (si hay alguno) y la configuración. |
| `briefs` | `{"kind":"reply","id":1,"reply":{"type":"briefs","briefs":[]}}` | Campos del ejemplo: `briefs`. |
| `usage` | `{"kind":"reply","id":1,"reply":{"type":"usage","report":{"group_by":"bot","range":"day","rows":[],"since_ms":1,"total":{},"until_ms":1}}}` | Campos del ejemplo: `report`. |
| `last_usage` | `{"kind":"reply","id":1,"reply":{"type":"last_usage"}}` | Sin campos adicionales. |
| `usage_budgets` | `{"kind":"reply","id":1,"reply":{"type":"usage_budgets","budgets":[]}}` | Campos del ejemplo: `budgets`. |
| `checkpoints` | `{"kind":"reply","id":1,"reply":{"type":"checkpoints","checkpoints":[]}}` | Campos del ejemplo: `checkpoints`. |
| `checkpoint_preview` | `{"kind":"reply","id":1,"reply":{"type":"checkpoint_preview","diff":"ejemplo","token":"solo-ejemplo-no-valido","truncated":true}}` | Campos del ejemplo: `diff`, `token`, `truncated`. |
| `checkpoint_restored` | `{"kind":"reply","id":1,"reply":{"type":"checkpoint_restored","checkpoint_id":"018f0000-0000-7000-8000-000000000001"}}` | Campos del ejemplo: `checkpoint_id`. |
| `task_diff` | `{"kind":"reply","id":1,"reply":{"type":"task_diff","diff":{"base_ref":"ejemplo","base_sha":"ejemplo","diff_id":"ejemplo","files":[],"head_sha":"0123456789abcdef0123456789abcdef01234567","task_id":"018f0000-0000-7000-8000-000000000006","uncommitted":1}}}` | Campos del ejemplo: `diff`. |
| `task_worktree_files` | `{"kind":"reply","id":1,"reply":{"type":"task_worktree_files","paths":[],"truncated":true}}` | Campos del ejemplo: `paths`, `truncated`. |
| `diff_note` | `{"kind":"reply","id":1,"reply":{"type":"diff_note","note":{"body":"ejemplo","commit_sha":"ejemplo","created_at_ms":1,"diff_id":"ejemplo","id":"018f0000-0000-7000-8000-000000000001","line":1,"path":"docs/ejemplo.md","task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Campos del ejemplo: `note`. |
| `diff_notes` | `{"kind":"reply","id":1,"reply":{"type":"diff_notes","notes":[]}}` | Campos del ejemplo: `notes`. |
| `diff_note_deleted` | `{"kind":"reply","id":1,"reply":{"type":"diff_note_deleted","id":"018f0000-0000-7000-8000-000000000001"}}` | Campos del ejemplo: `id`. |
| `diff_notes_sent` | `{"kind":"reply","id":1,"reply":{"type":"diff_notes_sent","sent":{"bot_id":"018f0000-0000-7000-8000-000000000002","notes":[],"task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Campos del ejemplo: `sent`. |
| `merge_readiness` | `{"kind":"reply","id":1,"reply":{"type":"merge_readiness","readiness":{"base":"ejemplo","changes_requested":true,"ci":"success","conflicts":true,"draft":true,"head":"ejemplo","head_sha":"0123456789abcdef0123456789abcdef01234567","merged":true,"open":true,"pr_number":1,"pr_title":"ejemplo","pr_url":"https://forja.example.invalid/ejemplo/proyecto","ready":true,"repo":"ejemplo/proyecto","task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Campos del ejemplo: `readiness`. |
| `merge_approved` | `{"kind":"reply","id":1,"reply":{"type":"merge_approved","approval":{"approved_by":"ejemplo","created_at_ms":1,"head_sha":"0123456789abcdef0123456789abcdef01234567","id":"018f0000-0000-7000-8000-000000000001","outcome":"merged","pr_number":1,"repo":"ejemplo/proyecto","task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Resultado de `approve_merge` cuando la forja ha fusionado o encolado el merge. |
| `engines` | `{"kind":"reply","id":1,"reply":{"type":"engines","checked_at_ms":1,"default_engine":"fake","engines":[]}}` | Campos del ejemplo: `checked_at_ms`, `default_engine`, `engines`. |
| `engine` | `{"kind":"reply","id":1,"reply":{"type":"engine","engine":{"available":true,"display_name":"ejemplo","id":"ejemplo","kind":"ejemplo","status":{"state":"ready"}}}}` | Campos del ejemplo: `engine`. |
| `connection_test` | `{"kind":"reply","id":1,"reply":{"type":"connection_test","result":{"detail":"ejemplo","ok":true}}}` | Campos del ejemplo: `result`. |
| `plugins` | `{"kind":"reply","id":1,"reply":{"type":"plugins","plugins":[]}}` | Campos del ejemplo: `plugins`. |
| `plugin` | `{"kind":"reply","id":1,"reply":{"type":"plugin","plugin":{"config":{},"created_at_ms":1,"display_name":"ejemplo","enabled":true,"id":"ejemplo","kind":"github"}}}` | Campos del ejemplo: `plugin`. |
| `tools` | `{"kind":"reply","id":1,"reply":{"type":"tools","tools":[]}}` | Campos del ejemplo: `tools`. |
| `tasks` | `{"kind":"reply","id":1,"reply":{"type":"tasks","tasks":[]}}` | Campos del ejemplo: `tasks`. |
| `minutes_prepared` | `{"kind":"reply","id":1,"reply":{"type":"minutes_prepared","proposal_id":"018f0000-0000-7000-8000-000000000006"}}` | Propuesta de importación validada y guardada por el daemon, pendiente de que la persona la confirme con `confirm_minutes_import`. |
| `minutes_imported` | `{"kind":"reply","id":1,"reply":{"type":"minutes_imported","tasks":[],"created":[],"changes":[],"already_imported":false}}` | Tareas vinculadas, tareas nuevas, diferencias de la versión y si la importación ya existía. |
| `task` | `{"kind":"reply","id":1,"reply":{"type":"task","task":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","state":"pending","title":"Revisar el ejemplo","updated_at_ms":1}}}` | Campos del ejemplo: `task`. |
| `timeline` | `{"kind":"reply","id":1,"reply":{"type":"timeline","entries":[]}}` | Entradas de una línea de tiempo, en orden cronológico. `next_before`: hay más antiguas; se piden pasándolo como `before`. |
| `questions` | `{"kind":"reply","id":1,"reply":{"type":"questions","questions":[]}}` | Campos del ejemplo: `questions`. |
| `approval_stats` | `{"kind":"reply","id":1,"reply":{"type":"approval_stats","days":[]}}` | `days` contiene una entrada por día local, de hace seis días a hoy. |
| `attention` | `{"kind":"reply","id":1,"reply":{"type":"attention","count":1,"items":[],"unread":[]}}` | La bandeja (`Request::Attention`): `items` ordenados (ver `attention::sort_attention`), `count` (`items.len()`) y los no leídos por canal (solo los canales no archivados). En una pregunta o aprobación, `task_id` solo aparece con un vínculo comprobado: la hizo el turno autenticado (credencial MCP, nunca argumentos) que abrió el intento de trabajo en marcha del bot, o el turno delegado en él, y ese intento sigue abierto. Si falta, cambia o se cierra el intento, se reasigna la tarea o se reinicia omabotd (el vínculo vive en memoria), no hay `task_id` y la pregunta no se atribuye a ningún encargo. El vínculo se borra al responderla o caducar; si lo pierde, se emite `attention_changed` aunque nada más cambie. Un cliente que guarda una lectura anterior no atribuye a un intento una pregunta creada antes de su `started_at_ms` ni una ya vencida. No cambia quién la ve ni quién la responde. |
| `attention_cleared` | `{"kind":"reply","id":1,"reply":{"type":"attention_cleared","keys":["task_failed:ejemplo:2"]}}` | Claves que `clear_attention` descartó; el cliente puede pasarlas a `restore_attention` para deshacer. |
| `reactions` | `{"kind":"reply","id":1,"reply":{"type":"reactions","channel_id":"018f0000-0000-7000-8000-000000000003","reactions":[]}}` | Reacciones (#379): las de un canal (`Request::ListReactions`) o, tras `Request::React`, las del mensaje o la pregunta, con la pregunta si se ha respondido. |
| `snoozes` | `{"kind":"reply","id":1,"reply":{"type":"snoozes","snoozes":[]}}` | Chats pospuestos o archivados tras `Request::SnoozeChannel` o `Request::WakeChannel`. |
| `unread` | `{"kind":"reply","id":1,"reply":{"type":"unread","unread":{"channel_id":"018f0000-0000-7000-8000-000000000003","unread":1}}}` | No leídos de un canal tras `Request::MarkRead`. |
| `dispatches` | `{"kind":"reply","id":1,"reply":{"type":"dispatches","dispatches":[]}}` | Intentos de una tarea (`Request::ListDispatches`). |
| `question` | `{"kind":"reply","id":1,"reply":{"type":"question","question":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","question":"¿Continuamos?","state":"pending"}}}` | Campos del ejemplo: `question`. |
| `grants` | `{"kind":"reply","id":1,"reply":{"type":"grants","grants":[]}}` | Campos del ejemplo: `grants`. |
| `task_grant_offer` | `{"kind":"reply","id":1,"reply":{"type":"task_grant_offer","offer":{"task_id":"018f0000-0000-7000-8000-000000000003","approval":{"action":"preview","scope":"tema"},"expires_at_ms":28800001}}}` | Si se puede conceder, incluye la tarea, la acción y alcance, y el vencimiento previsto. Si no, se omite `offer`. |
| `session_handoff` | `{"kind":"reply","id":1,"reply":{"type":"session_handoff","handoff":{"argv":[],"bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","cwd":"ejemplo","engine":"fake","expires_at_ms":1,"resumed":true,"session_id":"ejemplo","started_at_ms":1}}}` | Resultado de `Request::SessionHandoff`. |
| `session_returned` | `{"kind":"reply","id":1,"reply":{"type":"session_returned","returned":{"bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","duration_ms":1,"engine":"fake","queued":1}}}` | Resultado de `Request::SessionReturn`. |
| `turns_cancelled` | `{"kind":"reply","id":1,"reply":{"type":"turns_cancelled","turn_ids":[]}}` | Turnos cancelados por `Request::CancelTurn` (vacío si no había nada que cancelar). |
| `scheduler_resumed` | `{"kind":"reply","id":1,"reply":{"type":"scheduler_resumed","was_paused":true}}` | Rutinas y rondas reanudadas (`Request::ResumeScheduler`, o «/reanudar» en `Request::SendMessage`). `was_paused`: estaban en pausa. |
| `stopped` | `{"kind":"reply","id":1,"reply":{"type":"stopped","stop":{}}}` | Lo que se ha parado (`Request::Stop`, o una frase de parar en `Request::SendMessage`). |
| `side_question_started` | `{"kind":"reply","id":1,"reply":{"type":"side_question_started","bot_id":"018f0000-0000-7000-8000-000000000002","id":"018f0000-0000-7000-8000-000000000001"}}` | Pregunta lateral en marcha (`Request::SideQuestion`): la respuesta llegará con `Event::SideAnswer` y este `id`. |
| `conversation_reset` | `{"kind":"reply","id":1,"reply":{"type":"conversation_reset","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","message":{"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","text":"Hola, revisa el ejemplo."}}}` | Conversación empezada de nuevo (`Request::NewConversation`): el aviso separador. |
| `compaction_threshold` | `{"kind":"reply","id":1,"reply":{"type":"compaction_threshold","percent":1}}` | Campos del ejemplo: `percent`. |
| `context_compaction` | `{"kind":"reply","id":1,"reply":{"type":"context_compaction","message":{"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","text":"Hola, revisa el ejemplo."}}}` | Campos del ejemplo: `message`. |
| `turn_retried` | `{"kind":"reply","id":1,"reply":{"type":"turn_retried","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","reply_id":"018f0000-0000-7000-8000-000000000004"}}` | Turno lanzado de nuevo (`Request::RetryTurn`): `reply_id` es el id del turno nuevo. |
| `vault_entries` | `{"kind":"reply","id":1,"reply":{"type":"vault_entries","entries":[]}}` | Metadatos de la bóveda, sin valores ni referencias internas al llavero. |
| `bot_secrets` | `{"kind":"reply","id":1,"reply":{"type":"bot_secrets","bot_id":"018f0000-0000-7000-8000-000000000002","secrets":[]}}` | Secretos de un bot (`Request::ListBotSecrets`, `Request::RevokeBotSecret`). |
| `queue` | `{"kind":"reply","id":1,"reply":{"type":"queue","items":[]}}` | Cola de mensajes (`Request::ListQueue` y las que la cambian), en orden. |
| `worktrees` | `{"kind":"reply","id":1,"reply":{"type":"worktrees","worktrees":[]}}` | Worktrees de `Request::ListWorktrees`, de la actividad más reciente a la más antigua. |
| `worktrees_pruned` | `{"kind":"reply","id":1,"reply":{"type":"worktrees_pruned","actions":[],"dry_run":true}}` | Resultado de `Request::PruneWorktrees`. |
| `disk` | `{"kind":"reply","id":1,"reply":{"type":"disk","disk":{"checked_at_ms":1,"filesystems":[],"low":true,"thresholds":{"min_free_bytes":1,"min_free_percent":1}}}}` | Estado del disco (`Request::DiskStatus`, `Request::SetDiskThresholds`). |
| `space_freed` | `{"kind":"reply","id":1,"reply":{"type":"space_freed","plan":{"dry_run":true,"items":[],"total_bytes":1}}}` | Resultado de `Request::FreeSpace`. |
| `processes` | `{"kind":"reply","id":1,"reply":{"type":"processes","processes":[]}}` | Procesos de `Request::ListProcesses`, por bot y de los más antiguos a los más nuevos. |
| `processes_stopped` | `{"kind":"reply","id":1,"reply":{"type":"processes_stopped","stopped":[]}}` | Resultado de `Request::StopProcesses`. |
| `upload_progress` | `{"kind":"reply","id":1,"reply":{"type":"upload_progress","received":1,"upload_id":"018f0000-0000-7000-8000-000000000001"}}` | Resultado de `Request::ToolCall`. `is_error` marca un fallo de la herramienta que el modelo debe ver (argumentos inválidos, recurso ausente…), no un fallo del protocolo. Subida en curso: lo recibido hasta ahora. |
| `attachment` | `{"kind":"reply","id":1,"reply":{"type":"attachment","attachment":{"id":"018f0000-0000-7000-8000-000000000001","kind":"file","mime":"text/plain","name":"Ejemplo","size":1}}}` | Adjunto guardado (al cerrar una subida). |
| `attachment_data` | `{"kind":"reply","id":1,"reply":{"type":"attachment_data","attachment":{"id":"018f0000-0000-7000-8000-000000000001","kind":"file","mime":"text/plain","name":"Ejemplo","size":1},"data":"SG9sYQ==","eof":true,"offset":1}}` | Trozo de un adjunto: `data` en base64 desde `offset`; `eof` si llega al final. |
| `openai_api_status` | `{"kind":"reply","id":1,"reply":{"type":"openai_api_status","status":{"enabled":true,"port":1}}}` | Campos del ejemplo: `status`. |
| `openai_api_token` | `{"kind":"reply","id":1,"reply":{"type":"openai_api_token","token":"solo-ejemplo-no-valido"}}` | Campos del ejemplo: `token`. |
| `forge_webhook_status` | `{"kind":"reply","id":1,"reply":{"type":"forge_webhook_status","status":{"enabled":true,"repos":[]}}}` | Campos del ejemplo: `status`. |
| `gateways` | `{"kind":"reply","id":1,"reply":{"type":"gateways","gateways":[]}}` | Estado de todas las pasarelas (`Request::GatewayStatus`). |
| `gateway` | `{"kind":"reply","id":1,"reply":{"type":"gateway","gateway":{"configured":true,"dm_only":true,"enabled":true,"kind":"telegram","state":"off"}}}` | Estado de una pasarela tras cambiarla. |
| `gateway_pairing` | `{"kind":"reply","id":1,"reply":{"type":"gateway_pairing","code":"ejemplo","expires_at_ms":1,"gateway":"telegram"}}` | Código de emparejamiento nuevo (`Request::GatewayPair`): se manda tal cual desde el chat (`/start CÓDIGO` o solo el código). |
| `tool_result` | `{"kind":"reply","id":1,"reply":{"type":"tool_result","text":"Hola, revisa el ejemplo."}}` | Campos del ejemplo: `text`. |
| `error` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"not_found","message":"No se encontró el elemento solicitado."}}` | Error con código y diagnóstico; un evento identifica el turno si lo conoce. |

## Eventos

| Variante | Ejemplo JSON | Significado |
| --- | --- | --- |
| `message_created` | `{"kind":"event","seq":41,"event":{"type":"message_created","message":{"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","created_at_ms":1711929600000,"id":"018f0000-0000-7000-8000-000000000005","text":"Hola"}}}` | Mensaje completo publicado en el canal. |
| `message_updated` | `{"kind":"event","event":{"type":"message_updated","message":{"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","text":"Hola, revisa el ejemplo."}}}` | Copia completa de un mensaje ya publicado después de editarlo. |
| `message_delta` | `{"kind":"event","event":{"type":"message_delta","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","delta":"Ho","message_id":"018f0000-0000-7000-8000-000000000004"}}` | Fragmento de la respuesta en curso; no se reproduce desde el log. |
| `tool_activity` | `{"kind":"event","event":{"type":"tool_activity","bot_id":"018f0000-0000-7000-8000-000000000002","message_id":"018f0000-0000-7000-8000-000000000005","tool":"ejemplo"}}` | Actividad de herramienta asociada a un reply_id; no es texto de chat. |
| `turn_plan` | `{"kind":"event","event":{"type":"turn_plan","bot_id":"018f0000-0000-7000-8000-000000000002","message_id":"018f0000-0000-7000-8000-000000000005","steps":[]}}` | Plan del turno `message_id` (#363): la lista de pasos que lleva el motor (el `TodoWrite` de Claude Code), entera cada vez que cambia. Se pinta como lista viva en el chat; no se guarda. |
| `side_answer` | `{"kind":"event","event":{"type":"side_answer","bot_id":"018f0000-0000-7000-8000-000000000002","id":"018f0000-0000-7000-8000-000000000001","question":"¿Continuamos?"}}` | Respuesta a una pregunta lateral (#362): `answer` o, si no se pudo, `error`. No se guarda en ningún canal. |
| `message_done` | `{"kind":"event","seq":42,"event":{"type":"message_done","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","message_id":"018f0000-0000-7000-8000-000000000004","text":"Hola"}}` | Respuesta final completa del bot; sustituye los deltas parciales. |
| `bot_state_changed` | `{"kind":"event","event":{"type":"bot_state_changed","bot_id":"018f0000-0000-7000-8000-000000000002","state":"idle"}}` | Cambio de estado de la mascota del bot. |
| `bot_created` | `{"kind":"event","event":{"type":"bot_created","bot":{"created_at_ms":1,"engine":"fake","id":"018f0000-0000-7000-8000-000000000001","mascot_seed":1,"name":"Ejemplo"}}}` | Campos del ejemplo: `bot`. |
| `bot_updated` | `{"kind":"event","event":{"type":"bot_updated","bot":{"created_at_ms":1,"engine":"fake","id":"018f0000-0000-7000-8000-000000000001","mascot_seed":1,"name":"Ejemplo"}}}` | Campos del ejemplo: `bot`. |
| `bot_deleted` | `{"kind":"event","event":{"type":"bot_deleted","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Campos del ejemplo: `bot_id`. |
| `channel_created` | `{"kind":"event","event":{"type":"channel_created","channel":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","name":"Ejemplo"}}}` | Campos del ejemplo: `channel`. |
| `channel_updated` | `{"kind":"event","event":{"type":"channel_updated","channel":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","name":"Ejemplo"}}}` | Cambio de un canal (nombre, descripción, miembros, carpeta o archivado). `channel` es el canal completo tras el cambio; si viene `archived`, deja de listarse. |
| `task_created` | `{"kind":"event","event":{"type":"task_created","task":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","state":"pending","title":"Revisar el ejemplo","updated_at_ms":1}}}` | Campos del ejemplo: `task`. |
| `task_updated` | `{"kind":"event","event":{"type":"task_updated","task":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","state":"pending","title":"Revisar el ejemplo","updated_at_ms":1}}}` | Cambio de estado o de datos de una tarea (`task` es la tarea completa tras el cambio). |
| `dispatch_updated` | `{"kind":"event","event":{"type":"dispatch_updated","dispatch":{"attempt":1,"bot_id":"018f0000-0000-7000-8000-000000000002","id":"018f0000-0000-7000-8000-000000000001","started_at_ms":1,"state":"running","task_id":"018f0000-0000-7000-8000-000000000006"}}}` | Un intento de una tarea se abre o cambia (informe, recordatorio, cierre sin informe). `dispatch` es el intento completo tras el cambio. |
| `question_asked` | `{"kind":"event","event":{"type":"question_asked","question":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","question":"¿Continuamos?","state":"pending"}}}` | Un bot pregunta algo a la persona (`ask_human`) y espera la respuesta. |
| `question_explanation` | `{"kind":"event","event":{"type":"question_explanation","question_id":"018f0000-0000-7000-8000-000000000007","summary":"ejemplo"}}` | Solo añade una frase orientativa a una pregunta pendiente. |
| `question_answered` | `{"kind":"event","event":{"type":"question_answered","question":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","question":"¿Continuamos?","state":"pending"}}}` | Campos del ejemplo: `question`. |
| `question_expired` | `{"kind":"event","event":{"type":"question_expired","question":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","question":"¿Continuamos?","state":"pending"}}}` | Una pregunta ha caducado sin respuesta y se ha resuelto con su respuesta segura (`question.answer`, que es su `on_expiry`). |
| `grants_changed` | `{"kind":"event","event":{"type":"grants_changed","grants":[]}}` | Han cambiado las concesiones de sesión o de tarea (nueva, revocada, caducada o usada). `grants` son todas las vigentes. Solo en vivo: viven en memoria y se leen con `list_grants`. |
| `turn_cancelled` | `{"kind":"event","event":{"type":"turn_cancelled","bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","message_id":"018f0000-0000-7000-8000-000000000005"}}` | Se ha cancelado el turno `message_id` (el id de la respuesta que iba a dar el bot). `text` es lo que llevaba escrito; si no está vacío se guarda como mensaje del bot, marcado como cancelado. |
| `scheduler_changed` | `{"kind":"event","event":{"type":"scheduler_changed"}}` | Las rutinas y las rondas entran en pausa («parar todo», con `paused_since_ms`) o se reanudan (sin él) (#358). Solo en vivo: se lee con `status`. |
| `keep_awake_changed` | `{"kind":"event","event":{"type":"keep_awake_changed","keep_awake":{"holding":true,"mode":"auto"}}}` | El inhibidor de suspensión se toma o se suelta, o cambia el trabajo que lo justifica (#412). Solo en vivo: se lee con `status` (`keep_awake`). |
| `queue_changed` | `{"kind":"event","event":{"type":"queue_changed","bot_id":"018f0000-0000-7000-8000-000000000002","items":[]}}` | Ha cambiado la cola de un bot (#357): entra, sale, se edita o se junta un mensaje. `items` es la cola entera del bot, en orden. Solo en vivo: se lee con `list_queue`. |
| `error` | `{"kind":"event","event":{"type":"error","message":"No se encontró el elemento solicitado."}}` | Fallo notificado fuera de una respuesta; puede incluir el bot, turno o tarea afectados. |
| `timeline_entry` | `{"kind":"event","event":{"type":"timeline_entry","entry":{"id":7,"ts_ms":1711929600000,"author":{"kind":"human"},"channel_id":"018f0000-0000-7000-8000-000000000003","kind":"message","message_id":"018f0000-0000-7000-8000-000000000005","text":"Hola"}}}` | Entrada nueva (o actualizada: mismo `id`, p. ej. al llegar el resultado de una herramienta) de la línea de tiempo. Solo en vivo: no se guarda en el log de eventos (las entradas se leen con `bot_timeline` y `task_timeline`). |
| `memory_changed` | `{"kind":"event","event":{"type":"memory_changed","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | La memoria del bot ha cambiado (la persona o el propio bot). Solo en vivo: quien la muestre la vuelve a pedir con `list_memory`. |
| `profile_proposal_changed` | `{"kind":"event","event":{"type":"profile_proposal_changed","proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending","text":"Hola, revisa el ejemplo."}}}` | Propuesta para `USER.md` nueva, aceptada o rechazada (`proposal`, completa tras el cambio). Solo en vivo: las propuestas tienen su propia tabla y se leen con `list_profile_proposals`. |
| `bot_proposal_changed` | `{"kind":"event","event":{"type":"bot_proposal_changed","proposal":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","state":"pending"}}}` | Propuesta de cambio de configuración de un bot nueva, aceptada o rechazada. Solo en vivo: se leen con `list_bot_proposals`. |
| `routine_changed` | `{"kind":"event","event":{"type":"routine_changed","routine":{"bot_id":"018f0000-0000-7000-8000-000000000002","catch_up":true,"created_at_ms":1,"enabled":true,"id":"018f0000-0000-7000-8000-000000000001","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"},"updated_at_ms":1}}}` | Rutina nueva o cambiada (también su próxima hora o su último estado). Solo en vivo: se leen con `list_routines`. |
| `routine_deleted` | `{"kind":"event","event":{"type":"routine_deleted","id":"018f0000-0000-7000-8000-000000000001"}}` | Rutina borrada. Solo en vivo. |
| `routine_run` | `{"kind":"event","event":{"type":"routine_run","run":{"bot_id":"018f0000-0000-7000-8000-000000000002","id":"018f0000-0000-7000-8000-000000000001","reason":"schedule","routine_id":"018f0000-0000-7000-8000-000000000001","started_at_ms":1,"status":"running"}}}` | Ejecución de una rutina que empieza o termina (misma `id`). Solo en vivo: el historial se lee con `list_routine_runs`. |
| `routine_proposal_changed` | `{"kind":"event","event":{"type":"routine_proposal_changed","proposal":{"created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","proposed_by":"018f0000-0000-7000-8000-000000000001","reason":"Ejemplo de referencia","spec":{"bot_id":"018f0000-0000-7000-8000-000000000002","instruction":"ejemplo","name":"Ejemplo","trigger":{"expr":"ejemplo","kind":"cron"}},"state":"pending"}}}` | Propuesta de rutina nueva, aceptada o rechazada. Solo en vivo. |
| `round_changed` | `{"kind":"event","event":{"type":"round_changed","round":{"bot_id":"018f0000-0000-7000-8000-000000000002","config":{"active_from":"ejemplo","active_to":"ejemplo","enabled":true,"interval_min":1}}}}` | Han cambiado la configuración o el estado de las rondas de un bot (#219). Solo en vivo. |
| `memory_tidy_changed` | `{"kind":"event","event":{"type":"memory_tidy_changed","tidy":{"bot_id":"018f0000-0000-7000-8000-000000000002","config":{"enabled":true,"every_days":1}}}}` | Han cambiado la configuración, el estado o las copias del ordenado de la memoria de un bot (#374). Solo en vivo. |
| `suggestion_changed` | `{"kind":"event","event":{"type":"suggestion_changed","suggestion":{"bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","kind":"task","state":"pending","title":"Revisar el ejemplo"}}}` | Sugerencia nueva, aceptada, descartada o caducada. Solo en vivo: se leen con `list_suggestions`. |
| `draft_changed` | `{"kind":"event","event":{"type":"draft_changed","draft":{"body":"ejemplo","bot_id":"018f0000-0000-7000-8000-000000000002","created_at_ms":1,"id":"018f0000-0000-7000-8000-000000000001","kind":"issue","state":"pending","target":"ejemplo"}}}` | Borrador nuevo, enviado, descartado o fallido (#346). Solo en vivo: se leen con `list_drafts`. |
| `skills_changed` | `{"kind":"event","event":{"type":"skills_changed"}}` | Ha cambiado la biblioteca de skills o las activas de un bot (`bot_id`) (#190). Solo en vivo: se leen con `list_skills`. |
| `bot_secrets_changed` | `{"kind":"event","event":{"type":"bot_secrets_changed","bot_id":"018f0000-0000-7000-8000-000000000002"}}` | Han cambiado los secretos guardados de un bot (#340): uno nuevo, sustituido o revocado. Solo en vivo y sin valores: se leen con `list_bot_secrets`. |
| `diff_notes_changed` | `{"kind":"event","event":{"type":"diff_notes_changed","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Las notas del diff de una tarea han cambiado (nueva, borrada o enviada). Solo en vivo: se leen con `list_diff_notes`. |
| `permission_rules_changed` | `{"kind":"event","event":{"type":"permission_rules_changed","bot_id":"018f0000-0000-7000-8000-000000000002","rules":[]}}` | Las reglas de permisos de un bot han cambiado (la persona, «siempre» en una pregunta, una propuesta aceptada o una vuelta atrás). Solo en vivo: se leen con `list_permission_rules`. |
| `brief_changed` | `{"kind":"event","event":{"type":"brief_changed","brief":{"bot_id":"018f0000-0000-7000-8000-000000000002","channel_id":"018f0000-0000-7000-8000-000000000003","content":{},"created_at_ms":1,"day":"ejemplo","message_id":"018f0000-0000-7000-8000-000000000005","since_ms":1,"updated_at_ms":1}}}` | Parte diario publicado o puesto al día (#356). Solo en vivo: se lee con `get_brief` o `list_briefs`; el texto del mensaje llega con `message_created`/`message_updated`. |
| `usage_recorded` | `{"kind":"event","event":{"type":"usage_recorded","usage":{"bot_id":"018f0000-0000-7000-8000-000000000002","engine":"fake","ts_ms":1}}}` | Un motor ha informado del uso de un turno y se ha apuntado (#38). Solo en vivo: el histórico se lee con `usage` y el último de un bot con `last_usage`. |
| `attention_changed` | `{"kind":"event","event":{"type":"attention_changed","count":1,"unread":1}}` | Ha cambiado la bandeja «Te necesita» o los no leídos: `count` elementos y `unread` mensajes sin leer en total. Los clientes la vuelven a pedir con `attention`. Solo en vivo, sin `seq`: es una instantánea (no se reenvía al reanudar), así que un cliente que se suscribe o se reanuda pide `attention` en ese momento. El daemon no avisa en el escritorio: decide el cliente que tiene presencia. |
| `reactions_changed` | `{"kind":"event","event":{"type":"reactions_changed","channel_id":"018f0000-0000-7000-8000-000000000003","reactions":[],"target_id":"018f0000-0000-7000-8000-000000000001"}}` | Han cambiado las reacciones de un mensaje o de una pregunta (#379): todas las que tiene ahora. Solo en vivo: al reconectar, `list_reactions`. |
| `merge_changed` | `{"kind":"event","event":{"type":"merge_changed","task_id":"018f0000-0000-7000-8000-000000000006"}}` | Ha cambiado la solicitud de merge de una tarea (abierta, invalidada o aprobada) o hay un intento de aprobación nuevo (#82). Solo en vivo: se lee con `merge_readiness`. |
| `gateway_changed` | `{"kind":"event","event":{"type":"gateway_changed","gateway":{"configured":true,"dm_only":true,"enabled":true,"kind":"telegram","state":"off"}}}` | Ha cambiado una pasarela de chat (#137): conexión, chats, código pendiente o un rechazo nuevo. Solo en vivo: se lee con `gateway_status`. |

## Errores

| Variante | Ejemplo JSON | Significado |
| --- | --- | --- |
| `protocol_mismatch` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"protocol_mismatch","message":"La versión solicitada está fuera del rango que acepta el daemon."}}` | La versión solicitada está fuera del rango que acepta el daemon. |
| `bad_request` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"bad_request","message":"Petición malformada o parámetros inválidos."}}` | Petición malformada o parámetros inválidos. |
| `not_found` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"not_found","message":"No existe el recurso solicitado."}}` | No existe el recurso solicitado. |
| `conflict` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"conflict","message":"La operación no encaja en el estado actual."}}` | La operación no encaja en el estado actual. |
| `engine` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"engine","message":"Falló el motor o no se pudo confirmar su operación."}}` | Falló el motor o no se pudo confirmar su operación. |
| `internal` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"internal","message":"El daemon no pudo completar la petición por un fallo interno."}}` | El daemon no pudo completar la petición por un fallo interno. |
| `unauthorized` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"unauthorized","message":"El token de herramientas falta, no es válido o ha caducado."}}` | El token de herramientas falta, no es válido o ha caducado. |
| `forbidden` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"forbidden","message":"El cliente o el bot no tiene permiso para esa operación."}}` | El cliente o el bot no tiene permiso para esa operación. |
| `message_too_large` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"message_too_large","message":"Se excedió el límite de bytes de la línea o del texto."}}` | Se excedió el límite de bytes de la línea o del texto. |
| `attachment_too_large` | `{"kind":"reply","id":1,"reply":{"type":"error","code":"attachment_too_large","message":"El adjunto supera el máximo permitido."}}` | El adjunto supera el máximo permitido. |

Los mensajes de error son diagnósticos para leer, no identificadores estables.
Clasifica con `code`, no comparando el texto de `message`.
