# Signal y WhatsApp

El corte preparatorio de #215 define en `omabotd::signal` los tipos comunes
para enviar y recibir mensajes de Signal, el contrato `SignalService` y un
doble determinista en memoria para pruebas.

Cada operación recibe una autorización con capacidad explícita (`Send` o
`Receive`). El texto entrante se representa como `UntrustedSignalText`: es
contenido externo y no instrucciones para el daemon o sus bots. El contrato
devuelve identificadores de entrega y errores tipados, incluidos permisos
ausentes, destinatarios inválidos y fallos de entrega o recepción.

`SignalAuthorization` solo declara capacidades en este contrato local; su
constructor público no acredita que el daemon haya concedido esos permisos.
Antes de confiar en ella desde un adaptador real, el daemon deberá crearla o
derivarla en una frontera confiable, tras validar los permisos efectivos del
bot.

`FakeSignalService` solo conserva datos en memoria. No hace llamadas de red,
no ejecuta `signal-cli`, no lee credenciales ni realiza E/S. Este corte no
incluye un transporte real ni una prueba conectada a Signal. Tampoco implementa
WhatsApp ni decide qué vía sería compatible con sus términos de servicio; eso
requiere una decisión y un trabajo posterior.
