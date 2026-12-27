# Referencias privadas de 1Password (#1618)

Usar una conexión dedicada al socket de clientes, con el saludo normal de
`omabot-desktop`. El daemon verifica el proceso en cada petición y exige el
ejecutable junto a `omabotd`. Como en la actualización local, admite binarios
escribibles por el usuario. Esperar la capacidad `password_manager_links_v1`
en el saludo antes de mostrar el selector. En macOS no se anuncia y las
peticiones reciben `forbidden`. El socket de herramientas rechaza el protocolo.
No se añaden herramientas MCP, eventos ni permisos.

**Límite de identidad en Linux.** Otro proceso del mismo usuario puede pasar por
el escritorio sin sustituir ningún binario. Puede conectar, dejar el socket a
un hijo y hacer `exec` de `omabot-desktop` antes de que el daemon acepte la
conexión. El par sigue siendo el padre y su instante de arranque no cambia.
El hijo puede ver títulos e identificadores del sitio pedido, listar vínculos
locales, vincular y desvincular. Este protocolo nunca permite leer contraseñas.
La comprobación del proceso no demuestra presencia humana (ADR 0007).

Después del saludo, una línea JSON por mensaje. Tipos privados en
`omabot_proto::vault`, fuera de los mensajes públicos. Ejemplo ficticio de
selección y confirmación, con una petición seguida de su respuesta.

```jsonl
{"id":1,"req":{"type":"manager_select","site":"portal.example"}}
{"kind":"reply","id":1,"reply":{"state":"choices","skipped":0,"items":[{"choice":"01900000-0000-7000-8000-000000000001","account_id":"aaaaaaaaaaaaaaaaaaaaaaaaaa","user_id":null,"vault_id":"bbbbbbbbbbbbbbbbbbbbbbbbbb","item_id":"cccccccccccccccccccccccccc","title":"Portal"}]}}
{"id":2,"req":{"type":"manager_link","choice":"01900000-0000-7000-8000-000000000001","alias":"Casa"}}
{"kind":"reply","id":2,"reply":{"state":"linked","created":true,"link":{"id":"01900000-0000-7000-8000-000000000002","site":"portal.example","alias":"Casa","created_at_ms":42}}}
{"id":3,"req":{"type":"manager_list"}}
{"kind":"reply","id":3,"reply":{"state":"links","links":[{"id":"01900000-0000-7000-8000-000000000002","site":"portal.example","alias":"Casa","created_at_ms":42}]}}
{"id":4,"req":{"type":"manager_unlink","id":"01900000-0000-7000-8000-000000000002"}}
{"kind":"reply","id":4,"reply":{"state":"unlinked"}}
{"id":5,"req":{"type":"manager_cancel"}}
{"kind":"reply","id":5,"reply":{"state":"cancelled"}}
```

- Pedir dominio exacto sin esquema, puerto ni ruta. Mostrar solo las coincidencias
  HTTPS de puerto estándar. Una lista vacía indica que no hay coincidencias.
  Se admite puerto explícito 443 en la URL del gestor. Para dominios
  internacionales pedir la forma ASCII (Punycode), sin punto final.
  Mostrar como texto el título y distinguir homónimos mediante cuenta, usuario,
  bóveda y entrada. Si `skipped` es positivo, avisar de cuántos títulos se
  omitieron por longitud o caracteres no permitidos, sin reproducirlos.
  Nunca registrar el catálogo. Pedir un alias local sin información privada
  (hasta 160 bytes) y confirmar explícitamente el dominio antes de vincular.
- Enviar `manager_link` como siguiente operación privada en la misma conexión
  y completar la confirmación antes de 120 segundos. Cada intento consume la
  selección. El daemon repite el listado y comprueba las URL, el título y
  la identidad antes de escribir. Solo hay un listado en curso por daemon.
  Durante la selección o confirmación, enviar `manager_cancel` sin esperar
  respuesta o cerrar el socket al cerrar la ventana. Cualquier dato entrante
  en esa conexión dedicada interrumpe el listado y termina el grupo de procesos.
  Se responde `cancelled` tanto a la operación interrumpida como a la cancelación
  si sigue abierta la conexión. Cancelar no revierte una escritura ya iniciada.
  `created` indica si esta petición creó la fila. Si falta, se desconoce.
  Repetir el vínculo conserva el ID, la fecha y el alias originales.
