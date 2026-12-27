# Conectores locales: qué funciona hoy

Esta guía distingue los adaptadores que hablan con un servicio real de las
lecturas de archivos locales y de los contratos de prueba. Un módulo o un
doble en memoria no significa que exista una integración con el proveedor.

## Adaptadores reales

| Conector | Qué hace hoy | Qué no hace | Implementación |
| --- | --- | --- | --- |
| Telegram | Recibe actualizaciones y envía mensajes mediante la pasarela configurada. | No sustituye la autorización y el emparejamiento locales. | `crates/omabotd/src/gateway/telegram.rs`, `crates/omabotd/src/hub/gateways.rs` |
| Slack y Discord | Pasarelas que reciben mensajes y envían respuestas usando sus servicios. | No convierten los dobles de otras plataformas en integraciones. | `crates/omabotd/src/gateway/slack.rs`, `crates/omabotd/src/gateway/discord.rs` |
| Forjas GitHub, Gitea y GitLab | Consultan y actualizan issues, revisiones y PR mediante sus adaptadores. | No son conectores de archivos ni de calendarios. | `crates/omabot-forge/src/` |
| ntfy | Hace un HTTP POST al servidor y tema configurados cuando queda una aprobación pendiente o un PR pasa a listo. Requiere `OMABOT_NTFY_SERVER` y `OMABOT_NTFY_TOPIC`. | Envía solo el aviso genérico; no incluye el contenido de la aprobación, tarea, bot, repositorio, identificadores ni enlaces. No recibe mensajes ni gestiona aprobaciones o PR. | `crates/omabotd/src/ntfy.rs`; se llama desde `crates/omabotd/src/hub.rs` y `crates/omabotd/src/hub/review.rs` |

## Lectura local de archivos

| Conector o formato | Qué hace hoy | Qué no hace | Implementación |
| --- | --- | --- | --- |
| vCard | Lee contactos de un archivo vCard local aportado. | No consulta un servicio de contactos ni sincroniza cambios. | `crates/omabotd/src/vcard_local.rs` |
| Notas Markdown | Lee bloques enlazados dentro de la bóveda local configurada. | No accede a una API remota ni edita las notas. | `crates/omabotd/src/tools/local_notes.rs` |
| Archivos de la biblioteca | Resuelve y lee archivos locales permitidos de la biblioteca. | No es un adaptador de Box, Dropbox o OneDrive. | `crates/omabotd/src/tools/files.rs`, `crates/omabotd/src/hub/library.rs` |
| CSV de Holded, Quipu y Odoo | Interpreta exportaciones CSV locales para conciliación y validación. | No inicia sesión en esos servicios ni descarga o modifica datos. | `crates/omabot-proto/src/holded_csv.rs`, `quipu_csv.rs`, `odoo_csv.rs`; `crates/omabot-cli/src/local_csv.rs` |

### Contactos para un borrador local (#965)

