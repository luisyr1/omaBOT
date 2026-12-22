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

## Cobertura local por conector

La tabla recoge conectores cuyo contrato se prueba con un doble local. Los
nombres de pruebas y rutas son exactos. «No consta» significa que no encontré
una prueba que afirme ese criterio en el fichero indicado; no implica que el
código carezca de la propiedad. La prueba de `Debug` cubre únicamente los tipos
que inspecciona el caso. Ninguna fila acredita el comportamiento de una API,
SDK, cuenta o permiso real del proveedor.

| Conector (doble) | Operaciones cubiertas y prueba(s) | Permiso ausente y prueba | `Debug` saneado y prueba |
| --- | --- | --- | --- |
| ActiveCampaign (`MemoryActiveCampaign`) | Lecturas: `reads_require_grant_with_matching_scope` (`crates/omabotd/src/activecampaign_tests.rs`); borradores: `create_draft_is_idempotent_for_same_key_and_payload` (mismo fichero). | `grant_without_permission_is_denied_without_effect` (mismo fichero). | `debug_redacts_contact_and_campaign_content` (mismo fichero). |
| Asana (`MemoryAsana`) | Proyectos y tareas: `selected_scope_and_output_debug_hide_provider_ids` (`crates/omabotd/src/asana.rs`). | No consta un caso de permiso ausente; `grants_and_references_cannot_cross_selection` (mismo fichero) prueba alcance ajeno, que es distinto. | `project_and_task_debug_redact_content` (`crates/omabotd/src/asana.rs`). |
| Brevo (`MemoryBrevo`) | Listas/contactos y borradores: `lists_and_contacts_are_limited_to_the_selection`, `drafts_are_idempotent_and_bound_to_the_payload` (`crates/omabotd/src/brevo_tests.rs`). | `grants_are_instance_bound_and_authorizer_checks_permissions` (mismo fichero). | `debug_redacts_list_and_campaign_content` (mismo fichero). |
| Calendly (doble en memoria) | Sugerencias y borradores: `suggests_only_active_types_of_selected_brand_and_keeps_draft_local_on_revocation`; reconciliación: `reconciles_out_of_order_replays_and_cross_source_duplicates_but_flags_uncertain_links` (`crates/omabotd/src/calendly.rs`). | `suggest_requires_the_grant_for_that_operation` (mismo fichero). | `debug_redacts_sentinel_values_from_sensitive_types` (mismo fichero). |
| Dropbox (`InMemoryDropbox`) | Lista y lectura: `lista_y_lee_solo_la_seleccion_de_la_cuenta_indicada` (`crates/omabotd/src/dropbox.rs`). | `listing_without_permission_is_rejected_without_effects_or_debug_leaks` (mismo fichero); la lectura sin concesión registrada se prueba además con `un_archivo_local_no_acredita_lectura_sin_concesion_registrada`. | `debug_del_doble_no_vuelca_fixtures` (mismo fichero). |
| Google Calendar (catálogo local) | Lecturas y borradores: `reads_and_reseeding_are_idempotent_and_deterministic`, `draft_update_and_delete_are_local_and_idempotent` (`crates/omabotd/src/google_calendar.rs`). | `draft_update_and_delete_require_the_exact_operation` (mismo fichero). | `debug_redacts_sentinel_values_from_sensitive_types` (mismo fichero). |
| Intercom (`MemoryIntercom`) | No consta en `crates/omabotd/src/intercom.rs` una prueba de operación del doble; el módulo implementa `fetch` como fuente local. | No consta una prueba de permiso ausente en ese módulo. | `debug_redacts_conversation_content` (`crates/omabotd/src/intercom.rs`). |
| Mailchimp (`MemoryMailchimp`) | Lecturas de audiencias/contactos y borradores: `reads_only_selected_audiences_and_contacts`, `drafts_are_idempotent_and_bound_to_payload` (`crates/omabotd/src/mailchimp_contract_tests.rs`). | `rejections_have_no_effect` (mismo fichero). | `debug_hides_campaign_content_and_audience_names` (mismo fichero). |
| Mattermost (doble en memoria) | Lectura de canal y publicación: `read_and_post_permissions_are_independent_and_denials_have_no_effect` (`crates/omabotd/src/mattermost.rs`). | La misma prueba verifica por separado denegación de lectura y publicación. | `debug_output_never_contains_content_or_scope` (mismo fichero). |
| Microsoft To Do (`MemoryMicrosoftTodo`) | Lectura de listas y tareas: `reads_are_scoped_and_repeatable` (`crates/omabotd/src/microsoft_todo.rs`). | `foreign_grant_wrong_operation_and_other_list_fail_before_lookup` (mismo fichero). | `debug_redacts_sentinel_values_from_sensitive_types` (mismo fichero). |
| Pipedrive (`MemoryPipedrive`) | Búsqueda de persona: `person_lookup_without_read_permission_has_no_effect_and_debug_is_redacted` (`crates/omabotd/src/pipedrive.rs`). | La misma prueba verifica que la concesión sin lectura no consulta el doble. | La misma prueba comprueba `Debug` de `Person` y `PersonSeed`; `references_and_grants_have_redacted_debug_output` cubre referencias y concesiones (mismo fichero). |
| Shopify (`MemoryShopify`) | Lecturas de tienda, pedidos y productos: `authorizer_limits_reads_and_debug_redacts_buyer_and_campaign_data` (`crates/omabotd/src/shopify.rs`). | `product_read_without_product_permission_does_not_reach_the_source` (mismo fichero). | `authorizer_limits_reads_and_debug_redacts_buyer_and_campaign_data` (mismo fichero). |
| WooCommerce (`MemoryWooCommerce`) | Lecturas de pedidos y productos: `reads_are_limited_to_the_selection_with_explicit_currency` (`crates/omabotd/src/woocommerce/tests.rs`). | `missing_permission_is_rejected_before_lookup_and_debug_hides_amounts` (mismo fichero). | `debug_hides_references_buyer_and_content` (mismo fichero); la prueba anterior también afirma que se ocultan importes. |
| Zendesk (`MemoryZendesk`) | Listado/consulta de tickets, creación y comentario: `operations_need_their_own_permission_and_denials_have_no_effect` (`crates/omabotd/src/zendesk.rs`). | La misma prueba intenta operaciones sin su permiso correspondiente. | `debug_output_hides_personal_data_content_and_identifiers` (mismo fichero). |
| Zoho CRM (`MemoryZohoCrm`) | Lectura de contactos y oportunidades: `consumer_reads_only_with_registered_scoped_grant` (`crates/omabotd/src/zoho_crm_tests.rs`). | `insufficient_permissions_and_unauthorized_requests_have_no_effect` (mismo fichero). | `debug_of_read_records_hides_personal_and_business_fields` (mismo fichero). |
| Zoom (`MemoryZoom`) | Listado de metadatos de reuniones: `lists_only_selected_metadata_and_isolates_account_and_permission` (`crates/omabotd/src/zoom.rs`). | `authorized_client_rejects_grant_without_list_permission` (mismo fichero). | `authorized_client_revalidates_scope_and_redacts_debug` (mismo fichero). |

La fila describe contratos del doble local y no ensayos remotos. En particular,
no demuestra que la autorización de una cuenta real corresponda a esos permisos,
que la API del proveedor responda igual, ni que sus SDK o registros externos
saneen datos.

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
| Validación negativa del informe | Fuera del alcance de este corte | Añadir un validador del formato y pruebas negativas que fallen ante omisión sin motivo y reintento de escritura incierta. La regresión de Dropbox comprueba el rechazo al intentar usar un archivo local sin concesión registrada, pero no valida el informe completo. |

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
elige expresamente la cuenta y el límite de gasto. Las regresiones de WooCommerce
y Shopify solo cubren sus dobles locales y los tipos de esos contratos; no
prueban SDKs, APIs reales ni la redacción de logs ajenos a esos tipos.