- SQLite guarda proveedor, perfil, IDs de bóveda y entrada, dominio, alias,
  fecha e ID local. Los identificadores externos admiten 26 letras ASCII o
  cifras y conservan mayúsculas. Se selecciona por `account_uuid` y se usa
  `user_uuid` si falta o hay varios usuarios en esa cuenta. Sin cuenta,
  `account_id` toma el ID de usuario. Si ambos difieren se guarda el perfil
  como `cuenta:usuario`.
  Listar y desvincular funcionan sin el gestor. Desvincular solo borra esa fila.
  Las copias de seguridad anteriores conservan la referencia.
  La Bóveda de programas y sus concesiones siguen independientes.

## Estados para la pantalla

| Estado | Acción |
| --- | --- |
| `busy` | Otra conexión está listando. Se responde de inmediato, sin hacer cola. Repetir la selección, también si se estaba confirmando. |
| `not_installed` | No se encontró el ejecutable de la CLI en `/usr/bin/op`. Indicar cómo instalarla. |
| `locked` | Respuesta de versiones anteriores ante cualquier salida fallida. Mostrar la misma ayuda que para `unavailable`. |
| `revalidation_failed` | Falló el segundo listado antes de escribir. Mostrar la misma ayuda que para `unavailable`. |
| `timeout` | Se agotó el plazo de 60 s antes de la escritura. |
| `save_failed` | No se inició la escritura porque el almacenamiento está cerrado. |
| `write_unknown` | No se pudo confirmar el resultado del almacenamiento: revisar la lista. |
| `unavailable` | Fallo sin causa comprobada, incluidos salida no exitosa, límites y JSON inesperado. Comprobar también la integración. |
| `ambiguous` | No se distingue el perfil o se repite una entrada de la misma caja. Revisar el listado antes de volver a elegir. |
| `invalid_selection` | Revisar dominio o alias y repetir la selección. También si caducó, cambió o desapareció la entrada. |
| `not_found` | El vínculo ya no existe. Actualizar la lista. |
| `cancelled` | Cerrar sin escribir. |

Los errores del transporte usan el formato habitual (`forbidden`, `bad_request`).
El adaptador ejecuta exclusivamente [account list](https://developer.1password.com/docs/cli/reference/management-commands/account/)
e [item list](https://developer.1password.com/docs/cli/reference/management-commands/item/)
de `/usr/bin/op`, con filtro Login por cuenta y caché de elementos desactivada.
Requiere integración de escritorio. Tanto el daemon como el ayudante redirigen
stderr a /dev/null sin leerlo ni registrarlo. No hereda variables de
sesión de op y no pide campos, elementos completos ni escrituras. Límites de
4 MiB por proceso, 60 segundos por listado conjunto y 500 coincidencias.

## La pantalla (#1619)

`PasswordManager.svelte` habla con `src-tauri/src/manager.rs`, que abre una conexión
propia y solo acepta las cinco operaciones de `ManagerRequest`, desde la ventana
principal. No registra nada y convierte los fallos en motivos cerrados (`offline`,
`unsupported`, `busy`, `not_installed`, `unknown`). Solo el daemon informa de
`timeout`. Si vence la espera del puente, devuelve `offline` al consultar y
`unknown` al escribir. Un rechazo imprevisto al buscar muestra la ayuda de
`unavailable` y permite reintentar. Es una orden de la aplicación: no
necesita capacidades nuevas de Tauri. Al cancelar envía `manager_cancel` y espera
hasta tres segundos la respuesta de la operación. Si ya se había escrito un vínculo,
la pantalla solo lo quita si recibe `created: true` y el ID no estaba en su lista.
Con `created: false` informa del vínculo anterior. Sin respuesta o sin indicador
en un daemon anterior, conserva la fila y pide revisar la lista. Al salir de la vista, recargar o cerrar la ventana se
suelta la conexión. La guía de uso está en [Bóveda](boveda.md#1password-1619).

Límites actuales:

- La CLI no aporta aquí una señal estructurada fiable para distinguir bloqueo e
  integración desactivada. Una salida fallida se presenta como `unavailable`, sin
  interpretar stderr ni el código de salida. La ayuda pide comprobar que 1Password
  esté abierto, desbloqueado y con la integración con la CLI activada.
- Los daemons anteriores agrupan varios fallos en `unavailable`. Al vincular,
  la pantalla trata esa respuesta como escritura incierta y pide revisar la lista.
- Un error de almacenamiento posterior al inicio de la operación es incierto;
  solo una base cerrada asegura que no se inició la escritura.
- Si el gestor ofrece `account_name` como etiqueta válida, el selector la muestra
  en memoria junto al final del identificador, salvo si se repite. Cuando hay
  varias cuentas, todas llevan un número. La etiqueta no interviene en la identidad ni en la revalidación.
  No se usan el correo ni la URL como nombre. Las cajas fuertes siguen sin nombre.
