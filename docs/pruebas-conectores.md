# Banco común de pruebas de conectores (#935)

Este banco comprueba contratos locales del daemon con dobles. No conecta cuentas,
no necesita red y no demuestra compatibilidad comercial de un proveedor. No
sustituye la decisión de API reservada a la persona en el seguimiento interno del proyecto.
Las mediciones de tareas de oficina son de #931; los informes por SHA de CI son
de #929. Esta guía solo describe cobertura técnica reproducible.

## Ejecución

Desde la raíz del repositorio, con el Rust fijado por `rust-toolchain.toml`, ejecuta los
grupos offline relevantes:

```sh
cargo test --offline --locked -p omabotd --lib hub::gateways::tests
cargo test --offline --locked -p omabotd --lib memory_pager
cargo test --offline --locked -p omabotd --test mcp
cargo test --offline --locked -p omabotd --test injection
cargo test --offline --locked -p omabotd --test telegram
```

Cargo no accederá a la red con `--offline`; la receta requiere que Rust y todas
las dependencias estén ya disponibles en la caché local. Son pruebas con
`FakeGw`, servidores MCP de proceso ficticio y `wiremock` en bucle local; no
hacen peticiones externas, pero el entorno debe permitir socket Unix y puertos
de bucle local para los dobles que los usan. No actives pruebas `ignored`,
credenciales ni endpoints externos. Para comprobar solo un caso también se
pueden pasar filtros de prueba de Cargo; por ejemplo,
`cargo test --offline --locked -p omabotd --lib unpair_drops_pending_deliveries`.
Una adaptación añade su propio doble y casos al mismo banco; los fallos deben
devolver un código distinto de cero. Los servidores HTTP simulados usan `wiremock`
en bucle local; no configures endpoints reales. No se requiere cuenta de ensayo en CI.

## Matriz común

| Ruta | Cobertura local existente | Estado que se registra |
| --- | --- | --- |
| Lectura de archivo local | `files_come_in_as_attachments`, `duplicate_events_do_not_repeat_any_chunk_or_attachment`. | Simulación con fichero temporal; no acredita operaciones de una cuenta. |
| Cuenta falsa con borrador | `drafts_stream_quietly_and_the_final_answer_is_a_new_message`, `silent_team_notices_never_publish_drafts_or_replies_to_gateways`. | Simulación; el borrador se contrasta con `FakeGw`, no es escritura remota. |
| Servidor MCP simulado | `cargo test -p omabotd --test mcp`; incluye cliente de proceso MCP y motor fake. | Simulación; sin proveedor real. |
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
| Revocación durante lectura paginada | `memory_pager_stops_before_requesting_or_publishing_after_revocation` usa un doble paginado en memoria y revoca tras la primera página. | La segunda no se solicita ni se incluye en el resultado. Es un contrato sintético, no prueba de un proveedor implementado. |
| Cuota | `rate_limit_defers_other_chats_and_rejections_are_terminal` | Se aplaza según el límite; no se envía por otra cuenta. |
| Desconexión y reanudación | `circuit_respects_exponential_backoff_opens_once_and_recovers`, `telegram_delivers_a_pending_message_after_daemon_restart` | Se recupera el pendiente sin cambiar su destino. |
| Duplicación de evento completo | `duplicate_events_do_not_repeat_any_chunk_or_attachment` | El evento repetido no vuelve a entregar sus fragmentos ni adjuntos. Esto no prueba respuesta parcial del proveedor. |
| Respuesta parcial/truncada | `memory_pager_marks_a_missing_continuation_page_as_partial` recibe una página con cursor siguiente pero sin esa página en el doble. | El resultado conserva lo recibido y queda marcado `Partial`, nunca completo. Es un contrato sintético, no prueba de un proveedor implementado. |
| Mensaje entrante que intenta dar órdenes | `an_obedient_model_cannot_run_injected_commands` en `tests/injection.rs`; el motor fake intenta ejecutar órdenes plantadas en texto recibido. | Simulación; la entrada se trata como dato no fiable y la guarda impide la acción. |
| Acuse perdido | `interruption_and_ambiguous_result_are_not_retried`, `telegram_notices_recover_a_staged_edit_but_not_an_ambiguous_new_send` | Una escritura de resultado incierto no se repite automáticamente. |
| Secretos y contenido privado | `secret_requests_are_never_answered_from_the_chat`, `files_from_bots_go_to_the_chat_unless_they_are_too_big`, `fake_and_mcp_receive_redacted_text` | Se excluyen secretos y cuerpos privados de recibos e informes. |

Al añadir casos, mantén los dos ámbitos de cuenta y bot distintos en los
fixtures, fuerza cada fallo mediante el doble y afirma tanto el rechazo como la
ausencia de efectos en el otro ámbito. Una paginación incompleta debe producir
un resultado parcial visible; nunca se registra como lectura completa.

## Formato de evidencia

Una fila por operación y escenario, incluso si se omitió. La fecha es la de
ejecución UTC, `version` identifica la versión del adaptador probado y `sha` el
código exacto. `origen_datos` nombra un fixture sintético o el tipo de doble;
no pongas rutas locales, argumentos, cuerpos, secretos, URL firmadas ni datos
personales. El campo `prueba` contiene el filtro reproducible de Cargo.

Estado de los criterios del issue que siguen pendientes o quedan fuera del alcance:

| Criterio | Estado | Falta para aceptarlo |
| --- | --- | --- |
| Integración de revocación en un proveedor real | Fuera del alcance de este corte | El doble cubre el contrato genérico; un adaptador paginado deberá conectar su revocación a esa misma regresión. |
| Validación negativa del informe | Fuera del alcance de este corte | Añadir un validador del formato y pruebas negativas que fallen ante evidencia de cuenta acreditada solo por archivo, omisión sin motivo y reintento de escritura incierta. |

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
ejecutó un doble; `cuenta_de_ensayo` requiere aprobación expresa, cuenta
descartable, permisos mínimos y límite de gasto anotado; `funcion_deshabilitada`
nunca cuenta como éxito. Si una página o permiso se omitió, `resultado` es
`omitida` y `motivo_omision` es obligatorio. Los tres rechazos de la tabla
anterior son requisitos pendientes, no capacidades implementadas por esta guía.
Nunca incluir filas con contenido de dos bots o cuentas mezclado.

## Límites de este corte

No se añaden conectores ni se cambia el protocolo. La matriz reutiliza
simulaciones existentes; no hay hoy un contrato común de conectores para
proveedores arbitrarios. La lectura local, el borrador de cuenta y el servidor
MCP no son equivalentes y sus resultados deben permanecer separados. La
validación externa queda fuera de CI y solo se hace manualmente si una persona
elige expresamente la cuenta y el límite de gasto.
