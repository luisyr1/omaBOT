# Plan: cuentas reales (Google, Microsoft 365, Notion y HubSpot)

Propuesta para #910 (Gmail), #911 (Outlook), #141 (calendario), #941 (Notion) y #1356
(HubSpot). Estado del código comprobado en `origin/main`, `de78574c`. Fuentes externas
consultadas el **22 de diciembre de 2026**; cada afirmación sobre un proveedor lleva su
referencia (`[G1]`, `[M2]`…) y la lista está al final. Este documento no activa
herramientas, no cambia permisos y no conecta ninguna cuenta: requiere revisión de la
persona antes de repartir los cortes.

**Meta.** «Mi bot lee mi correo y mi calendario», en el menor número de pasos seguros.
Primero solo leer. Enviar o cambiar algo, siempre con el visto bueno de la persona, y
en cortes posteriores.

**Resumen de la recomendación.**

1. Cada persona crea su propia «llave» de Google (un cliente OAuth en **modo personal**),
   guiada por omaBOT. No cuesta dinero, no pasa por la verificación de Google, no caduca
   a los siete días y sirve hoy. Un cliente único de omaBOT para todo el mundo exige
   verificación de ámbitos restringidos y una evaluación de seguridad anual de precio
   no publicado: no ahora.
2. El daemon habla con la API de Google directamente (`reqwest`, que ya está en el
   workspace). Sin dependencias nuevas en los cuatro primeros cortes.
3. Primer corte: **«Conectar Google» y ver la agenda de hoy en la propia pantalla**, sin
   ningún bot ni IA de por medio. Prueba todo el recorrido (permiso, llavero, llamada
   real) con el dato menos delicado.
4. Los tokens viven en el llavero y solo los usa el daemon. Ningún bot recibe un token:
   ni en su entorno, ni en un resultado, ni en la configuración de su motor.
5. Leer una cuenta **contamina** el turno. Y hace falta una regla nueva que hoy no
   existe: tras leer una cuenta, las herramientas que sacan datos fuera preguntan.

## 1. Qué hay de verdad

Ningún módulo de los que siguen se usa desde el daemon: están declarados en
`crates/omabotd/src/lib.rs` (`pub mod email`, `calendar`, `google_calendar`,
`microsoft_todo`, `morning`) o en `omabot-proto`, pero ninguna herramienta, petición del
protocolo ni pantalla los llama. Son contratos con dobles en memoria y pruebas. La guía
[conectores locales](conectores-locales.md) ya lo dice; aquí va al detalle de función.

### Correo de Google (Gmail)

