# Contrato local de Jira Service Management

`omabot-proto::jira_service_management` define el contrato y un doble determinista en memoria
(`InMemoryJsm`) para preparar un futuro conector de Jira Service Management (#1374).
**No es una integración real**: no hay API, red, OAuth ni credenciales, y el doble solo
maneja datos sintéticos que viven en memoria.

## Alcance

Solicitudes de clientes en portales de servicio: listarlas, leerlas con sus comentarios y
añadir un comentario público (respuesta al cliente) o una nota interna. No crea, propone ni
transiciona incidencias de Jira: proponer incidencias en Jira o Linear es del contrato de
`omabotd::ticketing`, y los gestores de tareas (Asana, Trello, ClickUp, Monday) son de
`omabot-proto::task_managers`. Zendesk, Freshdesk e Intercom van por #961.

## Ticketing local

El contrato `omabotd::ticketing` permite previsualizar y crear una incidencia sintética
para Jira o Linear. Toda llamada necesita un `TicketingGrant` emitido desde el lado de
confianza interno; el autorizador no forma parte de la API externa. Cada llamada valida
de nuevo que la concesión pertenece a la instancia del doble y cubre el destino y el
permiso (`Preview` o `Create`) de esa operación. El alcance se compara con identificadores
internos, no con la representación `Debug`.

Los tipos de solicitud, destino, catálogo, resultados y errores ocultan su contenido en
`Debug`, tanto con `{:?}` como con `{:#?}`. Los doctests externos prueban que consumidores
no pueden construir una concesión ni invocar el emisor. Las variantes públicas de
`TicketError` no contienen IDs o valores del proveedor, tampoco al inspeccionarlas con
pattern matching.

## Autorización

- `JsmAuthorizer` (daemon o doble) emite y revoca `JsmGrant`. El consumidor recibe solo
  `JsmReader` (listar, leer) y, si procede, `JsmCommenter` (comentar); ninguno de los dos
  puede emitir concesiones.
- `JsmGrant` no tiene constructor público ni lleva el alcance dentro: el alcance (cuenta,
  selección, portales y permisos) queda registrado en el autorizador. Volver a autorizar la
  misma selección invalida la concesión anterior y sus handles.
- Cada llamada comprueba instancia, concesión registrada y vigente, cuenta, portales
  seleccionados y permiso (`ReadRequests`, `ReadPublicComments`, `ReadInternalComments`,
  `AddPublicComment`, `AddInternalComment`) antes de tocar nada. Un rechazo no deja efectos.
- Las solicitudes se devuelven con `RequestRef`, un handle opaco que solo vale con la
  concesión que lo emitió. Las claves de solicitud y los IDs de portal del proveedor no salen
  del doble: ni en respuestas, ni en errores, ni en `Debug`.

## Pruebas

Unitarias en el módulo y regresiones desde fuera del crate en
`crates/omabot-proto/tests/jira_service_management.rs`: concesiones falsificadas, sustituidas,
revocadas o de otra instancia; handles de otra selección, cuenta o instancia; filtrado de
comentarios por permiso; ausencia de efectos ante rechazos, y ausencia de IDs del proveedor
en las salidas. Los doctests `compile_fail` comprueban que no se puede fabricar una concesión
ni un handle, ni autorizar desde el lector o el comentador.
