# API local compatible con OpenAI (#226)

omaBOT puede escuchar peticiones HTTP de clientes compatibles con **Chat Completions**.
Viene desactivada. No hace falta una cuenta ni una clave de OpenAI para hablar con la API
local. Se utiliza el motor configurado en el bot que elijas.

## Activar y conectar

En la app, abre **Ajustes → Pasarelas → API local compatible con OpenAI**. Elige el
puerto, pulsa **Activar** y copia la URL base y el token al cliente. El token solo se
muestra cuando lo pides.

Desde la CLI:

```sh
omabot api activar          # puerto 8749 la primera vez
omabot api activar 8750     # otro puerto si el anterior está ocupado
omabot api estado
omabot api token            # imprime solo la credencial; no la compartas ni la registres
omabot api desactivar
```

Usa como URL base `http://127.0.0.1:8749/v1` (o la que indique el estado). Pon el token
de omaBOT donde el cliente pide la clave de API. Usa `Coordi` como modelo o elige otro
bot por su nombre o UUID. La API solo escucha en IPv4 loopback, en la máquina del
daemon. El puerto `0` pide un puerto libre al sistema y puede cambiar tras un reinicio.
La configuración se conserva entre arranques y el token se guarda en el llavero del
sistema. Desactivar cierra el listener sin borrar la credencial. Si necesitas invalidar
un token filtrado, desactiva la API y elimina su entrada del llavero antes de volver
a activarla.

Ejemplo con un cliente HTTP que no pone la credencial en los argumentos de `curl`:

```sh
printf 'Authorization: Bearer %s\n' "$(omabot api token)" |
  curl -sS -H @- http://127.0.0.1:8749/v1/models

printf 'Authorization: Bearer %s\n' "$(omabot api token)" |
  curl -sS -N -H @- -H 'Content-Type: application/json' \
    -d '{"model":"Coordi","messages":[{"role":"user","content":"Hola"}],"stream":true}' \
    http://127.0.0.1:8749/v1/chat/completions
```

## Contrato y alcance

- `GET /v1/models` lista los bots activos con canal disponible. `POST /v1/chat/completions`
  admite un modelo y entre 1 y 128 mensajes con texto, con un mensaje de usuario al final.
  Admite texto como cadena o lista de partes de tipo `text`. Los mensajes de sistema,
  desarrollador y asistente del cliente se reciben como texto de contexto sin privilegios.
- Con `stream: true`, devuelve SSE con el rol del asistente, los fragmentos de texto, la
  razón de fin y `[DONE]` al completar con éxito. Un turno fallido tras abrir el flujo
  emite un objeto `error` y cierra sin marcarlo como completado. Sin streaming, se
  devuelve una respuesta JSON completa o un error HTTP.
- Ambas rutas exigen `Authorization: Bearer …` y devuelven 401 si falta o no coincide.
  Un JSON que supere los 272 KiB o un texto renderizado que supere los 256 KiB recibe 413.
  Hay hasta cuatro peticiones de chat simultáneas, contando los turnos en cola y los
  que siguen en marcha tras desconectar el cliente. Si se alcanza el tope, la API
  responde 429. Hay además un límite de 32 conexiones y un plazo HTTP de cinco minutos
  para esperar la respuesta. Cerrar el cliente no cancela un turno ya aceptado.
- Cada petición es un turno normal en el canal habitual del bot y queda en su historial.
  No hay una sesión privada por cliente HTTP. Si el bot está ocupado, el chat de la persona
  conserva la prioridad en la cola. Se aplican las capacidades y presupuestos
  configurados, y los permisos se tramitan en omaBOT con el origen externo y
  desatendido `api`. No se interpretan los atajos administrativos del chat y no se
  pueden tramitar aprobaciones desde la API. Un turno HTTP no espera al próximo reinicio
  del límite de uso. Para conocer el motivo de un turno fallido, comprueba el canal del bot.
- Es un subconjunto de Chat Completions. No implementa adjuntos, imágenes, audio, llamadas
  a herramientas declaradas por el cliente, salidas estructuradas, métricas `usage` ni
  ajustes del motor por petición. Si un cliente los envía, retira esos campos. No hay
  CORS, TLS ni superficies HTTP de gestión o aprobación. No publiques el puerto mediante
  un proxy ni túnel. Consulta el [modelo de amenazas](amenazas.md#api-http-local-226).
