# Contrato local de Google Calendar

`omabotd::google_calendar` define la lectura local de eventos y disponibilidad de Google
Calendar sobre un doble determinista, `MemoryGoogleCalendar`, con datos sintéticos. El
contrato lee y permite crear, recuperar, editar y eliminar explícitamente borradores
locales; no publica, edita ni borra eventos remotos ni responde a invitaciones.

No hay integración real: ni API, ni red, ni OAuth, ni transporte, ni autenticación, ni
credenciales, ni dependencias nuevas. No depende de #533. Los permisos, estados y
semántica (ocupado/libre, eventos transparentes, cancelados) son sintéticos y **no se ha
validado el servicio real**; eso queda para un adaptador futuro.

`calendar.rs` (contrato CalDAV genérico con escritura) es otra cosa: no tiene cuentas,
concesiones ni referencias opacas, así que este módulo no lo duplica.

## Frontera de autorización

- `GoogleCalendarAuthorizer` es interno del crate y es lo único que emite concesiones
  (`GoogleCalendarGrant`). Su política nombra cada par calendario-operación de forma
  explícita. Un calendario (`CalendarRef`) lleva su cuenta: una concesión no vale para
  otra cuenta, aunque el ID de calendario coincida, ni para otro calendario de la misma.
- Operaciones: `ReadEvents` (contenido), `ReadFreeBusy` (solo franjas ocupadas),
  `CreateDraft` (crear borrador en memoria), `ReadDraft` (recuperarlo), `UpdateDraft`
  (sustituir su contenido) y `DeleteDraft` (eliminarlo). Cada una es una concesión
  distinta: crear o leer no permite editar ni borrar, y al revés. Una
  concesión de disponibilidad no lee títulos ni asistentes. Un calendario del doble puede
  permitir solo `ReadFreeBusy` (compartido como ocupado/libre) y entonces no se emite
  `ReadEvents` aunque la política lo pida.
- `create_draft` revalida concesión, cuenta, calendario y operación antes de tocar el doble.
  La clave de idempotencia está limitada al calendario autorizado; repetirla devuelve la
  misma referencia y conserva el primer contenido. No llama a Google.
- `get_draft` exige una concesión `ReadDraft` para el calendario de la referencia. Los
  borradores no aparecen mezclados en las lecturas de eventos publicados.
- Las pruebas cubren recuperar la referencia devuelta por `create_draft`, repetir la
  creación con la misma clave y denegar la lectura si falta `ReadDraft` o se revoca la
  cuenta. Las denegaciones se comprueban antes de incrementar los accesos al doble.
- `GoogleCalendarCatalog` es lo que recibe el consumidor: `list_events`, `get_event`,
  `free_busy`, `create_draft`, `get_draft`, `update_draft` y `delete_draft`. Revalida en cada operación la instancia, el calendario, la operación, el
  estado de la cuenta (revocada o caducada después de emitir la concesión) y los permisos
  del calendario **antes** de tocar los datos del doble; las pruebas lo comprueban con el
  contador `lookups`.
- El doble solo se siembra dentro del crate (`add_account`, `add_calendar`, `add_event`
  son `pub(crate)`); sembrar dos veces el mismo ID sustituye, no duplica.

## Editar y eliminar borradores locales

- `update_draft(grant, referencia, clave, contenido)` exige una concesión `UpdateDraft` y
  `delete_draft(grant, referencia)`, una `DeleteDraft`, ambas para el calendario de la
  referencia (cuenta y calendario incluidos). Antes de tocar el doble se revalidan la
  clave de idempotencia, la instancia de la concesión, su ámbito y operación exactos, el
  estado de la cuenta y los permisos del calendario, y que la referencia sea de un
  borrador local. Un rechazo no cambia nada ni suma accesos al doble.
- Editar sustituye el contenido completo. Cada clave de idempotencia se aplica una sola
  vez por borrador: un reintento con la misma clave devuelve el estado actual sin volver
  a aplicarlo, aunque traiga otro contenido o ya se haya aplicado otra clave después.
- Eliminar es solo local: borra el contenido del borrador en memoria y deja una marca sin
  datos personales. No cancela ningún evento en Google, porque el borrador nunca se
  publicó; los eventos publicados (sembrados) no se tocan.
- Reintentar la eliminación devuelve `DraftDeletion::AlreadyDeleted` sin cambios. Tras
  eliminar, `get_draft` devuelve `Ok(None)`, `update_draft` falla con `DraftDeleted` y
  `create_draft` con la misma clave también falla con `DraftDeleted`: la clave no
  resucita el borrador.
- Una referencia de otro calendario o de otra cuenta falla con `OutOfScope`; una
  referencia del mismo calendario que no es un borrador local (p. ej. un evento
  publicado) o un borrador que nunca existió falla con `DraftNotFound`.

## Rangos y datos ausentes

- `TimeRange` es semiabierto `[start, end)`, no vacío y como mucho de
  `MAX_CALENDAR_HORIZON_SECONDS` (el mismo horizonte que `calendar.rs`).
- El borrador recibe un `TimeRange` validado; rangos vacíos, invertidos o demasiado amplios
  se rechazan.
- `list_events` omite cancelados y ordena por inicio, fin e ID; repetir la lectura da lo
  mismo. `free_busy` recorta al rango y fusiona franjas solapadas o contiguas; ignora
  cancelados y transparentes.
- Título, ubicación y descripción son opcionales y llegan como `None` si faltan. Un evento
  que el doble no tiene es `Ok(None)` en `get_event`; un calendario o cuenta sin sembrar se
  rechaza al autorizar.

## Referencias opacas y `Debug` redactado

`AccountRef`, `CalendarRef` y `EventRef` solo las emite el doble y no se construyen fuera
del crate. El `Debug` de cuentas, calendarios, eventos, concesión, autorizador, doble y
catálogo oculta los IDs de cuenta y calendario (en Google suelen ser direcciones de
correo), zonas horarias, títulos, ubicaciones, asistentes, descripciones y horas. La
prueba `debug_redacts_sentinel_values_from_sensitive_types` siembra un centinela en todos
esos campos y comprueba que no aparece en `{:?}` ni en `{:#?}`.

El `Debug` de `CalendarEventDraft` también oculta título, notas, asistentes, ubicación y
horas. Los borradores se guardan aparte de los eventos sembrados y solo se crean con una
concesión `CreateDraft` válida. El `Debug` del borrador guardado muestra su revisión y el
número de claves de edición aplicadas, nunca las claves ni el contenido; la prueba
`draft_debug_redacts_sentinels_after_update_and_delete` lo comprueba con centinelas
después de editar y de eliminar.

## Verificación

```sh
cargo test -p omabotd --lib google_calendar
cargo test -p omabotd --doc google_calendar
```

Los doctests `compile_fail` comprueban que un consumidor externo no puede crear el
autorizador, fabricar una concesión o una referencia de calendario, ni publicar eventos.
