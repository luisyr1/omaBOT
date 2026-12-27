# Canal privado de la cuenta de Google (#1654)

Corte 1 del [plan de cuentas reales](plan-cuentas-reales.md): conectar una cuenta y leer la
agenda de hoy para la pantalla. Uso para la persona en [Conectar Google](conectar-google.md).

El canal es el mismo que el de las [referencias de 1Password](protocolo-referencias-gestor.md):
después del saludo de `omabot-desktop`, el daemon comprueba el proceso en cada petición y
exige el ejecutable que está junto a `omabotd`. Anuncia `google_calendar_connect_v1` solo a
ese cliente. Los tipos viven en `omabot_proto::google`, fuera de `Request`, de los eventos y
de MCP. El socket de herramientas no entiende estas peticiones. No hay capacidad de bot ni
herramienta: es el corte 2.

| Petición | Respuesta |
| --- | --- |
| `google_status` | El estado de ahora. |
| `google_connect {key?: {client_id, client_secret}}` | `waiting {auth_url, seconds_left}`. Sin `key` usa la llave guardada, para volver a conectar. Deja el recorrido anterior. |
| `google_wait` | Espera un cambio hasta 20 s y devuelve el estado. |
| `google_cancel` | Deja el recorrido, u olvida el último fallo, y devuelve el estado. |
| `google_confirm {account}` | La persona dice que esa cuenta es suya. Devuelve el estado. Si la conectada ya es otra, no confirma nada. |
| `google_agenda` | `agenda {agenda: {day, events, truncated, unread}}`, en 75 s como mucho. |
| `google_disconnect` | `removed {revoked}`, o `unfinished` a los 110 s: sigue por detrás. |

Los estados son `disconnected`, `waiting`, `connected {account, needs_reconnect, needs_key,
unconfirmed, project}` y
`failed {problem, keyring?}`. `problem` es uno de los motivos cerrados de `GoogleProblem`.
Ninguna respuesta lleva la llave, el permiso ni un texto de error de Google.

## El recorrido

0. Si el llavero está bloqueado, el daemon pide a la persona que lo abra (45 s). Sin llavero
   no se empieza.
1. El daemon genera el verificador PKCE y el `state` (32 bytes al azar cada uno) y abre una
   puerta en `127.0.0.1`, en el puerto que dé el sistema.
2. La aplicación abre `auth_url` con `open_url`, como los demás enlaces. El navegador no
   nace del daemon, así que el aislamiento del servicio no lo afecta.
3. La puerta espera cinco minutos. Solo vale un `GET /` con el `Host` exacto, un `state`
   correcto y un `code` o un `error`, sin repetir. A lo demás contesta que no y sigue
   esperando. La primera respuesta buena la cierra.
4. El daemon canjea el código, comprueba que Google ha dado los dos permisos de lectura y
   guarda. El navegador enseña el resultado en una página de texto fijo.

Si se cancela, vence, falta un permiso, no se entiende de qué cuenta es o no se puede guardar,
no queda nada: el permiso que hubiera llegado se retira en Google.

Una cuenta nueva queda `unconfirmed`. La pantalla la enseña y pregunta si es la suya. Hasta que
llega `google_confirm`, `google_agenda` contesta `unconfirmed` sin pedir nada a Google. Se guarda
en la base de datos, así que la pregunta sigue tras cerrar la aplicación o reiniciar el daemon.
Volver a conectar la misma cuenta ya confirmada no pregunta otra vez; otra cuenta, sí.
Sin `key`, `google_connect` contesta `not_connected` si no hay cuenta e `invalid_key` si la
llave guardada ya no sirve. Solo entonces la pantalla vuelve a pedirla.

Las direcciones de Google son constantes (`Endpoints::google`). Otras solo existen en las
pruebas unitarias (`#[cfg(test)]`). El cliente HTTP exige HTTPS y no sigue redirecciones.

## Las páginas de Google

Consultado el 23 de diciembre de 2026.

- La llave se crea en `/auth/overview/personal?clientType=desktop`. El parámetro sale en los
  enlaces de [la guía de Google](https://developers.google.com/workspace/calendar/api/guides/configure-mcp-server).
  Esa guía añade `isAgent=true` y `apis=ws,wsmcp,tasksmcp`. No se usan: esta llave no es de un
  agente, y las abreviaturas no están documentadas y activarían más de lo que hace falta.
- El calendario se enciende en `/flows/enableapi?apiid=calendar-json.googleapis.com`, el
  enlace de [la guía rápida de Calendar](https://developers.google.com/workspace/calendar/api/quickstart/python).
  No hay una forma documentada de pasarle el proyecto. La pantalla dice el nombre por defecto,
  [`personal-mode-app`](https://support.google.com/cloud/answer/15544987), y el número con el
  que empieza el ID de cliente. Google enseña el de cada proyecto en
  [`/welcome`](https://docs.cloud.google.com/resource-manager/docs/view-update-projects).
- Google pide [llaves separadas](https://support.google.com/cloud/answer/15549257) para el uso
  directo de la persona y para agentes de IA. La de este corte es de uso directo. La del corte
  2 tendrá que ser otra, con la casilla marcada.

## Dónde está cada cosa

- **Llavero:** una entrada con la llave y el permiso de renovación. Van juntos para que se
  guarden y se borren de una vez.
- **Memoria del daemon:** el token de acceso, hasta un minuto antes de caducar.
- **SQLite**, tabla `connections`: id, cuenta, permisos, referencia al llavero, estado, si está
  confirmada y el número del proyecto (el principio del ID de cliente, que no es secreto).
- **Recibos:** `google_conectar` y `google_desconectar`, sin cuenta. Leer la agenda para la
  propia persona no deja recibo.

Los eventos no se guardan ni se registran, y sus tipos redactan `Debug`. Si Google rechaza el
permiso (`invalid_grant`), la cuenta queda en `needs_reconnect` y no se reintenta. Dos
lecturas a la vez hacen una sola renovación.

## Límites

- **Identidad del proceso.** Otro programa del mismo usuario puede hacerse pasar por la
  aplicación con la carrera descrita en las
  [referencias de 1Password](protocolo-referencias-gestor.md). Podría ver la agenda de hoy y la
  dirección de la cuenta, conectar o desconectar, pero no leer la llave ni el permiso por
  aquí. La comprobación no demuestra que haya una persona delante
  ([ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md)).
- **Llavero abierto.** Un programa del mismo usuario puede pedirle entradas al llavero
  ([ADR 0006](adr/0006-secretos-en-llavero.md)). Este canal no lo cambia.
- **El `state` se ve en los argumentos** del programa que abre el navegador mientras arranca.
  Va en la dirección completa, con el desafío PKCE y el ID de cliente. Quien la lea no
  consigue la cuenta de la persona, porque el verificador no sale del daemon. Pero puede
  estropear el intento, o abrir esa dirección con **su** cuenta y hacer que sea la suya la que
  quede conectada. Con una llave en modo personal Google lo rechaza; con una externa, no. Por
  eso se pregunta «¿Es la tuya?», se ofrece quitarla y no se lee nada hasta que conteste.
- **Una cuenta**, de momento. La tabla admite más.
- Solo Linux, y no desde la versión web.
