# Contrato local de Mattermost

`crates/omabotd/src/mattermost.rs` define un contrato preparatorio para leer y
publicar mensajes de Mattermost desde el daemon, que es la fuente de verdad. La
aplicación de escritorio no forma parte de este corte.

## Qué cubre

- **Selección explícita y concedida.** Toda operación recibe una `Selection`: una
  cuenta, un equipo, uno o más canales y permisos. Sin selección no hay acceso, y una
  selección vacía o con campos vacíos se rechaza al concederla.
- **La selección no se puede fabricar.** `Selection` no tiene constructor público ni
  campos visibles: es una concesión opaca que solo emite `MemoryMattermost::grant`, que
  representa el flujo autorizado del daemon (la persona elige cuenta, equipo, canales y
  permisos). `grant` no forma parte del trait `MattermostClient` y es `pub(crate)`:
  quien recibe el doble no puede concederse acceso, y un doctest `compile_fail` lo
  comprueba. El ámbito y los permisos se guardan
  dentro del doble, no en la selección: clonarla no amplía nada, y una selección
  emitida por otra instancia se rechaza (`UnknownSelection`). Su `Debug` muestra solo
  el marcador `<redactado>`, sin identificador, cuenta, equipo, canales ni permisos.
- **Permisos independientes.** `Permissions::READ` permite leer canales y mensajes;
  `Permissions::POST`, publicar. Uno no implica el otro, y un rechazo no deja efectos.
  Los permisos son valores de solo lectura: no se pueden modificar una vez creados.
- **Aislamiento por cuenta, equipo y canal.** Dos cuentas o dos equipos con canales del
  mismo nombre son ámbitos distintos. Un canal no seleccionado y uno que no existe dan
  el mismo error (`ChannelUnavailable`), para no revelar canales ajenos. El error no
  repite el nombre del canal.
- **Depuración sin datos.** El `Debug` de `PostView`, `PostDraft`, `PostRef`, `Cursor`
  y de los tipos internos (mensajes guardados, concesiones y ámbitos) está redactado:
  no imprime texto, autor, cuenta, equipo, canal, clave de cliente ni IDs o cursores.
  Una prueba con valores centinela cubre también las referencias.
- **Referencias opacas.** Los mensajes se identifican con un `PostRef` que no contiene
  el id remoto, la cuenta, el equipo ni el canal. Una referencia de otra cuenta, otro
  equipo, un canal fuera de la selección o inventada da siempre `UnknownReference`.
- **Cursores.** `read_channel` pagina en orden con un `Cursor` opaco ligado al canal. Un
  cursor de otro canal, de otra cuenta o inventado se rechaza (`InvalidCursor`).
  Repetir una lectura con el mismo cursor devuelve la misma página; sin mensajes nuevos,
  el cursor no avanza. El tamaño de página va de 1 a `MAX_PAGE`.
- **Publicación idempotente.** `create_post` exige una clave de cliente (como
  `pending_post_id`). Repetirla con el mismo contenido devuelve el mismo mensaje, sin
  duplicarlo; con otro contenido, `ClientKeyConflict`. Una respuesta a un hilo solo se
  acepta si la referencia es del mismo canal de destino.
- **Reintentos.** El doble puede simular que se pierde la respuesta tras guardar el
  mensaje (`PostFault::LoseResponseAfterCommit`); el reintento con la misma clave
  devuelve el mensaje ya guardado.

`MemoryMattermost` es un doble determinista en memoria que implementa el contrato
(`MattermostClient`). Las pruebas del módulo usan solo datos sintéticos.

## Qué no cubre

Este corte **no tiene conexión** con ningún servidor de Mattermost, **no usa
credenciales** ni tokens y **no se ha validado contra la API real**: el doble verifica
el contrato local, no demuestra que el comportamiento coincida con el del servidor.
Tampoco incluye eventos en tiempo real por WebSocket (la lectura con cursor es el
modelo de sondeo), adjuntos, reacciones, edición o borrado de mensajes, mensajes
directos, herramientas MCP, configuración ni interfaz en la app. No añade
dependencias ni depende de #533.

Como `grant` es `pub(crate)` y todavía no existe el flujo autorizado del daemon que la
llame, fuera de las pruebas nadie puede obtener una `Selection`: el doble no se puede
usar en producción hasta que se conecte ese flujo, que queda para un corte posterior.
Los métodos para sembrar datos sintéticos (`seed_post`, `add_channel`, `set_fault`)
siguen siendo públicos porque son parte del doble, no del contrato.
