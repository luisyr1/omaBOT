# Banco común de pruebas de conectores (#935)

Este banco comprueba contratos locales del daemon con dobles. No conecta cuentas,
no necesita red y no demuestra compatibilidad comercial de un proveedor. No
sustituye la decisión de API reservada a la persona en el seguimiento interno del proyecto.
Las mediciones de tareas de oficina son de #931; los informes por SHA de CI son
de #929. Esta guía solo describe cobertura técnica reproducible.

## Ejecución

Desde la raíz del repositorio, con el Rust fijado por `rust-toolchain.toml`:

```sh
cargo test --locked -p omabotd --lib hub::gateways::tests
cargo test --locked -p omabotd --test mcp
cargo test --locked -p omabotd --test telegram
```

Son pruebas con `FakeGw`, servidores MCP de proceso ficticio y `wiremock` en
bucle local. No hacen peticiones externas, pero el entorno debe permitir socket
Unix local y puertos de bucle local para los dobles que los usan. No actives
pruebas `ignored`, credenciales ni endpoints externos. Para comprobar
solo el contrato de un grupo también se pueden pasar filtros de prueba de Cargo.
Una adaptación añade su propio doble y casos al mismo banco; los fallos deben
devolver un código distinto de cero. No se requiere cuenta de ensayo en CI.

## Matriz común

| Ruta | Cobertura local existente | Estado que se registra |
| --- | --- | --- |
| Lectura de archivo local | Los casos de importación/adjuntos prueban límites y clasificación de archivos, pero no constituyen una API de proveedor. | Ejemplo cuando solo se enseña un archivo; simulación si el lector se ejecuta con archivo sintético. |
| Cuenta falsa con borrador | `drafts_stream_quietly_and_the_final_answer_is_a_new_message`, `silent_team_notices_never_publish_drafts_or_replies_to_gateways`. | Simulación; borrador local no equivale a escritura remota. |
| Servidor MCP simulado | `tests/mcp.rs`; servidores de proceso de prueba, sin proveedor real. | Simulación. |
| Operación no implementada o sin permiso | No se acredita como éxito; los tests de gateway fallan de forma cerrada ante remitente no emparejado y aprobación protegida. | Función deshabilitada u omitida con motivo. |

Al ampliar una matriz por proveedor, usar el mismo caso sintético para sus rutas
local, simulada y de ensayo. No inferir que leer un archivo verifica una
operación de cuenta. Las pruebas contra una cuenta de ensayo son un procedimiento
manual optativo, con cuenta elegida expresamente, permisos mínimos, límite de
gasto y datos descartables. No incluir tokens, cuerpos privados ni identificadores
reales en la evidencia.

## Casos de aislamiento y fallos

La batería de pasarelas incluye los casos reutilizables siguientes:

| Riesgo | Prueba de referencia | Invariante |
| --- | --- | --- |
| Dos cuentas y dos bots | `socket_rooms_need_explicit_pairing_and_a_matching_sender_and_mode`, `gateways_route_direct_bot_send_only_to_the_recipient_chat`, `every_gateway_message_identifies_its_bot_sender` | La cuenta/remitente y el destino del bot no se cruzan. |
| Permiso ausente | `unknown_senders_get_nothing_and_are_audited`, `protected_and_expired_approvals_fail_closed_even_with_a_signed_button` | No se procesa sin emparejamiento o aprobación vigente. |
| Revocación durante lectura paginada | No hay prueba que la cubra. `unpair_drops_pending_deliveries_even_if_the_chat_pairs_again` solo comprueba que se descartan entregas pendientes al desemparejar. | **Omitida** hasta añadir un doble paginado que revoque el permiso entre páginas y verifique que no se lee ni publica la siguiente. |
| Cuota | `rate_limit_defers_other_chats_and_rejections_are_terminal` | Se aplaza según el límite; no se envía por otra cuenta. |
| Desconexión y reanudación | `circuit_respects_exponential_backoff_opens_once_and_recovers`, `telegram_delivers_a_pending_message_after_daemon_restart` | Se recupera el pendiente sin cambiar su destino. |
| Duplicación de evento completo | `duplicate_events_do_not_repeat_any_chunk_or_attachment` | El evento repetido no vuelve a entregar sus fragmentos ni adjuntos. Esto no prueba respuesta parcial del proveedor. |
| Respuesta parcial del proveedor | No hay prueba que la cubra. | **Omitida** hasta añadir una respuesta paginada/truncada al doble y exigir estado parcial visible. |
| Mensaje entrante que intenta dar órdenes | No hay prueba que la cubra. `a_quoted_reply_reaches_the_bot_as_a_quote_block` solo verifica que se conserva el bloque citado. | **Omitida** hasta afirmar que las órdenes dentro del contenido externo se tratan como datos, no como instrucciones. |
| Acuse perdido | `interruption_and_ambiguous_result_are_not_retried`, `telegram_notices_recover_a_staged_edit_but_not_an_ambiguous_new_send` | Una escritura de resultado incierto no se repite automáticamente. |
| Secretos y contenido privado | `secret_requests_are_never_answered_from_the_chat`, `files_from_bots_go_to_the_chat_unless_they_are_too_big` | Se excluyen secretos y cargas privadas del canal/informe. |

Al añadir casos, mantén los dos ámbitos de cuenta y bot distintos en los
fixtures, fuerza cada fallo mediante el doble y afirma tanto el rechazo como la
ausencia de efectos en el otro ámbito. Una paginación incompleta debe producir
un resultado parcial visible; nunca se registra como lectura completa.

## Formato de evidencia

Una fila por operación y escenario, incluso si se omitió. Mantén el informe
sanitizado: valores sintéticos, sin argumentos, cuerpos, secretos, URL firmadas,
rutas privadas o datos personales.

```yaml
version: "versión probada o SHA"
proveedor: "identificador estable; ficticio si es un doble"
ruta: "archivo_local | cuenta_falsa | servidor_mcp"
operacion: "identificador de operación"
tipo_cuenta: "ninguna | falsa | ensayo"
fecha: "AAAA-MM-DD"
origen_datos: "fixture sintético identificado"
resultado: "superada | fallida | omitida"
motivo_omision: null
clasificacion: "ejemplo | simulacion | cuenta_de_ensayo | funcion_deshabilitada"
sha: "SHA del código probado"
prueba: "filtro reproducible"
nota_saneada: "sin cuerpos ni valores sensibles"
```

`ejemplo` solo acredita contenido de muestra; `simulacion` acredita que se
ejecutó un doble; `cuenta_de_ensayo` requiere anotar manualmente el entorno
controlado y el presupuesto; `funcion_deshabilitada` nunca cuenta como éxito.
Si una página o permiso se omitió, `resultado` es `omitida` y
`motivo_omision` es obligatorio. Una operación marcada verificada solo por un
archivo, una omisión silenciosa o la repetición de una escritura incierta es un
fallo del banco.

## Límites de este corte

No se añaden conectores ni se cambia el protocolo. La matriz reutiliza
simulaciones existentes; no hay hoy un contrato común de conectores para
proveedores arbitrarios. La lectura local, el borrador de cuenta y el servidor
MCP no son equivalentes y sus resultados deben permanecer separados. La
validación externa queda fuera de CI y solo se hace manualmente si una persona
elige expresamente la cuenta y el límite de gasto.
