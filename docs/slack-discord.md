# Pasarelas de Slack y Discord (#214)

omaBOT se conecta hacia fuera por WebSocket y HTTPS. No abre un puerto, no
necesita una URL pública y no recibe webhooks. Activa cada servicio en
**Ajustes → Pasarelas** o desde la CLI. Usa una aplicación de prueba distinta de
la de producción.

## Slack

1. Crea una aplicación en un espacio de trabajo de prueba. Activa **Socket Mode**
   y genera un token de aplicación con `connections:write`.
2. En **OAuth & Permissions**, añade los permisos de bot `chat:write`,
   `im:history`, `files:read`, `files:write` y `reactions:write`. Para probar salas públicas añade
   `channels:history` y para privadas añade `groups:history`.
3. Activa **Event Subscriptions** y suscríbete a `message.im`. Añade
   `message.channels` y/o `message.groups` para las salas que vayas a probar.
   No hace falta suscribirse también a `app_mention`. Activa **Interactivity**
   para los botones y, en **App Home**, permite escribir en la pestaña de mensajes.
4. Instala (o reinstala si cambiaste permisos) la aplicación. Invita al bot a
   cada sala que quieras usar. En omaBOT, introduce por separado el token de bot
   (`xoxb`) y el de aplicación (`xapp`) **de la misma aplicación**. En la CLI
   los pide en ese orden, cada uno en su línea, sin eco.

