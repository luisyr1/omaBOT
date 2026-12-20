# Calendario CalDAV: límite del corte local

Este corte añade `omabotd::calendar`: un contrato Rust y `MemoryCalendar` para probar
consultas de disponibilidad, propuestas locales y escrituras condicionales. No establece
conexiones, no gestiona cuentas ni credenciales y no interpreta objetos iCalendar. No se
ha probado con iCloud ni con un servidor CalDAV.

Los intervalos usan instantes UTC en segundos y rangos semiabiertos. Los eventos conservan
el identificador de zona horaria para el adaptador futuro; el doble no resuelve reglas IANA
ni cambios de hora. La recurrencia de prueba admite frecuencia diaria/semanal, intervalo,
límite de ocurrencias y excepciones que cancelan o mueven una instancia. Los eventos de día
completo se expresan como un intervalo que cubre el día en la zona del evento. El formato
CalDAV/iCalendar real y su interoperabilidad quedan fuera de este corte.

La consulta devuelve como desconocidos los calendarios inaccesibles, y solo comunica
ocupación para eventos privados. `propose` crea un valor local sin escribir y lo liga al snapshot
completo leído. `write` requiere autorización explícita ligada a esa propuesta y snapshot. Ante
`412` hay que releer y comparar el evento externo; el ETag por sí solo no permite autorizar otra
escritura. Una nueva propuesta de escritura requiere `review_conflict` y una decisión explícita
para conservar o sustituir el borrador tras compararlo con el estado remoto.
Tras perderse una respuesta, el consumidor debe releer por UID y comprobar el estado antes de
reintentar.
Una propuesta puede dirigirse a un calendario compartido de solo lectura y seguir local; una
escritura a ese calendario se rechaza. El texto remoto se trata como dato no fiable y no debe
interpretarse como instrucciones.
No se implementan todavía confirmaciones de asistentes ni notificaciones.

Quedan para un corte posterior el transporte CalDAV real, descubrimiento y selección de
calendarios, parsing/serialización iCalendar interoperable, autenticación segura, resolución
de zonas horarias, permisos revocados durante una operación y la integración de capacidades
y aprobaciones de herramientas. Las acciones reales deberán enlazarse con #908 y #533; la
alternativa MCP necesita las capacidades de #134. No se duplicó ni adaptó código de terceros.

Las consultas y eventos individuales tienen un horizonte máximo de 366 días, y cada expansión
está limitada a 512 ocurrencias. Intervalos inválidos, expansiones excesivas y desbordamientos
devuelven errores; no se truncan silenciosamente.

## Composición local del parte de mañana (#928)

`omabotd::morning::compose` recibe únicamente mensajes y eventos ya seleccionados, junto con
compromisos estructurados. Genera hasta tres prioridades deterministas, conserva referencias
de origen y combina por clave un compromiso compartido entre fuentes. Omite compromisos
resueltos, conserva fuentes pendientes como tales y no copia el cuerpo del correo. La vista
no programa ejecuciones, no persiste acciones, no envía correo ni escribe en calendarios.

Las pruebas usan valores sintéticos y `MemoryCalendar`; no verifican red, IMAP, servidores
CalDAV, autenticación, permisos reales, zonas horarias del proveedor, programación, privacidad
del almacén ni generación del motor. El llamador debe seleccionar y sanear títulos aptos para
la vista privada; este corte no interpreta contenido externo ni acredita compromisos a partir
de cuerpos de mensajes.

`omabotd::morning::reconcile_todoist` contrasta antes de componer los compromisos vinculados
a una tarea Todoist (`TodoistLink`) con el contrato de `todoist.rs`. Una tarea completada sale
de pendientes. Una tarea que ya no es visible o tiene estado desconocido, o una cuenta sin
lectura, retira el compromiso entero, sin conservar título ni fecha anteriores, y deja
`todoist` como fuente pendiente («no se pudo comprobar»). Solo usa la API pública de
`todoist.rs`, sin modificarla. El `Debug` de `Commitment`, `Priority` y `TodoistLink` redacta
títulos, motivos, siguientes acciones, claves e identificadores de tarea, y una prueba
centinela lo comprueba en `{:?}` y `{:#?}`. Las pruebas usan solo
`MemoryTodoist`, sin red ni cuentas reales.