| Fuente | Plataforma y requisitos | Estado |
| --- | --- | --- |
| vCard aportada | En cualquier sistema con el lector local, aportar un archivo UTF-8 vCard 3.0 o 4.0 de hasta 5 MiB. Elegir cuenta de agenda, fichas permitidas y dirección por índice. | Lectura local. «iCloud declarado», «otra procedencia» u origen desconocido según lo indicado por la persona. El archivo no acredita la cuenta. |
| Libreta remota CardDAV | Para cada proveedor y sistema, verificar el acceso autorizado a la libreta con una cuenta de ensayo, el método de autenticación admitido, la custodia en el llavero y la revocación. Para iCloud queda pendiente comprobar el [acceso de terceros](https://support.apple.com/es-es/121539). | No disponible. Sin cliente de red ni credenciales. |
| [Contacts de Apple](https://developer.apple.com/documentation/contacts) | En macOS e iOS, verificar por separado la integración nativa, el permiso del sistema, la selección limitada a fichas concretas, el origen de la libreta y la revocación. No se presupone que una ficha local sea de iCloud. | No disponible. Sin adaptador en plataformas Apple ni acceso desde Linux o Windows. |

Antes, la prueba de cambio de correo alteraba una ficha privada en memoria. Ahora,
al volver a aportar el archivo, el consumidor debe llamar a `ContactAccess::refresh`
con la misma fuente y cuenta y las referencias permitidas del nuevo archivo.
La actualización reemplaza la vista completa de esa agenda. Solo mantiene fichas
autorizadas en ambas lecturas con UID único en cada archivo. Si faltan identificadores,
hay ambigüedad o se detectan errores de análisis, se exige una nueva concesión para
las fichas que no se puedan vincular. Un error de cuenta o fuente rechaza la operación.
No se vigilan cambios en disco.

Cambiar el nombre, las direcciones o su orden invalida la elección de esa ficha,
incluso si después se recuperan los valores anteriores. «Para» permanece intacto
hasta que se elija explícitamente otra dirección. Cancelar conserva el borrador.
`consume_contact_approval` comprueba el borrador exacto, la elección esperada, el
permiso vigente y la dirección en su posición antes de consumir una vez la revisión
local. Una petición anterior de otra ficha con la misma dirección no la consume.
No hay envío, sincronización de agenda ni consentimiento de marketing.
La elección para el modelo se limita al nombre, dirección elegida y etiqueta de fuente.
El lector descarta notas, teléfonos y fotos.

Las pruebas usan fichas ficticias. Queda pendiente registrar en #935 la validación
por plataforma con cuentas de ensayo tras #907 y #533. El envío depende de #908 y #912.

## Contratos locales y dobles de prueba

Estos módulos modelan operaciones y permisos con datos en memoria. Sirven para
probar contratos locales; no autentican contra el proveedor, no hacen llamadas
de red y no demuestran compatibilidad con sus API.

| Servicio | Qué modela hoy | Qué falta para una integración real | Implementación |
| --- | --- | --- | --- |
| Google Calendar | Lectura, disponibilidad y borradores locales de eventos ficticios. | API, OAuth, transporte y credenciales. | `crates/omabotd/src/google_calendar.rs`, `docs/google-calendar-local.md` |
| Microsoft To Do | Lectura de listas y tareas ficticias. | API, OAuth, red y credenciales. | `crates/omabotd/src/microsoft_todo.rs`, `docs/microsoft-todo-local.md` |
| Airtable | Contrato de lectura y propuestas sobre un doble. | API real y escrituras remotas. | `crates/omabot-proto/src/airtable.rs`, `docs/airtable-lectura-local.md` |
| Box | Lectura de archivos seleccionados en el doble. | API, autenticación y transporte. | `crates/omabot-proto/src/box_files.rs`, `docs/box-lectura-local.md` |
| Dropbox | Selección, listado y lectura simulados. | API, OAuth y credenciales. | `crates/omabotd/src/dropbox.rs`, `docs/dropbox-local.md` |
| Google Drive | Lectura de archivos seleccionados en el doble de la app. | API, OAuth, transporte y credenciales. | `apps/desktop/src/lib/google-drive-local.ts`, `docs/google-drive-lectura-local.md` |
| Nextcloud y OneDrive | Contratos locales de lectura de archivos. | Adaptadores, autenticación y llamadas remotas. | `crates/omabot-proto/src/nextcloud.rs`, `onedrive.rs`; `docs/nextcloud-lectura-local.md`, `docs/onedrive-local.md` |
| HubSpot | Lectura de empresas y oportunidades sintéticas. | Cliente, API, OAuth y herramientas del daemon. | `crates/omabot-proto/src/hubspot.rs`, `docs/hubspot-lectura-local.md` |
| Salesforce | Contrato preparatorio con datos locales. | API, credenciales y red. | `crates/omabot-proto/src/salesforce.rs`, `docs/salesforce-local.md` |
| Zendesk, Zoom, Mattermost y Microsoft Teams | Contratos locales con dobles o preparación de permisos; Teams no tiene transporte. | Adaptadores de proveedor y validación contra sus servicios. | `crates/omabotd/src/zendesk.rs`, `zoom.rs`, `mattermost.rs`, `gateway/teams_contract.rs`; `docs/zendesk-local.md`, `zoom-local.md`, `mattermost-local.md`, `teams-local.md` |
| Jira Service Management | Contrato local de lectura de tickets con doble. | API, OAuth y llamadas remotas. | `crates/omabot-proto/src/jira_service_management.rs`, `docs/jira-service-management-local.md` |
| Jira y Linear (ticketing) | Modela propuestas de incidencias y valida permisos localmente. | Transporte y autenticación con esos servicios. | `crates/omabotd/src/ticketing.rs` |
| Todoist | Contrato de tareas local respaldado por un doble. | Integración y sincronización con Todoist. | `crates/omabotd/src/todoist.rs` |
| Asana, ClickUp y Calendly | Modelan lectura o selección local de proyectos, tareas o citas, según el contrato. | API, red, OAuth y credenciales del proveedor. | `crates/omabotd/src/asana.rs`, `clickup.rs`, `calendly.rs`; `docs/asana-sintetico.md`, `clickup-local.md`, `calendly-local.md` |
| Pipedrive y Zoho CRM | Contratos locales de lectura de CRM. | API y sincronización remota. | `crates/omabotd/src/pipedrive.rs`, `zoho_crm.rs` |
| ActiveCampaign, Mailchimp, Brevo, Intercom y Freshdesk | Contratos locales para contactos, campañas, conversaciones o tickets; Brevo limita campañas a borradores. | Transporte, API y credenciales reales; Brevo tampoco envía campañas. | `crates/omabotd/src/activecampaign.rs`, `mailchimp.rs`, `brevo.rs`, `intercom.rs`, `freshdesk.rs` |
| Shopify y WooCommerce | Modelan lecturas de tienda y pedidos con datos locales. | Conexión con una tienda, API y escrituras remotas. | `crates/omabotd/src/shopify.rs`, `woocommerce.rs` |
| Signal y WhatsApp | El contrato local de Signal usa un doble; WhatsApp queda fuera. | No ejecuta `signal-cli` ni conecta a Signal o WhatsApp. | `crates/omabotd/src/signal.rs`, `docs/signal-whatsapp.md` |
| Correo IMAP/SMTP | Define tipos y el contrato para un futuro transporte. | No abre conexiones ni envía correo. | `crates/omabotd/src/email.rs` |

## Capacidades sin adaptador de proveedor

Los documentos de preparación de Calendly, ClickUp, Salesforce, Zoom, Zendesk,
Teams y otros servicios describen límites o propuestas locales; no prueban
acceso a sus API. Salvo las funciones concretas descritas en la tabla de
adaptadores reales (incluidos los avisos genéricos de ntfy), no se debe asumir
que hay sincronización, OAuth, escritura remota ni credenciales configurables
para cada servicio.

La lista anterior incluye los conectores con código o documentación específica
en esta base. Los módulos de `crates/omabotd/src/` con nombres de servicios
pueden implementar contratos locales; comprueba su descripción y sus pruebas
antes de presentarlos como adaptadores reales.

El camino para pasar de estos contratos a cuentas reales de Google, Microsoft 365,
Notion y HubSpot está en el [plan de cuentas reales](plan-cuentas-reales.md).
