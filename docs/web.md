# Interfaz web local

`omabot web` sirve la interfaz instalada en primer plano y conecta sus peticiones con
`omabotd` a través del socket local. Solo escucha en `127.0.0.1`; el puerto se elige al
azar o se fija con `--puerto`. `--abrir` pide a `xdg-open` que abra el enlace. Ctrl+C
cierra el servidor y no detiene ni modifica el daemon.

```sh
omabot web
omabot web --puerto 8765 --carpeta /ruta/a/omabot-web
```

La carpeta predeterminada es `${XDG_DATA_HOME:-~/.local/share}/omabot-web`. Debe contener
`index.html` y los ficheros estáticos de la interfaz. Cada petición se resuelve dentro de
esa carpeta canónica; se rechazan rutas con componentes ascendentes y enlaces simbólicos
que salgan de ella. Si faltan los ficheros, instala la interfaz o usa `--carpeta`.

Cada arranque genera un token nuevo de 256 bits y muestra una URL con el token en el
fragmento (`#t=…`), que no se envía en la petición HTTP. El cliente lo entrega como
primer mensaje del WebSocket. El servidor no lo registra. Se valida `Host` contra el
puerto local y el `Origin` del WebSocket contra los orígenes locales admitidos para
reducir DNS rebinding y CSRF. No se habilita CORS. Las respuestas incluyen CSP,
`nosniff`, `no-referrer` y `no-store`.

El WebSocket `/ws` acepta las órdenes `request`, `request_structured`, `connection`,
`status`, `list_bots`, `list_channels`, `list_messages`, `bot_states`, `send_message`,
`upload_attachment` y `attachment_bytes`. `send_message` usa los argumentos de Tauri
`{channel,text,attachments,mode,inReplyTo,clientId,effort}` y conserva su respuesta
`Accepted`, incluido el resumen para la orden de parar. La subida usa
`{name,mime,data}`, con `data` en base64. `visibility` y `open_url` son locales al cliente
y no se envían al servidor. `request` y `request_structured` reenvían las variantes del
protocolo local igual que la app de escritorio; la lista cerrada se aplica a los comandos
WebSocket, no a las peticiones del protocolo. Los comandos de escritorio que no aparecen
en esta lista responden que no están disponibles en la versión web. Los eventos se envían
como `omabot:event` y los cambios de conexión como `omabot:connection`.

## Modelo de amenazas

El servidor confía en un proceso local que ha recibido el token de este arranque. Un proceso
del mismo usuario que obtiene ese token puede enviar por el puente las mismas peticiones
del protocolo que la app de escritorio; el puente no es una frontera de permisos frente a
ese usuario. El token no se incluye en logs ni errores. Los logs de fallos del puente
registran solo el nombre de la variante `Request`, nunca sus argumentos ni su contenido.
Host, Origin, CSP y el confinamiento de estáticos reducen el riesgo de rebinding, CSRF y
contenido web ajeno, y no sustituyen la autenticación del socket local.

La interfaz web se distribuye aparte de la CLI. Esta orden no descarga, instala ni
actualiza esos ficheros.
