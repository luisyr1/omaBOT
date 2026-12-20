# Preparación local de Microsoft Teams (#1347)

El doble de `gateway::teams_contract` fija con datos ficticios el uso del
contrato común `gateway::Gateway`: mensajes entrantes y respuestas conservan
referencias de equipo, canal e hilo; cada evento mantiene su cursor; y un error
recuperable permite reintentar el sondeo conservando el cursor anterior. Las
operaciones de salida rechazan destinos no seleccionados y referencias de
mensaje de otro ámbito.

Estas pruebas son deterministas y no abren conexiones de red, usan credenciales
ni añaden dependencias. El doble solo prueba el contrato local: **no acredita
una integración real con Microsoft Teams**, el comportamiento de Microsoft
Graph, sus permisos, la recepción de eventos ni la entrega de mensajes. Este
corte no registra Teams como pasarela ni implementa transporte; la integración
real queda pendiente.

Prueba focalizada:

```sh
cargo test -p omabotd --lib gateway::teams_contract::aisla_equipo_canal_hilo_conserva_cursor_y_reintenta_sondeo
```