[Socket Mode y eventos](https://docs.slack.dev/apis/events-api/using-socket-mode/) ·
[Adjuntos de Slack](https://docs.slack.dev/messaging/working-with-files/)

## Discord

1. Crea una aplicación con bot en el portal de desarrolladores. Activa **Message
   Content Intent** en la sección **Bot**. Deja sin configurar **Interactions
   Endpoint URL** para recibir los botones por Gateway.
2. Instala el bot en un servidor de prueba. En el canal, dale permisos para ver
   y enviar mensajes, leer el historial, adjuntar archivos y añadir reacciones.
   Para responder en
   hilos, necesita **Send Messages in Threads** y acceso al hilo. Para probar
   mensajes privados, permite los DMs al bot en el servidor compartido.
3. Introduce el token de bot en omaBOT. No uses un token de usuario ni lo pases
   como argumento del shell.

[Discord Gateway](https://docs.discord.com/developers/events/gateway) ·
[Interacciones de Discord](https://docs.discord.com/developers/interactions/receiving-and-responding)

## Emparejamiento, salas e hilos

```sh
omabot pasarela slack configurar
omabot pasarela discord configurar
omabot pasarela discord estado
omabot pasarela discord emparejar
```

Envía el código **como texto** al bot en un DM. Para autorizar una sala, habilita
`--grupos` y manda un **código nuevo** junto a una mención al bot en el canal
principal, fuera de un hilo. Usa solo salas de confianza, porque otras personas
con acceso pueden leer las respuestas. El código caduca y se gasta al usarlo.
Solo se atiende a quien emparejó el chat. No se admiten salas externas de Slack
Connect identificadas como tales en el evento.

- En salas se exigen menciones por defecto (`configurar --menciones`).
  `configurar --todos` acepta también mensajes sin mención, **solo del mismo
  remitente emparejado**. Los DMs no necesitan mención.
- Envía `omabot /parar todo` y `omabot /reanudar` como texto si Slack o Discord
  interceptan la barra. También funcionan `/parar` y `/reanudar` cuando llegan
  como texto al bot. No registra órdenes slash nativas.
- Un mensaje aceptado en un hilo nativo de una sala emparejada abre una tarea
  pendiente y vincula su ID al hilo. Las siguientes entradas reutilizan esa
  tarea. La respuesta del bot y los cambios de estado de la tarea vuelven al
  mismo hilo. Esto no asigna la tarea ni crea rama o worktree. El bot sigue
  usando su canal de omaBOT y comparte su contexto entre conversaciones.
  En Slack, comienza el hilo con «Responder en hilo». En Discord crea el hilo
  desde el canal autorizado y concede acceso al bot.
- Las salas no reciben automáticamente mensajes ajenos al hilo ni tarjetas
  globales. En DMs las tarjetas sí llegan automáticamente y permiten pulsar
  opciones. También puedes pedirlas en una sala emparejada con
  `omabot /pendientes`. Los botones de preguntas se firman y solo sirven a la
  persona emparejada, una vez que la tarjeta está entregada y mientras siga
  pendiente. Solo las aprobaciones clasificadas como de riesgo bajo y aptas
  para decidir en grupo, con la petición completa y legible, se pueden votar
  por botón. Los formularios, secretos y permisos protegidos solo indican cómo
  abrir omaBOT (`omabot://abrir`).
- El estado del turno se indica con una reacción del bot en el mensaje original.
  El botón **Parar** aparece en una respuesta al mensaje o en su hilo y se retira
  al terminar. Solo puede usarlo la persona del emparejamiento original y no
  pausa el planificador. Si el servicio no admite reacciones, la entrega de las
  respuestas continúa.
- Los adjuntos tienen un máximo de 10 MiB por fichero en ambos sentidos (o el
  límite local, si es menor) y se leen hasta diez adjuntos por mensaje. No se
  descargan enlaces arbitrarios ni se siguen redirecciones. En Slack, el
  adaptador no puede garantizar una notificación silenciosa.
- `omabot pasarela SERVICIO desemparejar CHAT` revoca el chat. Al cambiar las
  credenciales de Slack o Discord se exige emparejar de nuevo. `quitar` borra
  las credenciales del llavero.

## Comprobación en espacios de prueba

Protocolo manual para un espacio Slack y un servidor Discord desechables.
Usa un daemon de pruebas, motor `fake`, un socket y un directorio de datos
separados. Con cuentas de prueba utiliza el llavero del sistema. Con servidores
simulados utiliza el llavero en memoria que configura `scripts/check.sh`.

| Paso | Resultado esperado |
| --- | --- |
| Configura el servicio desde la CLI, comprueba el estado y desconecta/reconecta la red | Pasa a conectado sin publicar una URL. Vuelve a recibir al recuperar la red |
| Escribe antes de emparejar, empareja en un DM y repite desde otra cuenta y otra sala | Solo el DM y su remitente emparejado activan al bot |
| Activa salas, empareja una, cambia entre menciones y todos | Sin mención no responde en el primer modo. En el segundo tampoco acepta a otros remitentes |
| Escribe dos veces en un hilo, luego en otro. Cambia el estado de la primera tarea desde omaBOT | Las dos primeras entradas reutilizan la tarea. Cada respuesta y cambio aparece en su hilo |
| Prueba `omabot /parar todo`, `omabot /reanudar` y pulsa un botón de una pregunta de prueba | Para o reanuda el planificador y la opción seleccionada cierra la tarjeta |
| Pulsa **Parar** durante un turno largo desde otra cuenta y después desde la emparejada. Repite la pulsación | Solo la cuenta emparejada puede parar ese turno, una vez. La reacción del mensaje original pasa a parado y se borra el panel del hilo |
| Abre una aprobación de riesgo bajo y otra protegida. Responde a la primera con un botón y vuelve a pulsar | La primera se resuelve una sola vez, sin regla permanente. La protegida no muestra la petición ni permite responder fuera de la app |
| Envía un TXT pequeño y otro mayor de 10 MiB. Pide al bot que te devuelva un adjunto de prueba | El pequeño aparece como adjunto y el grande no se importa. La salida respeta el mismo tope |
| Desempareja, escribe de nuevo y quita la pasarela | No atiende al chat. La credencial desaparece del llavero |

Los tests de Rust simulan HTTP y WebSocket. La lista anterior es el protocolo
para verificar contra servicios reales, no evidencia de que se haya ejecutado.
Además, el contrato común tiene un doble determinista en memoria que ejercita
eventos con menciones, dos canales e hilos independientes, y una desconexión
seguida de recepción. Ese doble no abre conexiones ni acredita el comportamiento
de Slack o Discord; la matriz manual sigue pendiente hasta ejecutarla en espacios
de prueba.

## Límites de entrega

Las respuestas finales, los adjuntos, los avisos y las tarjetas reutilizan la
cola SQLite, incluido el tratamiento de un envío incierto que no debe
repetirse. Slack confirma cada sobre al recibirlo en memoria. Si el daemon cae
antes de aplicar el evento, se puede perder esa entrada. Discord reanuda sesión
y secuencia durante reconexiones del mismo proceso; si la sesión se invalida o
el daemon reinicia, no repasa el historial. Ambos descartan IDs repetidos
dentro de la última ventana persistente de 512 eventos. La deduplicación es
acotada y no garantiza entrega exactamente una vez.