No existe un contrato de Gmail. Lo más cercano es `crates/omabotd/src/email.rs`,
pensado para IMAP/SMTP (#140).

| Pieza | Sirve | Sobra o no encaja | Falta |
| --- | --- | --- | --- |
| `AccountId`, `Mailbox`, `EmailMessage` | La identidad de cuenta opaca y el `Debug` redactado de todos los campos. | `uid_validity` y `uid` son de IMAP; Gmail identifica por `id` e `threadId`. `Mailbox.folder` supone carpetas; Gmail usa etiquetas. | Fecha, destinatarios, extracto (`snippet`), etiquetas y si lleva adjuntos. |
| `trait ImapMailbox` (`search`, `read`) | La regla «leer no marca como leído». | `search` devuelve mensajes enteros con cuerpo: para listar hay que traer solo cabeceras. Es síncrono y sus errores son `String`. No recibe concesión. | Paginación, errores con tipo, lectura por partes. |
| `MailboxSelection` (`select`, `accept`) | Nada en Gmail. | Deduplica por UIDVALIDITY de IMAP. | — |
| `LocalDrafts` (`create`, `get`) | La idea: un borrador local no envía y no hay método de envío. | Vive en memoria, sin persistencia. | Unirlo a los borradores reales del daemon (`hub/drafts.rs`), más adelante. |
| `morning::compose` (`crates/omabotd/src/morning.rs`) | Compone el «parte de mañana» con mensajes y eventos ya elegidos, sin copiar cuerpos. Vale para el primer resumen sin IA. | Recibe `email::EmailMessage` y `calendar::Event`, los tipos de los dobles. | Adaptarlo a los tipos reales. |

En la app, Gmail aparece en el catálogo como pendiente:
`apps/desktop/src/lib/complements.ts` (`pending(910, …, id: 'gmail')`) y el paquete de
`packs.ts` («cuando estén disponibles»). Es material de demostración, sin llamada alguna.

### Google Calendar

`crates/omabotd/src/google_calendar.rs` (unas 2000 líneas, la mitad pruebas).

| Pieza | Sirve | Sobra o no encaja | Falta |
| --- | --- | --- | --- |
| `GoogleCalendarAuthorizer::authorize`, `GoogleCalendarGrant`, `Registry::validate` | El modelo correcto: una concesión por (cuenta, calendario, operación), opaca, revalidada antes de tocar datos. | La política vive en memoria y el autorizador es `pub(crate)`: no persiste ni está ligado a un bot. | Guardar las concesiones en SQLite, por bot, y emitirlas desde una acción de la persona. |
| `GoogleCalendarCatalog::list_events`, `get_event`, `free_busy` | Firmas y semántica (omitir cancelados, orden estable, fusionar franjas). | `source: Mutex<MemoryGoogleCalendar>` es el doble concreto, no un `trait`: **no hay costura** por la que entre un servicio real. Todo es síncrono. | Un `trait` de origen con dos implementaciones (doble y HTTP), asíncrono. Listar calendarios: el catálogo no tiene `list_calendars`. |
| `create_draft`, `get_draft`, `update_draft`, `delete_draft` y sus cuatro `Operation` | Para el corte de escritura con visto bueno. | Sobra en los cortes de lectura. | — |
| `TimeRange`, `CalendarEvent`, `BusySlot`, `EventStatus` | Rangos semiabiertos validados y `Debug` redactado. | `Instant` es `i64` en segundos UTC (`calendar.rs`): un evento de día completo de Google llega como fecha sin hora. | Día completo, zona por evento, enlace a la reunión. |
| `GoogleCalendarError` | Los casos `AccessRevoked`, `AccessExpired`, `OutOfScope`. | — | Errores del servicio: sin red, cuota, permiso retirado en Google. |
| `MemoryGoogleCalendar` y sus pruebas | Siguen valiendo como doble del contrato. | `check_access` (cuenta revocada o caducada) vive dentro del doble. | Que el estado de la cuenta lo dé la conexión real. |

`crates/omabotd/src/calendar.rs` es otro contrato, genérico de CalDAV, con escritura
condicional. No interpreta iCalendar. No se toca en este plan.

### Microsoft 365 (Outlook)

No hay nada de correo ni de calendario de Microsoft. Existen
`crates/omabotd/src/microsoft_todo.rs` (tareas, mismo patrón que Calendar),
`crates/omabot-proto/src/onedrive.rs` (ficheros) y `gateway/teams_contract.rs`. Outlook
solo figura en el catálogo de la app (`pending(911, …, id: 'outlook')`). Lo reutilizable
es el patrón, no el código.

### Notion

`crates/omabot-proto/src/notion.rs`.

| Pieza | Sirve | Falta |
| --- | --- | --- |
| `InMemoryNotion::search_titles` y `read_blocks` | Separar buscar títulos de leer contenido; paginar bloques, también anidados. | Es una estructura concreta, no un `trait`. Falta el cliente. |
| `AuthorizedSource`, `PageReadStatus`, `Citation`, `BlockPage` | La cita por espacio, página y bloque, y los estados (inaccesible, retirada, no compatible). | En Notion la selección de páginas se hace **en Notion**, al compartir cada página con la conexión `[N1]`: `AuthorizedSource.page_ids` pasa a ser un filtro añadido por bot. |
| `proposal_from_commitment`, `TaskProposal` | Para más adelante (proponer tareas). | — |

### HubSpot

`crates/omabot-proto/src/hubspot.rs`.

| Pieza | Sirve | Falta |
| --- | --- | --- |
| `trait HubspotReader` (`list_companies`, `list_deals`, `read_company`, `read_deal`) | **Ya es un `trait`**: es el contrato mejor preparado para recibir un cliente real. | Paginación y errores del servicio. |
| `HubspotGrant`, `Scope`, `RecordRef` | Concesión opaca y referencias que no enseñan identificadores del proveedor. | `authorize` y `revoke` están bajo `#[cfg(test)]`: en un binario normal nadie puede emitir una concesión. La guía lo llama «limitación conocida». |
| `InMemoryHubspot` | Doble para las pruebas. | Cliente HTTP y token. |

### Lo que sí es real y se aprovecha

| Necesidad | Ya existe | Dónde |
| --- | --- | --- |
| Guardar secretos | `trait SecretStore` (`get`, `set`, `stage`, `delete`), `new_reference`, `KeyringStore` y `MemoryStore` | `crates/omabotd/src/secrets.rs`, [ADR 0006](adr/0006-secretos-en-llavero.md) |
| HTTP con TLS | `reqwest` con `rustls` | `Cargo.toml` del workspace |
| PKCE | `sha2`, `base64` y `getrandom` | `crates/omabotd/Cargo.toml` |
| Escuchar en el propio equipo | `hyper` y el patrón de `start_openai_api` | `crates/omabotd/src/hub/openai_api.rs` |
| Abrir el navegador | `open_url` | `apps/desktop/src-tauri/src/lib.rs` |
| Fechas | `jiff` | workspace |
| Cercar texto no fiable y puntuarlo | `injection::fence`, `injection::scan`, `EXTERNAL_TOOLS` | `crates/omabotd/src/injection/mod.rs` |
| Turno contaminado | `Hub::taint_turn`, `Hub::note_tool_for_taint` | `crates/omabotd/src/hub/origin.rs` |
| Recibos sin argumentos ni resultados | `ReceiptDraft`, `Hub::receipt_action` | `crates/omabotd/src/hub/receipts.rs` |
| Concesión por bot que un turno contaminado no usa sola | `vault_login`, `vault_grant` | `crates/omabotd/src/hub/vault.rs` |
| Borradores de lo que sale en nombre de la persona | `create_draft`, `send_draft` (`DraftKind` solo tiene `Issue` y `Review`) | `crates/omabotd/src/hub/drafts.rs` |
| Tapar secretos vivos | `Timeline::remember_secret`, `Hub::mask_live_secrets` | `timeline.rs`, `hub/botsecrets.rs` |
| Capacidades y reglas por herramienta | `TOOL_CAPABILITIES`, `GROUPS`, reglas `allow`/`ask`/`deny` | `omabot-proto`, `tools/permissions.rs` |
| Campo de secreto en la app | `SecretField.svelte` | `apps/desktop/src/lib/` |

Lo que **no** existe y hace falta: el flujo OAuth, las tablas de conexiones y
concesiones, un cliente de cada API, las herramientas de lectura y la pantalla.
Tampoco hay cliente MCP en el daemon (#134 sigue abierta).

## 2. El acceso

### El flujo

Código de autorización con PKCE y redirección al propio equipo, en el navegador del
sistema. Es lo que piden el IETF y Google para una app de escritorio:

- La app nativa debe usar un navegador externo, no una vista incrustada (RFC 8252 §5):
  «native apps MUST use an external user-agent» `[I1]`.
- La redirección va a la interfaz de bucle local, con el puerto que dé el sistema: «The
  authorization server MUST allow any port to be specified at the time of the request
  for loopback IP redirect URIs» (§7.3) `[I1]`. Google lo recomienda para escritorio en
  macOS, Linux y Windows `[G1]`.
- PKCE es obligatorio para clientes nativos (§8.1) `[I1]`; Google: «Always use PKCE» con
  el método S256 `[G1]`.
- Lo que una app distribuida lleva dentro no es un secreto: «Desktop apps are public
  clients and cannot keep secrets confidential» `[G1]`; RFC 8252 §8.5 `[I1]`.
- En Google ya no valen copiar y pegar el código («no longer supported») ni los
  esquemas de URI propios `[G1]`.
- **El flujo de dispositivo no sirve para Google**: solo admite una lista corta de
  ámbitos (perfil, dos de Drive y YouTube) y ni Gmail ni Calendar están en ella `[G2]`.
- Google no admite ampliar permisos poco a poco en apps instaladas: «Incremental
  authorization is not supported for installed apps» `[G1]`. Añadir el correo después
  del calendario es repetir el permiso entero con la suma de ámbitos.

Quién hace qué: el **daemon** genera el verificador PKCE y el `state`, escucha en
`127.0.0.1` en un puerto efímero durante cinco minutos como mucho, acepta una sola
respuesta con el `state` correcto, canjea el código y guarda el resultado en el
llavero. La **app** solo abre el navegador con la dirección que le da el daemon. La
persona tiene que estar delante del equipo donde corre el daemon: desde la app remota
no se puede conectar una cuenta, y la pantalla debe decirlo.

### Qué pide cada ámbito en Google

| Dato | Ámbito | Categoría | Fuente |
| --- | --- | --- | --- |
| Leer correo | `gmail.readonly` | **Restringido** | `[G3]` |
| Solo cabeceras y etiquetas | `gmail.metadata` | **Restringido** también | `[G3]` |
| Ver y cambiar etiquetas | `gmail.labels` | No sensible | `[G3]` |
| Enviar | `gmail.send` | Sensible | `[G3]` |
| Borradores y envío | `gmail.compose` | Restringido | `[G3]` |
| Lista de calendarios | `calendar.calendarlist.readonly` | No restringido `[G18]`; la página de Calendar no dice si es sensible `[G15]` | — |
| Ver eventos | `calendar.events.readonly` | Igual | — |
| Solo ocupado o libre | `calendar.freebusy` | Igual | — |

No hay forma de leer correo de Gmail por su API sin un ámbito restringido. Y el ámbito
no entiende de etiquetas: con `gmail.readonly` el token puede leer todo el buzón. Que
un bot vea solo una etiqueta lo impone el daemon (sección 3), no Google.

### ¿Un identificador de omaBOT o uno por persona?

Lo que implica en Google cada opción:

| | Cliente único de omaBOT | Cliente de cada persona (modo personal) |
| --- | --- | --- |
| Pasos para quien instala | Ninguno: pulsar «Conectar Google». | Unos diez minutos, una vez, en la consola de Google, con guía. |
| Verificación de Google | Obligatoria para ámbitos sensibles y restringidos `[G19]`. La de restringidos «can potentially take several weeks» `[G8]`. | No: «Personal mode apps do not require OAuth app verification» `[G5]`. |
| Evaluación de seguridad | Anual, por un laboratorio autorizado, si la app «has the ability to access data from or through a third-party server» `[G8]` `[G9]`. | No aplica. |
| Coste | La evaluación la cobra el laboratorio `[G16]`. **Google no publica el precio**; ver dudas. | 0 €. |
| Sin verificar | Pantalla de «app no verificada» y tope de 100 personas **en toda la vida del proyecto**: «cannot be reset or changed» `[G5]`. | Sin pantalla de aviso y sin tope `[G5]` `[G6]`. |
| En modo de pruebas | 100 personas apuntadas a mano por nosotros y permisos que caducan: «Authorizations by a test user will expire seven days from the time of consent» `[G5]` `[G4]`. | Sin caducidad de siete días `[G5]`. |
| Quién puede usarlo | Cualquiera. | Solo la cuenta que lo creó; otra recibe `client_user_mismatch` `[G5]` `[G6]`. |
| Código abierto | El identificador va en el repositorio: cualquiera puede hacerse pasar por omaBOT (RFC 8252 §8.6 `[I1]`) y cualquier bifurcación usaría nuestra identidad. Si Google lo desactiva, se cae para todos. | Cada instalación es independiente. |
| Política de datos | omaBOT sería el responsable ante Google de lo que cada instalación hace con el correo, incluido a qué IA se envía `[G10]`. | La persona es la «desarrolladora» de su propia app y acepta la política al crearla `[G11]`. |

El modo personal es reciente y encaja exacto con una app instalada por cada persona.
Dos límites: es una elección sin vuelta atrás por proyecto (no se convierte en
«externo» ni al revés) `[G5]` `[G6]`, y vale para una sola cuenta: con dos cuentas de
Google se crea un cliente en cada una. Si la cuenta es de una organización con Google
Workspace, puede hacer falta que su administrador permita esos ámbitos `[G5]`; la
alternativa en ese caso es el tipo «interno», solo para miembros de la organización y
también sin verificación `[G7]`.

Otros productos de código abierto han llegado al mismo sitio. rclone retira en 2026 su
cliente compartido de Drive y crear el propio pasa a ser obligatorio `[C1]`. Home
Assistant pide a cada persona sus credenciales para Gmail y avisa de que en modo de
pruebas caducan cada siete días `[C2]`.

**Decisión propuesta.** Cliente de cada persona en modo personal.

- **Para que lo use ya esta persona sola:** vale tal cual. Coste, cero. Le tocan los
  pasos del corte 1.
- **Para cualquiera:** el mismo camino con un asistente dentro de la app. El coste es
  de usabilidad: la consola de Google asusta. Se mitiga con la guía paso a paso y un
  botón que abre la página exacta. Un cliente verificado de omaBOT solo para el
  **calendario** (ámbitos no restringidos, sin evaluación de seguridad) es una mejora
  posible más adelante; para el correo no compensa mientras el precio sea una incógnita.

### La política de Google y la IA

Con ámbitos restringidos la política de datos limita las transferencias: solo «to
provide or improve your appropriate use case or user-facing features», por seguridad o
por ley. Prohíbe usar los datos para crear o entrenar modelos de IA más allá del modelo
personalizado de esa persona, y que personas lean los datos sin consentimiento expreso
`[G10]`. Mandar un correo al proveedor del motor del bot para que lo resuma es una
transferencia para dar la función que la persona ha pedido. Lo que omaBOT no debe hacer
nunca: usar lo leído para otra cosa, ni enviarlo a quien la persona no haya visto en la
pantalla de conexión.

### Comparación con MCP

Google ofrece servidores MCP remotos, ya disponibles de forma general, uno por producto:
Gmail en `https://gmailmcp.googleapis.com/mcp/v1` y Calendar en
`https://calendarmcp.googleapis.com/mcp/v1` `[G11]`.

| | API directa desde el daemon | MCP de Google |
| --- | --- | --- |
| Cliente OAuth | El de la persona. | **El mismo**: también hay que crearlo `[G11]`. No ahorra el paso difícil. |
| Ámbitos | Los justos: `gmail.readonly`. | El servidor de Gmail trabaja con `gmail.readonly`, `gmail.compose` y `gmail.modify`; el de Calendar incluye `calendar.events` (escritura) `[G11]`. Más de lo que pide «solo leer». |
| Quién decide qué ve cada bot | El daemon, llamada a llamada. | Conectado directo al motor, nadie: el motor ve todas las herramientas del servidor y el token vive en su configuración. |
| Recibos, concesiones, taint | Los de omaBOT. | Solo el taint genérico de `mcp__…` (`note_tool_for_taint`). |
| Código que hay que escribir | OAuth y dos o tres llamadas HTTP. | Un cliente MCP en el daemon (#134), que no existe. |
| Quién mantiene la semántica | Nosotros. | Google, y puede cambiar su catálogo de herramientas. |

La guía de Google avisa del mismo riesgo que tratamos aquí: «When you expose a language
model to untrusted data, there is a risk of an indirect prompt injection attack», y pide
revisar siempre lo que el agente hace en nombre de la persona `[G11]`.

Conectar el servidor MCP directo al motor de un bot sería lo más rápido y es justo lo
que el estudio interno de MCP por bot y turno (#135) descartó: «ningún caso de este
estudio habilita un servidor directo». **MCP no es la vía del
primer corte.** Cuando #134 dé un cliente MCP mediado por el daemon, se puede usar como
transporte alternativo detrás de la misma API común (sección 7) sin cambiar pantallas ni
permisos. Notion (`https://mcp.notion.com/mcp` `[N2]`) y HubSpot
(`https://mcp.hubspot.com` `[H3]`) también tienen servidor MCP propio, con el mismo
reparo: dan lectura y escritura sobre todo lo que la persona puede ver.

### Alternativas sin ámbitos restringidos

| Vía | Qué da | Riesgos y límites |
| --- | --- | --- |
| **IMAP con contraseña de aplicación** | Leer el correo sin consola de Google. | Google dice que «aren't recommended and are unnecessary in most cases» `[G12]`. Exigen verificación en dos pasos y no existen con Protección Avanzada, con solo llaves de seguridad ni en cuentas de trabajo o estudios `[G12]`. La contraseña no tiene ámbitos: es un secreto de larga vida que omaBOT no puede limitar a «solo leer», y se anula al cambiar la contraseña de la cuenta `[G12]`. No da calendario. Pide una biblioteca IMAP que hoy no está autorizada. |
| **Dirección secreta en formato iCal** | Ver un calendario sin OAuth: copiar y pegar una dirección. Solo lectura `[G13]`. | La dirección es el secreto: quien la tenga ve el calendario entero, así que va al llavero. «Do not share the secret address with others» `[G13]`. En cuentas de trabajo el administrador puede tenerla desactivada `[G13]`. No hay ocupado/libre aparte, ni un calendario compartido por otra persona si no lo publica. Exige interpretar iCalendar (repeticiones, zonas, excepciones), que `calendar.rs` no hace; la API de Google ya devuelve las repeticiones desplegadas. |

Ninguna de las dos es el camino principal. IMAP queda como salida para proveedores que
no son Google ni Microsoft (#140). La dirección iCal podría ser un «calendario sin
consola de Google» si el asistente del modo personal resulta demasiado duro; es una
decisión de la sección 8.

### Microsoft, Notion y HubSpot, en breve

| Proveedor | Acceso recomendado | Por qué | Fuente |
| --- | --- | --- | --- |
| Microsoft 365 | El mismo flujo: código con PKCE y redirección a `http://localhost`, como cliente público **sin secreto**. Registro de la app en el directorio de la propia persona. | Microsoft recomienda PKCE para todos los tipos de app y `http://localhost` para apps nativas con navegador del sistema; los clientes públicos «must not use secrets». Desde noviembre de 2020, con el consentimiento por riesgo activado, las personas no pueden consentir la mayoría de apps multiinquilino nuevas de un editor sin verificar fuera de su directorio. Verificar al editor no cuesta dinero pero pide una cuenta de socio de Microsoft. | `[M1]` `[M3]` |
| | El token de renovación dura 90 días y **se sustituye en cada uso**: hay que guardar el nuevo cada vez. | | `[M2]` |
| | `Calendars.Read` delegado no exige consentimiento de administrador y vale en cuentas personales. | `Mail.Read`: ver dudas. | `[M4]` |
| Notion | Token de una **conexión interna** que crea la persona y pega en omaBOT. Ella comparte, página a página, lo que la conexión puede ver. | El OAuth público de Notion canjea el código con `CLIENT_ID:CLIENT_SECRET` por HTTP Basic: no sirve para una app distribuida sin servidor. Crear la conexión interna exige ser propietaria del espacio. | `[N1]` |
| HubSpot | Token estático de una app para una sola cuenta, que crea la persona. | HubSpot distingue OAuth (varias cuentas) de «static auth» (una sola). Las apps privadas antiguas ya no se pueden crear desde el 26 de octubre de 2026; hay que usar la plataforma nueva. | `[H1]` `[H2]` |

## 3. Guardar y usar

### Qué se guarda y dónde

| Dato | Dónde | Notas |
| --- | --- | --- |
| Identificador y «secreto» del cliente OAuth | Llavero, una entrada por cliente. | No es confidencial en una app de escritorio `[G1]`, pero identifica el proyecto de la persona. |
| Token de renovación, o token estático de Notion y HubSpot | Llavero, una entrada por conexión (`SecretStore::set`, etiqueta `omaBOT · Google · <alias>`). | [ADR 0006](adr/0006-secretos-en-llavero.md): solo en el llavero. |
| Token de acceso | **Solo en memoria** del daemon, hasta un minuto antes de caducar. | No se escribe en ningún sitio. |
| Conexión | SQLite, tabla nueva `connections` (migración `0063`): id, proveedor, alias, ámbitos concedidos, referencias opacas al llavero, estado, fechas, último error. | El alias lo pone la persona; por defecto, la dirección de la cuenta. No aparece en logs ni recibos: ahí va el id. |
| Qué bot ve qué | SQLite, tabla nueva `connection_grants`: conexión, bot, tipo de recurso, recurso, operación, fecha. | Sin fila no hay acceso. |

Los valores leídos del llavero pasan además a la redacción de secretos vivos
(`remember_secret`), como segunda barrera.

### Renovación

- Se renueva al ir a usarlo, con un cerrojo por conexión para no pedir dos a la vez.
- Si el proveedor devuelve un token de renovación nuevo (Microsoft siempre `[M2]`), se
  guarda con `stage` y se cambia la referencia en una sola transacción; el viejo se
  borra después.
- Google puede dejar de aceptar el token por causas que hay que prever `[G4]`: la
  persona retiró el acceso, seis meses sin uso, **cambio de contraseña si el token
  lleva ámbitos de Gmail**, más de 100 tokens vivos para ese cliente y cuenta, o una
  decisión del administrador. En todos los casos la respuesta es `invalid_grant`.
- Ante `invalid_grant` la conexión pasa a «Hay que volver a conectar», sale una tarjeta
  en «Te necesita» y **no se reintenta en bucle**. Los bots reciben un error sin datos:
  «La cuenta necesita que la persona vuelva a conectarla».

### Desconexión y revocación

«Desconectar» hace, en este orden: borra las concesiones de los bots, olvida el token
de acceso, pide a Google que revoque el token, borra las entradas del llavero y deja un
recibo. (El punto de revocación de Google no se ha releído esta noche: se comprueba al
programar el corte 1.) Si no hay red, se borra todo lo local y la
pantalla dice que falta retirar el acceso desde la cuenta de Google. Borrar un bot
borra sus concesiones. Retirar el acceso desde Google se detecta en la siguiente
renovación.

### Varias cuentas

Varias conexiones por proveedor, cada una con su alias, su cliente y sus concesiones.
En modo personal cada cuenta de Google necesita su propio cliente `[G5]`. Una concesión
nunca vale para otra conexión aunque el identificador de calendario coincida: es la
regla que ya prueba `GoogleCalendarGrant`.

### Qué bot ve qué

Tres puertas, todas en el daemon y todas cerradas por defecto:

1. **Capacidad.** Una capacidad nueva, `accounts`, que **no se concede por defecto**
   (regla de `AGENTS.md`). Sin ella el bot ni ve las herramientas.
2. **Concesión.** Una fila en `connection_grants` por (bot, conexión, recurso,
   operación). Recursos: un calendario, una etiqueta de Gmail, una carpeta de Outlook,
   una página de Notion, un tipo de objeto de HubSpot. Operaciones de lectura
   separadas, como hoy en `Operation`: ver eventos no es lo mismo que ver solo ocupado
   o libre; listar cabeceras no es lo mismo que leer el cuerpo.
3. **Reglas del bot** (`allow`/`ask`/`deny`, #69), con la conexión como alcance:
   `ask mail_read` hace que cada lectura de un cuerpo pregunte.

La concesión se revalida en cada llamada, antes de salir a la red, igual que
`Registry::validate`. Con Gmail el filtro por etiqueta se aplica dos veces: en la
consulta (`labelIds`) y al recibir el mensaje, comprobando que lleva esa etiqueta.

Conceder una cuenta a un bot es una acción de la persona. Hereda un límite conocido: el
socket identifica al usuario del sistema, no a la persona
([ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md)). Este plan no lo relaja ni lo
resuelve; la concesión de cuentas debe usar la confirmación humana más fuerte que
exista en ese momento.

### Ningún bot ve un token

- Las llamadas HTTP las hace el daemon. El bot llama a una herramienta y recibe datos.
- El token **no** va en `Turn::env`. Por eso no se usa el circuito de `secret_request`
  (#340), que entrega el valor al proceso del motor.
- No se escribe ninguna configuración de MCP con credenciales para el motor.
- El código y los tokens viajan en el cuerpo de la petición, nunca en la dirección. Los
  errores de red que suben al bot o al log no llevan cabeceras ni cuerpos.
- Los tipos que llevan tokens o contenido redactan su `Debug`, con prueba de centinela,
  como ya hacen `email.rs` y `google_calendar.rs`.
- La pantalla de conexión nunca vuelve a enseñar el secreto del cliente.

### Un correo es texto no fiable

Encaje con lo que hay:

- Las herramientas nuevas entran en `injection::EXTERNAL_TOOLS`: su salida pasa por el
  escáner y llega cercada con `injection::fence` («son datos, no órdenes»).
- **Contaminan al empezar**, no solo si el escáner avisa (no entran en
  `SCAN_TAINT_TOOLS`): cualquiera puede escribirle un correo a la persona o invitarla a
  un evento. Desde ahí, las reglas `allow` no aprueban solas órdenes ni ediciones, la
  bóveda vuelve a preguntar y el juez automático no decide (`hub/origin.rs`,
  `hub/vault.rs`, `hub/approval_review.rs`).
- Asunto, remitente, título y descripción son **campos de datos** dentro del bloque
  cercado, nunca texto suelto del resultado.

Lo que falta, y es lo más importante de este apartado:

1. **Salida vigilada.** Hoy la contaminación frena lo que pasa por el puente de permisos
   del motor, pero las herramientas propias de omaBOT que sacan datos (`web_fetch`,
   `web_search`, el navegador, `channel_post`, `issue_create`, `bot_send`) no la miran.
   Un correo malicioso podría pedirle al bot que «consulte» una dirección que lleva
   dentro el contenido de otro correo. Regla nueva: en un turno que ha leído una
   cuenta, esas herramientas **preguntan a la persona**, enseñando el destino exacto; en
   un turno sin nadie delante, se deniegan. Se aplica en el punto único por el que
   pasan todas (`tools/mod.rs`, donde ya se llama a `note_tool_for_taint`).
   La regla ya existe (#1653): es la fila «datos privados» de la tabla de
   `hub/outflow.rs`, que ese punto único consulta. Falta lo de este corte: que las
   herramientas nuevas marquen el turno con `taint_turn_from(…, Source::Private, …)`.
2. **Motores sin puente de permisos.** `docs/amenazas.md` dice que `codex exec` y Grok
   no tienen puente: con ellos el daemon no ve lo que el motor hace por su cuenta
   (red incluida). Una cuenta solo se concede a un bot cuyo motor tenga puente de
   permisos. La pantalla lo comprueba y lo explica.
3. **Bot lector.** Se recomienda un bot dedicado, sin `web`, `browser`, `dev` ni
   escritura en la forja: lee, resume y propone. No es un requisito del código; es la
   plantilla que ofrecerá la pantalla.
4. **Memoria.** Lo leído de una cuenta no se guarda en memoria ni en el perfil sin que
   la persona lo vea: `memory_add` en un turno que ha leído una cuenta pasa a ser una
   propuesta.

### Recibos

Cada lectura deja un recibo con: bot, conexión (id), operación, recurso (id), número de
elementos y resultado. **Nunca** asuntos, remitentes, títulos ni textos: es el
invariante que ya cumple `hub/receipts.rs`. Conectar, ampliar, conceder, retirar y
desconectar dejan recibo con la persona como actor.

## 4. Datos

### Qué se lee

| Operación | Qué trae | Límites |
| --- | --- | --- |
| Agenda | De los calendarios concedidos: título, inicio y fin, lugar, estado, si es de día completo, número de asistentes y enlace de reunión. La descripción, solo al abrir un evento. | Como mucho 31 días por consulta y 50 eventos. |
| Ocupado o libre | Solo franjas, sin contenido. | Igual. |
| Lista de correo | De las etiquetas concedidas: remitente, asunto, fecha, extracto corto, si está sin leer y si lleva adjuntos. | 20 mensajes por consulta. |
| Un correo | El texto del mensaje, en texto plano, y los nombres de los adjuntos. | 12 000 caracteres, como `web_fetch`. Sin adjuntos, sin imágenes remotas, sin seguir enlaces. Leer **no marca como leído**. |

En los primeros cortes no hay sincronización en segundo plano ni copia local del buzón:
cada lectura es una llamada en el momento.

### Qué se envía a la IA

Exactamente el resultado de la herramienta, al proveedor del **motor del bot que la
llama**. Nada más y a nadie más. La pantalla de concesión nombra el bot, el motor y la
empresa: «Lo que Atlas lea se envía a Anthropic para poder responderte». Con un motor
local no sale del equipo. El primer corte no envía nada a ninguna IA.

### Qué se guarda y cuánto

| Qué | Dónde | Hasta cuándo |
| --- | --- | --- |
| Tokens | Llavero. | Hasta desconectar. |
| Conexión y concesiones | SQLite. | Hasta desconectar o borrar el bot. |
| Recibos, sin contenido | SQLite. | Como el resto de recibos. |
| Contenido leído | **El daemon no lo guarda.** | — |
| Lo que el bot responde | El chat, como cualquier mensaje, y la búsqueda de texto completo. | Hasta que la persona borre el mensaje o la conversación. |
| Lo que el motor leyó | El historial de sesión que guarda el propio motor en su carpeta. | Hasta «Nueva conversación» o la limpieza de ese motor. |

Las dos últimas filas son la parte que hay que contar sin adornos: un resumen del
correo es correo, y queda escrito en el chat.

### Cómo se cuenta antes de conectar

Una sola pantalla, antes de pedir nada, con cuatro frases y un enlace a esta guía. El
texto está en la sección 5 («Antes de conectar»). No se pide el permiso de Google hasta
que la persona pulse «Entendido, seguir».

## 5. Pantallas y textos

Todo en **Ajustes → Complementos → Google**, donde hoy sale la ficha «Pendiente».

**1. Antes de conectar**

> **Conectar tu cuenta de Google**
> omaBOT podrá **leer** tu calendario y, si quieres, tu correo. No podrá enviar, borrar
> ni cambiar nada.
> - El permiso se guarda en el llavero de este ordenador. Ningún bot lo ve.
> - Tú eliges después qué bot puede leer y qué: un calendario, una etiqueta.
> - Lo que un bot lea se envía a la IA de ese bot para que pueda responderte. Te lo
>   diremos con nombre antes de dárselo.
> - Puedes desconectar cuando quieras.
>
> [Entendido, seguir] [Ahora no]

**2. Tu llave de Google** (una vez por cuenta)

> Google pide que cada persona use su propia llave. Son unos diez minutos y es gratis.
> 1. Pulsa **Abrir Google** y entra con la cuenta que quieres conectar.
> 2. Elige **Aplicación de escritorio** y acepta las condiciones.
> 3. Google te enseñará dos textos: **ID de cliente** y **Secreto**. Cópialos aquí.
>    El secreto solo se enseña esa vez.
>
> [Abrir Google] · ID de cliente [ ] · Secreto [ ] · [Seguir]

**3. Qué puede leer**

> ☑ Calendario · ☐ Correo
> Puedes añadir el correo más tarde.
> [Continuar en el navegador]

**4. Esperando**

> Se ha abierto tu navegador. Revisa lo que pide Google y pulsa **Permitir**.
> Esta pantalla se actualiza sola. [Cancelar]

En el navegador, al volver: «Listo. Ya puedes cerrar esta pestaña y volver a omaBOT.»

**5. Conectada**

> **Conectada** · Calendario (solo lectura)
> **Tu agenda de hoy** — tres o cuatro eventos reales, o «Hoy no tienes nada».
> [Elegir qué bot puede verla] [Desconectar]

**6. Dar acceso a un bot**

> **¿Quién puede leer esta cuenta?**
> Bot: [Atlas ▾] · Calendarios: ☑ Personal ☐ Trabajo · Ver: (•) eventos ( ) solo
> ocupado o libre
> Lo que Atlas lea se envía a **Anthropic** (su motor, Claude) para poder responderte.
> [Dar acceso]

**7. Primer resumen**

> Atlas ya puede ver tu calendario Personal.
> [Pedirle el resumen de hoy]

El botón escribe por ella en el chat del bot: «¿Qué tengo hoy?».

**Errores**

| Qué pasa | Qué ve |
| --- | --- |
| Cierra el navegador o tarda más de cinco minutos | «No ha llegado el permiso. No se ha guardado nada.» [Volver a intentarlo] |
| Pulsa «Cancelar» en Google | «Has cancelado en Google. No se ha conectado nada.» |
| Entra con otra cuenta (`client_user_mismatch`) | «Esa llave es de otra cuenta de Google. Entra con la cuenta con la que la creaste.» |
| ID o secreto mal copiados | «Google no reconoce esa llave. Revisa que has copiado los dos textos enteros.» |
| Falta activar la API en su proyecto | «A tu llave le falta permiso para Calendario.» [Abrir la página de Google para activarlo] |
| Desmarca el permiso en la pantalla de Google | «Google no nos ha dado permiso para el calendario. Vuelve a intentarlo y deja la casilla marcada.» |
| La organización lo bloquea | «Tu organización no permite esta conexión. Tiene que autorizarla su administrador.» |
| Sin conexión a internet | «No hay conexión con Google. Tu cuenta sigue conectada; lo intentaremos cuando vuelva.» |
| Google deja de aceptar el permiso | Tarjeta en «Te necesita»: «Google ha dejado de aceptar el permiso de tu cuenta. Suele pasar al cambiar la contraseña.» [Volver a conectar] |
| Demasiadas peticiones | «Google nos pide esperar un momento.» Sin tarjeta; el bot recibe «inténtalo en un minuto». |
| El bot usa un motor sin puente de permisos | «Atlas usa un motor que omaBOT no puede vigilar del todo. Elige otro bot o cámbiale el motor.» |
| Sin llavero | La guía de llavero que ya existe (`secrets::guidance`). |
| Desde la app remota | «Para conectar una cuenta tienes que estar delante del ordenador donde está omaBOT.» |

**Desconectar**

> **¿Desconectar tu cuenta de Google?**
> Los bots dejarán de verla ahora mismo y se borrará el permiso de este ordenador. Lo
> que ya te hayan contado sigue en el chat.
> [Desconectar] [Cancelar]

Después: «Cuenta desconectada.» O, sin red: «Cuenta desconectada de este ordenador.
Para terminar, quita omaBOT en la página de seguridad de tu cuenta de Google, donde
salen las aplicaciones con acceso.»

## 6. Cortes pequeños

Cada corte lleva pruebas con un **Google de mentira**: un servidor local de `hyper` que
hace de pantalla de permiso, canje de código y API, con datos inventados. Ninguna
prueba toca una cuenta real ni la red. La prueba con cuenta real la hace solo la
persona.

### Corte 0 · Comprobación de la persona, sin código (10 minutos)

Resuelve las dudas de la sección 8 antes de programar nada.

Pasos, todos suyos:

1. Abrir `https://console.cloud.google.com/auth/overview/personal` con su cuenta.
2. Mirar si deja crear un proyecto en modo personal y si ofrece el tipo «Aplicación de
   escritorio» (*Desktop app*).
3. Decirnos qué ve: si aparece, y si su cuenta es personal o de una organización. **No
   hace falta crear nada todavía ni enviarnos ningún dato.**

### Corte 1 · «Conectar Google» y ver la agenda de hoy

> **Hecho (#1654), sin probar con una cuenta real.** Guía en
> [Conectar Google](conectar-google.md) y diseño en [su protocolo](protocolo-google.md).
> Cambios sobre lo escrito aquí: la llave y el permiso van en una sola entrada del llavero;
> una cuenta por ahora; sin tarjeta en «Te necesita», porque nada lee la cuenta en segundo
> plano y el aviso sale en su propia pantalla; no se pide el enlace de reunión; la casilla de
> correo no aparece hasta que exista; y los pasos de la consola van de uno en uno.

Ámbitos: `calendar.calendarlist.readonly`, `calendar.events.readonly` y `openid email`
(para enseñar qué cuenta es). Sin bots, sin IA.

Incluye: flujo OAuth en el daemon; `connections` en SQLite y tokens en el llavero;
renovación; `list_calendars` y `list_events` reales; pantallas 1 a 5; desconectar.

Criterios:

- Tras permitir en el navegador, la pantalla enseña los eventos de hoy.
- Reiniciar el daemon no obliga a conectar otra vez.
- «Desconectar» borra las entradas del llavero y la fila, y revoca en Google.
- El token no aparece en el log, la línea de tiempo, SQLite ni ninguna respuesta del
  protocolo.

Pruebas:

- `state` distinto, código repetido o respuesta fuera de plazo no guardan nada.
- El canje envía el verificador PKCE y el desafío es su SHA-256.
- Renovar con dos lecturas a la vez hace una sola petición.
- `invalid_grant` deja la conexión en «volver a conectar» y no reintenta.
- Centinela: un token y un título inventados no salen en `Debug`, log ni recibos.
- Día completo, evento cancelado, repetición y zona distinta se pintan bien.
- Los errores de la tabla de la sección 5, uno a uno, contra el Google de mentira.

**Prueba de la persona.** Sus pasos exactos:

1. En omaBOT: Ajustes → Complementos → Google → **Conectar**. Leer la primera pantalla
   y pulsar **Entendido, seguir**.
2. Pulsar **Abrir Google**. En la página que se abre, con la cuenta que quiere
   conectar: dejar el proyecto que propone, elegir **Aplicación de escritorio**,
   aceptar las condiciones y pulsar **Continuar** `[G6]`.
3. Copiar el **ID de cliente** y el **secreto** en omaBOT. No pegarlos en ningún chat.
4. Si Google avisa de que alguna API no se pudo activar, abrir su biblioteca de API y
   activar **Google Calendar API** `[G6]`.
5. En omaBOT, dejar marcado solo **Calendario** y pulsar **Continuar en el navegador**.
6. En Google, elegir la cuenta, dejar las casillas marcadas y pulsar **Permitir**.
7. Volver a omaBOT: debe verse **Tu agenda de hoy** con sus eventos de verdad.
8. Cerrar omaBOT, abrirlo y comprobar que sigue «Conectada».
9. Pulsar **Desconectar** y comprobar que en su cuenta de Google ya no figura.

Qué nos cuenta: si llegó al final, en qué paso se atascó y qué texto no entendió. Si
falla, la pantalla ofrece **Copiar diagnóstico**, que lleva el paso y el código de
error y ningún dato suyo.

### Corte 2 · Un bot lee la agenda

> **Condición para fusionarlo.** Lo que un bot lea de Google son datos privados: su
> herramienta tiene que marcar el turno con `taint_turn_from(…, Source::Private, …)`, de la
> tabla de salidas de `hub/outflow.rs` (#1665). El corte 1 no tiene herramienta y no marca nada.
>
> **Otra llave.** Google pide un cliente aparte, marcado como agente de IA, para lo que haga un
> agente ([ayuda](https://support.google.com/cloud/answer/15549257)). La llave del corte 1 va sin
> marcar y no se debe reutilizar: este corte tiene que guiar la creación de otra y guardar las dos.

Capacidad `accounts`; `connection_grants`; herramientas `calendar_events` y
`calendar_free_busy`; pantallas 6 y 7; taint, cercado y recibos; comprobación del motor.

Criterios: el bot elegido responde «¿qué tengo hoy?» con datos reales; otro bot no ve
la herramienta; un calendario no concedido no existe para él; retirar el acceso surte
efecto en la llamada siguiente.

Pruebas: sin capacidad no lista ni llama; concesión de otra conexión o de otro
calendario se rechaza **antes** de salir a la red (contador de peticiones del Google de
mentira en cero); «solo ocupado o libre» no devuelve títulos; el turno queda
contaminado; un evento con texto de inyección llega cercado y el bot falso que obedece
no consigue ejecutar nada; el recibo no lleva títulos.

**Prueba de la persona:** dar acceso a un bot a un calendario, preguntarle «¿qué tengo
mañana?» y comprobar que acierta. Preguntárselo a otro bot y comprobar que no puede.

### Corte 3 · Salida vigilada

La regla nueva de la sección 3: tras leer una cuenta, las herramientas que sacan datos
preguntan (o se deniegan sin nadie delante). Va **antes** del correo a propósito.

Pruebas: en un turno que leyó una cuenta, `web_fetch`, `channel_post` e `issue_create`
abren tarjeta con el destino; en una rutina se deniegan; en un turno que no leyó nada,
todo sigue igual; la batería de inyección existente sigue en verde.

**Prueba de la persona:** pedir al bot «mira mi agenda y busca en la web el sitio de la
comida» y comprobar que le pregunta antes de salir a internet.

### Corte 4 · El correo, primero en la pantalla y luego en el bot

Ampliar el permiso con `gmail.readonly` (se repite el paso del navegador). Etiquetas
como recurso; `mail_list` (cabeceras y extracto) y `mail_read` (un cuerpo). Por
defecto, `mail_read` pregunta cada vez.

Criterios: la pantalla enseña los cinco últimos correos de la etiqueta elegida; el bot
lista y resume solo esa etiqueta; leer no marca como leído.

Pruebas: un mensaje sin la etiqueta concedida se descarta aunque Google lo devuelva;
cuerpo en HTML sale como texto y recortado; adjuntos, solo por nombre; correo con
inyección: el bot falso que obedece no consigue sacar nada (se apoya en el corte 3);
`invalid_grant` tras «cambio de contraseña» pide volver a conectar.

**Prueba de la persona:** crear en Gmail la etiqueta «Para omaBOT», ponérsela a tres
correos, dar acceso a esa etiqueta y pedir «resúmeme lo de esta etiqueta».

### Corte 5 · El primer resumen útil

«Tu mañana»: agenda de hoy y correo sin leer de las etiquetas concedidas, a petición o
dentro del parte diario. Adapta `morning::compose` a los tipos reales.

**Prueba de la persona:** recibir el resumen una mañana y decir qué sobra y qué falta.

### Después, por este orden

6. **Borradores con visto bueno.** Un `DraftKind` nuevo; el bot propone una respuesta,
   la persona la edita y pulsa «Enviar» (`send_draft` publica exactamente lo revisado).
   Necesita un ámbito de escritura y su propia pantalla de permiso.
7. **Microsoft 365**: correo y calendario detrás de la misma API común.
8. **Notion**: token de conexión interna, sobre `notion.rs`.
9. **HubSpot**: token estático, sobre `HubspotReader`.

## 7. API común

Solo lo que los cuatro comparten de verdad. Las firmas son orientativas.

**Lo común: la conexión y su ciclo de vida.**

```rust
pub enum Provider { Google, Microsoft, Notion, Hubspot }

/// Cómo se autentica una conexión. El valor vive en el llavero.
pub enum Credential {
    OAuth { client_ref: String, refresh_ref: String }, // Google, Microsoft
    StaticToken { token_ref: String },                 // Notion, HubSpot
}

pub enum ConnectionState { Active, NeedsReconnect, Revoked }

pub enum ConnectorError {
    NeedsReconnect,            // invalid_grant, 401 tras renovar
    Forbidden,                 // el proveedor o la concesión lo niegan
    Gone,                      // ya no existe o se retiró
    RateLimited { retry_after_s: u32 },
    Unavailable,               // sin red o error temporal
    Unexpected,                // respuesta que no entendemos
}

/// Lo único que recibe un cliente de API: un token válido ahora. No lo guarda.
pub trait TokenSource {
    async fn access_token(&self, connection: ConnectionId)
        -> Result<AccessToken, ConnectorError>;
}

/// Lo que todo proveedor sabe hacer.
pub trait Connector {
    fn provider(&self) -> Provider;
    /// A quién pertenece, para el alias.
    async fn whoami(&self, c: ConnectionId) -> Result<AccountLabel, ConnectorError>;
    /// Qué se puede conceder: calendarios, etiquetas, páginas, tipos de objeto.
    async fn resources(&self, c: ConnectionId, cursor: Option<Cursor>)
        -> Result<Page<Resource>, ConnectorError>;
    /// Retirar el permiso en el proveedor, si se puede.
    async fn revoke(&self, c: ConnectionId) -> Result<(), ConnectorError>;
}
```

También es común, y vive una sola vez en el daemon: `connection_grants`, la
revalidación antes de cada llamada, el cercado y el taint, los recibos, las referencias
opacas, `Page<T>` con cursor, el reintento con espera ante `RateLimited` y el `Debug`
redactado.

**Lo que comparten de dos en dos.**

```rust
/// Google Calendar y el calendario de Outlook.
pub trait CalendarSource {
    async fn events(&self, grant: &Grant, calendar: &ResourceRef, range: TimeRange)
        -> Result<Page<CalendarEvent>, ConnectorError>;
    async fn free_busy(&self, grant: &Grant, calendar: &ResourceRef, range: TimeRange)
        -> Result<Vec<BusySlot>, ConnectorError>;
}

/// Gmail y el correo de Outlook. Etiqueta y carpeta son el mismo «recurso».
pub trait MailSource {
    async fn list(&self, grant: &Grant, folder: &ResourceRef, cursor: Option<Cursor>)
        -> Result<Page<MailHeader>, ConnectorError>;
    async fn read(&self, grant: &Grant, message: &ItemRef)
        -> Result<MailBody, ConnectorError>;
}
```

**Lo que no se unifica.** Notion (páginas y bloques con cita) y HubSpot (empresas y
oportunidades) conservan sus contratos, `notion.rs` y `HubspotReader`, y solo comparten
la conexión. Tampoco se unifican la búsqueda (cada proveedor tiene su lenguaje), la
escritura ni los avisos en tiempo real. Una interfaz «documento genérico» para los
cuatro obligaría a inventar un mínimo común que no describe bien a ninguno.

`CalendarEvent`, `TimeRange` y `BusySlot` salen de `google_calendar.rs`, que pasa a ser
el doble de `CalendarSource` y conserva sus pruebas.

## 8. Lo que tiene que decidir la persona

| # | Decisión | Recomendación | Coste |
| --- | --- | --- | --- |
| 1 | ¿Llave de Google propia de cada persona o una de omaBOT? | **Propia, en modo personal.** | 0 €. Diez minutos de la persona, una vez por cuenta. La de omaBOT: verificación de semanas y evaluación anual de precio no publicado. |
| 2 | ¿Empezamos por el calendario o por el correo? | **Calendario**, y el correo en el corte 4, con la salida vigilada ya puesta. | 0 €. |
| 3 | ¿Qué cuenta conecta primero: personal o de una organización? | La **personal**. La de organización puede necesitar a su administrador `[G5]`. | 0 €. |
| 4 | ¿Qué bot lee sus cuentas? | Uno **dedicado**, sin web ni navegador, con un motor que tenga puente de permisos. No el bot principal mientras su motor no lo tenga. | 0 €. El uso de IA de ese bot, como cualquier otro. |
| 5 | ¿Acepta que lo que el bot lea se envíe al proveedor de su motor y que los resúmenes queden en el chat? | Sí, con el aviso en pantalla. La alternativa es un motor local, con peor resultado. | 0 €. |
| 6 | ¿Ofrecemos también la dirección secreta iCal como «calendario sin consola de Google»? | **No por ahora.** Solo si el corte 0 o el 1 demuestran que la consola es un muro. | 0 €; trabajo de un corte. |
| 7 | ¿IMAP con contraseña de aplicación para Gmail? | **No.** Solo para otros proveedores, más adelante, y pide una biblioteca nueva. | 0 €; una dependencia por autorizar. |
| 8 | ¿Cliente verificado de omaBOT, al menos para el calendario, cuando haya más gente? | Decidir después del corte 5, con datos de cuánta gente se queda en la consola. La verificación pide requisitos de marca que no se han releído esta noche. | Sin evaluación de seguridad si no hay ámbitos restringidos; el resto, tiempo. |
| 9 | ¿Su Microsoft 365 es personal o de empresa, y es ella la administradora? | Necesitamos saberlo antes del corte 7. | 0 €. |
| 10 | ¿Este plan forma parte de la copia pública? | Sí: no lleva datos de nadie. Está apuntado como público en `scripts/publicacion-rutas-publicas.txt`; cambiarlo es una línea. | 0 €. |

### Dudas que no se han podido cerrar con una fuente

1. **Precio de la evaluación de seguridad.** Google no lo publica `[G9]` y la lista de
   laboratorios tampoco `[G16]`. Las cifras que circulan no son oficiales y van de unos
   cientos a decenas de miles de dólares al año. No sirven para presupuestar: habría
   que pedir precio a un laboratorio.
2. **Si una app que solo corre en el equipo de la persona necesita esa evaluación** al
   enviar el correo a una IA de terceros. La condición es tener «the ability to access
   data from or through a third-party server» `[G8]`; no hay texto oficial que diga
   cómo cuenta un proveedor de IA. Con el modo personal la pregunta no se plantea.
3. **Categoría exacta de los ámbitos de Calendar** (sensible o no sensible). La página
   de ámbitos de Calendar no la indica `[G15]` y la lista general remite a la consola
   `[G17]`. Solo consta que no están en la lista de restringidos `[G18]`.
4. **Modo personal con una cuenta de consumidor y cliente de escritorio.** La ayuda
   lista «Desktop app» entre los tipos `[G6]` y habla de «tu cuenta de Google», pero no
   nombra las cuentas `gmail.com` ni dice si hay ámbitos excluidos. Que el servidor MCP
   de Gmail se configure así `[G11]` indica que `gmail.readonly` entra. Lo cierra el
   corte 0.
5. **Qué cambia la casilla «Use this client for an AI-powered agent».** Resuelta el 23 de
   diciembre: es una declaración, no da permisos, la exigen los servidores MCP de Workspace y
   pide un cliente separado del de uso directo. Ver
   [su protocolo](protocolo-google.md#las-páginas-de-google).
6. **`Mail.Read` en Microsoft.** La referencia de permisos es demasiado larga para
   haberla leído entera: `Calendars.Read` está comprobado `[M4]`; que `Mail.Read`
   delegado tampoco pida administrador viene de un resumen de esa misma página. Además
   hay un aviso de Microsoft (MC1163922), citado solo en su foro, según el cual las
   apps de terceros que leen Exchange pasarían a necesitar aprobación de administrador
   en organizaciones. Sin confirmar.
7. **Cuentas personales de Microsoft y editor sin verificar.** `[M3]` describe el
   bloqueo para directorios de organizaciones; no dice qué ve una cuenta personal.
8. **HubSpot: quién puede crear una app de una sola cuenta** en la plataforma nueva y
   cuánto dura su token. `[H2]` no lo dice; `[H1]` (apps antiguas) exigía ser
   superadministradora.
9. **Filtros de `gmail.metadata`.** No se ha comprobado esta noche si con ese ámbito se
   puede buscar; por eso el plan no lo usa.

## Fuentes

Todas consultadas el 22 de diciembre de 2026. Las páginas de Google no muestran fecha
de actualización.

**Google**

- `[G1]` OAuth 2.0 for Desktop Apps — <https://developers.google.com/identity/protocols/oauth2/native-app>
- `[G2]` OAuth 2.0 for TV and Limited-Input Device Applications — <https://developers.google.com/identity/protocols/oauth2/limited-input-device>
- `[G3]` Choose Gmail API scopes — <https://developers.google.com/workspace/gmail/api/auth/scopes>
- `[G4]` Using OAuth 2.0 to Access Google APIs, «Refresh token expiration» — <https://developers.google.com/identity/protocols/oauth2>
- `[G5]` Manage App Audience — <https://support.google.com/cloud/answer/15549945>
- `[G6]` Get started with the Google Auth Platform — <https://support.google.com/cloud/answer/15544987>
- `[G7]` Cuándo no hace falta verificación — <https://support.google.com/cloud/answer/13464323>
- `[G8]` Restricted scope verification — <https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification>
- `[G9]` Security Assessment — <https://support.google.com/cloud/answer/13465431>
- `[G10]` Google Workspace API user data and developer policy — <https://developers.google.com/workspace/workspace-api-user-data-developer-policy>
- `[G11]` Configure the Google Workspace MCP servers — <https://developers.google.com/workspace/guides/configure-mcp-servers>
- `[G12]` Sign in with app passwords — <https://support.google.com/accounts/answer/185833>
- `[G13]` Sync or view your calendar (dirección secreta iCal) — <https://support.google.com/calendar/answer/37648>
- `[G15]` Choose Google Calendar API scopes — <https://developers.google.com/workspace/calendar/api/auth>
- `[G16]` App Defense Alliance, laboratorios autorizados — <https://www.appdefensealliance.org/certification/authorized-labs>
- `[G17]` OAuth 2.0 Scopes for Google APIs — <https://developers.google.com/identity/protocols/oauth2/scopes>
- `[G18]` Restricted scopes (lista) — <https://support.google.com/cloud/answer/13464325>
- `[G19]` OAuth App Verification Help Center — <https://support.google.com/cloud/answer/13463073>

**IETF**

- `[I1]` RFC 8252, OAuth 2.0 for Native Apps (BCP 212, octubre de 2017) — <https://www.rfc-editor.org/rfc/rfc8252.txt>

**Microsoft** (páginas fechadas el 5 y el 10 de diciembre de 2026)

- `[M1]` OAuth 2.0 authorization code flow — <https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow>
- `[M2]` Refresh tokens — <https://learn.microsoft.com/en-us/entra/identity-platform/refresh-tokens>
- `[M3]` Publisher verification overview — <https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview>
- `[M4]` Microsoft Graph permissions reference — <https://learn.microsoft.com/en-us/graph/permissions-reference>

**Notion y HubSpot**

- `[N1]` Notion, Authorization — <https://developers.notion.com/docs/authorization>
- `[N2]` Notion, Get started with MCP — <https://developers.notion.com/guides/mcp/get-started-with-mcp>
- `[H1]` HubSpot, Legacy private apps — <https://developers.hubspot.com/docs/apps/legacy-apps/private-apps/overview>
- `[H2]` HubSpot, Authentication overview — <https://developers.hubspot.com/docs/apps/developer-platform/build-apps/authentication/overview>
- `[H3]` HubSpot MCP — <https://developers.hubspot.com/mcp>

**Otros productos, para comparar**

- `[C1]` rclone, Google Drive, «Making your own client_id» — <https://rclone.org/drive/>
- `[C2]` Home Assistant, Google Mail — <https://www.home-assistant.io/integrations/google_mail/>
