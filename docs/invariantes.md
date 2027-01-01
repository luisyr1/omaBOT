# Invariantes del daemon

Auditoría de #447. La tabla distingue lo que comprueba el código de las
garantías más amplias que todavía no ofrece. Las pruebas usan el motor
`fake`, bases y repositorios temporales, y dobles de forja y pasarela.
Ninguna necesita un proveedor real ni el daemon de la persona.

| Invariante comprobado | Dónde se hace cumplir | Prueba adversarial |
| --- | --- | --- |
| El puente MCP no ofrece fusionar. La fusión del daemon requiere una conexión presentada que no sea el puente MCP, CI verde y la cabecera aprobada. | [`server.rs:338`](../crates/omabotd/src/server.rs#L338), [`hub/merge.rs:483`](../crates/omabotd/src/hub/merge.rs#L483), [`hub/merge.rs:534`](../crates/omabotd/src/hub/merge.rs#L534) | `ready_pr_is_summarized_and_merged_only_at_the_approved_head` en `tests/merge_approval.rs`. Niega clientes anónimos o MCP, herramientas inventadas, SHA obsoleto y CI roja. |
| El push de `task_commit_push` va a su rama de tarea, sin forzar. El puente de permisos deniega las formas de push a `main` que reconoce aunque una regla permita toda orden Bash. | [`devgit.rs:108`](../crates/omabotd/src/devgit.rs#L108), [`devgit.rs:210`](../crates/omabotd/src/devgit.rs#L210), [`floor.rs:2453`](../crates/omabotd/src/floor.rs#L2453), [`tools/engine_approval.rs:266`](../crates/omabotd/src/tools/engine_approval.rs#L266) | `refuses_other_branches`, `floor_table` y `safety_floor_beats_allow_rules_always_and_grants` en `tests/mcp.rs`. Incluye un refspec explícito no forzado y una regla `allow Bash(*)`. |
| Un bot nuevo sin capacidades no lista ni llama herramientas registradas. El token identifica al bot y su vigencia, no congela sus capacidades. El puente de permisos requiere su propia marca de sesión. | [`omabot-proto/src/lib.rs:608`](../crates/omabot-proto/src/lib.rs#L608), [`tools/mod.rs:301`](../crates/omabotd/src/tools/mod.rs#L301), [`tools/mod.rs:463`](../crates/omabotd/src/tools/mod.rs#L463), [`tools/tokens.rs:107`](../crates/omabotd/src/tools/tokens.rs#L107) | `direct_mcp_calls_cannot_use_any_registered_tool_without_a_capability` llama directamente a todo el registro. `capabilities_are_read_on_every_call` usa el mismo token tras revocar y `invalid_or_expired_token_is_rejected` prueba tokens no válidos. |
| El socket del puente MCP solo admite `tool_list` y `tool_call` con el token del bot. Las demás peticiones, incluidas las que se añadan al protocolo, se rechazan sin llegar al Hub. Comparte con el principal los permisos `0600`, la comprobación del UID y la limpieza. | [`handle_tools_conn` y `admit`](../crates/omabotd/src/server.rs), [`is_tool_request`](../crates/omabotd/src/tools/mod.rs) | `tools_socket_lists_and_calls_only_with_a_valid_token`, `tools_socket_rejects_the_orders_of_the_person` y `tools_socket_rejects_every_other_request_of_the_protocol` en `tests/mcp.rs`. `socket_is_private_and_rejects_other_uids` y `foreign_entries_on_either_socket_name_are_kept` en `tests/roundtrip.rs`. |
| La entrada textual del motor y los resultados MCP filtran los valores conocidos y los patrones reconocidos. El adjunto con coincidencias no llega al motor. La salida viva del chat retiene prefijos de secretos literales hasta poder publicar sin revelar el valor. | [`hub/botsecrets.rs:244`](../crates/omabotd/src/hub/botsecrets.rs#L244), [`hub.rs:3420`](../crates/omabotd/src/hub.rs#L3420), [`tools/mod.rs:419`](../crates/omabotd/src/tools/mod.rs#L419), [`hub.rs:3716`](../crates/omabotd/src/hub.rs#L3716) | `fake_and_mcp_receive_redacted_text` comprueba prompt, memoria, MCP estructurado, adjuntos y deltas. `known_stream_redacts_at_every_pair_of_utf8_boundaries` recorre todas las parejas de cortes del ejemplo, con UTF-8 y un flujo abandonado. |
| El log redacta los eventos y los recibos de herramienta contienen metadatos de la operación, no sus argumentos ni sus resultados. | [`logging.rs:308`](../crates/omabotd/src/logging.rs#L308), [`logging.rs:638`](../crates/omabotd/src/logging.rs#L638), [`hub/receipts.rs:196`](../crates/omabotd/src/hub/receipts.rs#L196) | `live_secrets_are_redacted_in_log`, `journal_records_are_structured_and_redacted` y `fake_and_mcp_receive_redacted_text`, que inspecciona el recibo del MCP tras usar datos ficticios privados. |
| Los borradores, mensajes definitivos y adjuntos salientes de pasarela se vuelven a comprobar. | [`hub/gateways.rs:1757`](../crates/omabotd/src/hub/gateways.rs#L1757), [`hub/gateways.rs:1883`](../crates/omabotd/src/hub/gateways.rs#L1883), [`hub/gateways/delivery.rs:122`](../crates/omabotd/src/hub/gateways/delivery.rs#L122), [`hub/gateways/delivery.rs:353`](../crates/omabotd/src/hub/gateways/delivery.rs#L353) | `drafts_stream_quietly_and_the_final_answer_is_a_new_message` fuerza un valor conocido en el borrador y en el mensaje final. `files_from_bots_go_to_the_chat_unless_they_are_too_big` incluye un fichero con un posible secreto. |
| Las pasarelas no resuelven tarjetas de secreto, formularios ni aprobaciones que no sean de bajo riesgo y elegibles. Los votos remotos válidos pertenecen a la tarjeta, opción y emparejamiento vigentes. No crean concesiones. | [`hub/gateways/actions.rs:35`](../crates/omabotd/src/hub/gateways/actions.rs#L35), [`hub/gateways/actions.rs:47`](../crates/omabotd/src/hub/gateways/actions.rs#L47), [`hub/gateways/actions.rs:116`](../crates/omabotd/src/hub/gateways/actions.rs#L116) | `protected_and_expired_approvals_fail_closed_even_with_a_signed_button`, `approvals_require_the_signed_button_for_this_pending_card_and_pairing`, `external_forms_only_point_to_the_app` y `secret_requests_are_never_answered_from_the_chat`. |
| La biblioteca lee bajo descriptores de las raíces permitidas, sin cruzar enlaces ni montajes y sin aceptar ficheros especiales ni enlaces físicos. Para adjuntos y rutas de mensaje exige autoría del bot. | [`hub/library.rs:47`](../crates/omabotd/src/hub/library.rs#L47), [`hub/library.rs:182`](../crates/omabotd/src/hub/library.rs#L182), [`hub/library.rs:285`](../crates/omabotd/src/hub/library.rs#L285), [`hub/library.rs:358`](../crates/omabotd/src/hub/library.rs#L358) | `denies_traversal_symlinks_hardlinks_and_special_files` e `indexes_bot_messages_and_checks_attachment_ownership` en `tests/library.rs`. Intentan escapar con `..`, cambiar una raíz por un enlace y leer recursos de otro bot. |
| `attach_file` ancla la apertura en el directorio real del turno y valida la copia privada antes de publicarla. Los `include` del setup validan ruta relativa y confinamiento de origen y destino, y no reemplazan ficheros existentes en el árbol estable. | [`hub.rs:2448`](../crates/omabotd/src/hub.rs#L2448), [`hub/library.rs:203`](../crates/omabotd/src/hub/library.rs#L203), [`wtsetup.rs:198`](../crates/omabotd/src/wtsetup.rs#L198), [`wtsetup.rs:286`](../crates/omabotd/src/wtsetup.rs#L286) | `bot_attaches_a_file_from_its_workdir` envía `..`, un enlace simbólico exterior y un enlace físico. `copies_only_safe_listed_files` prueba enlaces de directorio tanto en el origen como en el destino. |
| La excepción de edición automática de un turno delegado exige un intento vinculado, una ruta admisible y evidencia de que solo el motor nativo y su puente MCP ocupan el scope de ese turno. Si la comprobación no es concluyente, se pregunta. | [Decisión](../crates/omabotd/src/hub/approval_mode.rs) y [comprobación de pertenencia](../crates/omabotd/src/hub/edit_scope.rs). | `delegated_turn_asks_with_an_extra_process_in_its_scope`, `delegated_turn_asks_without_a_scope` y `rejects_wrong_scope_bridge_nested_cgroup_and_reused_pid`. |
| El Hub valida las transiciones de tareas y el cierre solicitado por MCP no pisa un PR abierto o trabajo vivo. Al arrancar, se cierran intentos interrumpidos y se recuperan las tareas según la configuración. | [`omabot-proto/src/tasks.rs:136`](../crates/omabot-proto/src/tasks.rs#L136), [`hub.rs:4520`](../crates/omabotd/src/hub.rs#L4520), [`hub/taskguard.rs:48`](../crates/omabotd/src/hub/taskguard.rs#L48), [`hub/restart.rs:170`](../crates/omabotd/src/hub/restart.rs#L170) | `invalid_transitions`, `closing_with_an_open_pr_is_a_conflict`, `closing_with_live_work_is_a_conflict_until_reassigned` y `restart_recovers_the_task_in_progress_and_its_open_attempt`. |
| Responder (también por formulario) y caducar son transiciones mutuamente excluyentes desde `pending`. Las preguntas ordinarias pendientes pueden sobrevivir al reinicio, mientras que la recuperación liquida las aprobaciones interrumpidas que identifica. | [`omabot-store/src/lib.rs:1477`](../crates/omabot-store/src/lib.rs#L1477), [`hub/restart.rs:332`](../crates/omabotd/src/hub/restart.rs#L332) | `questions_survive_reopen_and_are_answered_once` prueba ambos órdenes, con una segunda conexión. `pending_question_survives_restart_and_answer_reaches_the_bot` y `routine_turns_are_not_resumed_and_rule_questions_expire` prueban la recuperación. |
| Una cesión a la terminal excluye turnos simultáneos del bot, acaba al devolverla o caducar y no deja un bloqueo persistente tras un reinicio. La última sesión guardada del motor sigue disponible. | [`hub/terminal.rs:135`](../crates/omabotd/src/hub/terminal.rs#L135), [`hub/terminal.rs:447`](../crates/omabotd/src/hub/terminal.rs#L447), [`hub/terminal.rs:474`](../crates/omabotd/src/hub/terminal.rs#L474) | `handoff_queues_turns_and_return_drains_them`, `a_forgotten_handoff_expires` y `restart_drops_the_terminal_lease_but_keeps_the_engine_session`. El último reabre SQLite sin devolver la terminal. |
| El outbox reclama antes de enviar. Tras una interrupción, `sending` pasa a `uncertain` sin volver a enviar. Solo el intento reclamado puede cerrar el envío y cambiar la tarjeta o el circuito. | [`omabot-store/src/gateway_outbox.rs:77`](../crates/omabot-store/src/gateway_outbox.rs#L77), [`omabot-store/src/gateway_outbox.rs:107`](../crates/omabot-store/src/gateway_outbox.rs#L107), [`omabot-store/src/gateway_outbox.rs:115`](../crates/omabot-store/src/gateway_outbox.rs#L115), [`hub/gateways/delivery.rs:187`](../crates/omabotd/src/hub/gateways/delivery.rs#L187) | `interruption_and_ambiguous_result_are_not_retried` y `stale_outbox_results_cannot_change_cards_or_circuit_after_reopen`. Incluyen resultado tardío tras reinicio, tras un nuevo intento y tras confirmar. |
| Lo que un turno lee de fuera no se pierde al cambiar de camino (#1665): los avisos de la forja nacen con ello apuntado según quién firme y quién abrió el PR, «Reintentar» repite el turno con su origen y lo leído, la sesión en la terminal lo apunta sin turno y un turno sin origen conocido cuenta como contaminado. Entre bots lo hereda todo turno que abra la herramienta de otro (encargo, mensaje en un canal, traspaso, informe, pregunta, respuesta), quien espera una respuesta, quien lee lo dicho en el canal y quien trabaja una tarea escrita por otro; va guardado con el mensaje y sobrevive al turno y a un reinicio. Con algo leído que no sea de casa o heredado de la forja, ni la concesión de la bóveda, ni las órdenes en segundo plano por regla, valen solos, y con una web, un tercero o datos privados leídos `approval_answer` se niega; el juez automático no decide con nada leído. | [`hub/origin.rs`](../crates/omabotd/src/hub/origin.rs), [`hub/feedback.rs`](../crates/omabotd/src/hub/feedback.rs), [`hub/noreply.rs`](../crates/omabotd/src/hub/noreply.rs), [`hub/terminal.rs`](../crates/omabotd/src/hub/terminal.rs) | `a_review_from_a_stranger_cannot_use_the_bot_rules` en `tests/injection.rs`, `a_retry_keeps_the_origin_and_what_the_turn_had_read`, `a_terminal_session_can_be_tainted`, `what_a_bot_had_read_follows_its_errand`, `every_door_between_bots_carries_what_was_read`, `a_reply_in_a_team_channel_inherits_what_the_poster_read`, `awaited_answers_and_task_notes_carry_what_was_read`, `the_ci_exhausted_notice_carries_who_wrote_its_data`, `a_vault_grant_survives_what_the_forge_handed_down`, `a_rule_still_launches_in_the_background_after_a_forge_errand`, `the_judge_steps_aside_when_the_turn_inherited_a_reading`, `turns_from_outside_are_born_tainted` y `a_turn_without_a_known_origin_counts_as_tainted`. |
| Lo que saca datos fuera consulta una sola tabla (#1653), según de dónde viene lo leído y adónde va: con un tercero o datos privados leídos, escribir en la memoria, en otro canal o en la forja, llamar a otro servicio y salir con datos en la dirección se pregunta (responder y adjuntar en su canal y buscar siguen); con una web o la forja sin comprobar, solo la dirección que puede llevar datos. La llamada que trae lo de fuera se decide con lo leído antes de ella. Sin nadie delante se niega y queda una tarjeta por bot y tipo de salida que permite repetirlo. Toda herramienta de omaBOT está clasificada. | [`hub/outflow.rs`](../crates/omabotd/src/hub/outflow.rs) (`decide`), llamada desde [`tools/mod.rs`](../crates/omabotd/src/tools/mod.rs) y el puente de permisos | `the_table_reads_as_documented`, `outflow_asks_with_someone_there_and_refuses_alone`, `the_call_that_reads_is_judged_by_what_was_read_before`, `a_late_permission_serves_the_retry`, `every_omabot_tool_is_classified`, y `a_normal_developer_day_adds_no_questions` y `the_rest_of_a_normal_day_adds_no_questions`, que cuentan las preguntas de un día corriente. |

## Límites y huecos

- **Autorización local.** El socket autentica el UID, no la identidad humana.
  `hello.client` es un nombre declarado por el proceso. Por tanto, la garantía
  de merge anterior no se extiende a procesos arbitrarios del mismo UID.
  Desde #530, quitar una tarjeta localmente comprueba el par del socket, pero
  esto no prueba presencia humana ni cambia la autorización de fusión.
  `app_only` decide qué admite la pasarela, no separa la UI de la CLI local.
  `AttentionItem.quick` (#92) solo guía a los clientes ligeros: `omabot decidir` la
  respeta, pero `answer_question` admite lo mismo que antes desde el mismo UID.
  Tampoco el suelo léxico sustituye un sandbox ni las reglas de protección de
  la forja. Los grupos de capacidad con prefijos (`bot_*`, `routine_*`,
  `memory_*`) sí pueden dar acceso a una herramienta nueva de ese prefijo a bots
  que ya tienen el grupo. El caso sin capacidades no implica lo contrario.
- **Dos sockets, un mismo usuario (#113).** El puente MCP tiene su propio socket,
  pero el principal sigue al alcance de cualquier proceso del mismo UID, también
  de los que lance un bot. La separación prepara el confinamiento de los motores;
  hasta que se active, no es una barrera.
- **Secretos codificados.** El filtro es literal (a partir de 8 bytes) más
  patrones; no decodifica base64 ni codificación porcentual antes de buscar
  secretos. Es una decisión (#452): las codificaciones posibles no tienen fin,
  descodificar todo el texto daría falsos positivos y prometería una cobertura
  que no existe. Un secreto codificado puede llegar al log. La protección
  nueva cubre fragmentos consecutivos del mismo flujo, no valores reconstruidos
  a partir de campos, mensajes o eventos distintos. Los historiales originales
  de la persona no se reescriben y la inyección autorizada en el entorno de una
  CLI no es texto remitido al modelo.
- **Rutas.** El confinamiento por descriptor se aplica a la biblioteca y a la
  lectura de `attach_file` después de abrir la raíz del turno. El setup de
  worktrees todavía comprueba y copia por nombre en pasos distintos. No promete
  confinamiento frente a un renombrado concurrente ni restringe todas las
  lecturas/escrituras que pueda hacer una CLI por su cuenta.
- **Ediciones delegadas (#495).** El scope reduce la carrera con procesos auxiliares
  del turno que sigan vivos cuando el daemon decide. Es una muestra, no un bloqueo
  del árbol ni un sandbox de escritura. El motor y el puente se consideran de
  confianza. Otro proceso con acceso a la ruta fuera de ese scope, o un proceso
  que aparezca tras la muestra, aún puede sustituirla antes de la apertura del
  motor. El permiso sigue refiriéndose a un nombre, no a un descriptor ni a un
  inode fijado. No se hace una comprobación posterior: no revierte una escritura
  y no detectaría una sustitución deshecha antes del muestreo.
- **Encierro de órdenes (#1765).** `confined-run` protege de la orden que ejecuta, no de
  otros programas de la misma cuenta sin encerrar. Uno de ellos podría mover una carpeta
  fuera del worktree justo mientras se repone lo protegido, y el cambio se haría en su sitio
  nuevo. Ese programa ya podía escribir y borrar ahí por sí mismo. Todos los procesos
  del encierro han terminado antes de empezar a reponer. Si muere el lanzador, repone el daemon:
  mata al primer proceso del encierro, identificado por número y arranque, y espera a que el
  kernel lo dé por acabado, que es cuando ya no queda ninguno. La copia de lo protegido está en
  los datos del daemon, fuera del encierro.
  Los permisos (`encierros`) y las comprobaciones (`encierros-prueba`) están en esos datos y el
  daemon se fía de que nadie más los cambia a la vez. Un enlace puesto ahí se rechaza, pero un
  programa sin encerrar de la misma cuenta que los sustituyera justo mientras se usan podría
  llevar al daemon a los de otro perfil. Si tiene acceso completo a los dos, ya podía escribir en
  ellos, borrarlos y parar sus procesos por sí mismo, y no gana nada. Uno al que otra restricción
  solo le dejara tocar el primero sí ganaría; omaBOT no lanza ninguno así. Una orden encerrada no ve
  ninguna de las dos carpetas.
- **Lecturas del proyecto sin tarea (#656).** El daemon comprueba la ruta, sus descendientes
  y que la raíz sea la del inicio del turno, y entrega al motor la ruta resuelta. Es una
  muestra, no una frontera: otro proceso con escritura en esa carpeta puede sustituir un
  fichero, o añadir un enlace o un secreto, antes de que el motor lo abra o recorra el árbol, y
  se leería sin preguntar. Es el mismo límite del modo automático, pero aquí vale también en
  turnos que no lanza la persona. Se acepta porque un turno contaminado pregunta siempre y la
  escritura en la carpeta sigue protegida aparte. Cerrarlo exige que la lectura pase por una
  frontera que imponga la raíz y sus exclusiones.
- **Lo leído y lo que sale (#1665, #1653).** La marca se pone donde el daemon ve la lectura:
  sus herramientas, los avisos que él escribe y las herramientas del motor que le anuncian su
  uso. No ve lo que una CLI lee por su cuenta en la terminal, ni el texto de fuera que ya
  estaba en la memoria, en el historial de un chat directo o en la sesión del motor cuando
  empieza un turno nuevo, ni el de un aviso que se deja sin abrir turno: la marca es del
  turno y de sus mensajes, no de toda la conversación. `bot_transcript` y `session_search`
  cuentan como «de casa» aunque lo que citen lo hubiera leído otro turno de fuera. Entre
  bots se hereda lo leído; quien lo recibe solo pasa a preguntar por sus órdenes y
  ediciones si el otro leyó **él mismo** una web, un tercero o datos privados (desde el
  segundo encargo en cadena ya no, aunque la bóveda y los permisos de otro bot siguen
  cortados y lo leído sigue contando para salir), no la forja: lo contrario haría preguntar por cada edición de cada
  tarea, porque todo encargo nace de un Coordinador que acaba de leer issues. Un turno hijo
  tampoco hereda ser desatendido ni el paso a borrador de lo que publique. El filtro de
  direcciones (`carries_data`) es un tope al caudal, no un cierre: unas decenas de
  caracteres caben en una ruta corta o en un subdominio, y un texto disfrazado de titular
  pasa si el turno no ha leído nada privado ni de un tercero. Tras leer a un tercero, una
  dirección corta sigue saliendo sin pregunta (unas decenas de caracteres de caudal por
  llamada); tras leer datos privados se pregunta por cada sitio nuevo. Escribir en la forja tras leer una web no se pregunta, y buscar tampoco, haya leído
  lo que haya leído. La llamada del motor que trae algo de fuera se empareja con su
  petición de permiso por el nombre y el principio de la dirección, porque el motor no da
  un identificador: si dos llamadas iguales se cruzan, la segunda se decide con lo ya
  leído. Las reglas exactas que Claude Code recibe al arrancar no pasan por el puente; se
  le retiran al turno que **nace** con algo leído, pero no al que lo lee a mitad. «De casa»
  son la dueña del repositorio, la cuenta con la que omaBOT entra en esa forja y
  `OMABOT_TRUSTED_AUTHORS` o, sin esa lista, los colaboradores; si la forja no da ni la
  cuenta ni los colaboradores, hasta el PR del propio bot cuenta como de fuera.
  `notes_read` marca el turno con datos privados de la persona (sin contaminarlo como un
  texto de cualquiera); las cuentas de correo y agenda lo harán en el corte 3 de
  `docs/plan-cuentas-reales.md`.
- **Reinicio.** La cesión de terminal vive en memoria. Una caída brusca no
  garantiza recuperar actividad no sincronizada ni cerrar un proceso externo
  de terminal. El outbox prefiere no duplicar un envío ambiguo a prometer
  entrega exactamente una vez.
