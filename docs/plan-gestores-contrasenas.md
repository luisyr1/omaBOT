# Entrar en una web con un gestor de contraseñas

Propuesta para #1603 y
#208. Estado comprobado en
`origin/main`, `a11a1a508a34`. Requiere revisión antes de repartir los cortes.
Este documento no activa herramientas, cambia permisos ni migra credenciales.

**Primero 1Password en Linux.** La persona elige una entrada en una tarjeta y confirma
un inicio de sesión en una web concreta. El bot puede usar esa entrada sin saber el usuario,
la contraseña ni el código. Si mañana se cambia la contraseña en el gestor, el
siguiente uso lee la nueva. Si se borra la entrada, se vuelve a elegir.

## Qué podemos aprovechar

| Lugar y función actuales | Qué resuelven | Qué falta |
|---|---|---|
| `crates/omabotd/src/tools/secrets.rs`, `request_tool` y `list_tool`. `crates/omabotd/src/hub/botsecrets.rs`, `provide_secret`, `secrets_section`, `secret_env` y `revoke_bot_secret` | #340 permite pedir una variable con una tarjeta privada. `crates/omabot-store/src/secrets.rs`, `upsert_bot_secret`, enlaza metadatos y referencia por bot. El motor recibe la variable en su proceso. | Reutilizar la presentación de la tarjeta. El circuito de variables da acceso al proceso y queda excluido del login. |
| `crates/omabotd/src/secrets.rs`, `new_reference`, `get`, `set`, `delete`. `crates/omabotd/src/hub.rs`, `with_secrets` | Almacén local con Secret Service y doble en memoria. [ADR 0006](adr/0006-secretos-en-llavero.md). | Resolver entradas externas por identidad, sin importarlas al llavero. |
| `crates/omabotd/src/hub/vault.rs`, `site_key`, `vault_save`, `vault_read`, `vault_grant` y `vault_remove` | Un login por dominio exacto. SQLite guarda `credential_vault` con programa, argumentos, referencia y lista de bots. El llavero guarda usuario y contraseña. Sustituir la entrada vacía las concesiones. | Varias cuentas por sitio, destinatarios, caducidad y destino web independiente del programa. |
| `crates/omabotd/src/tools/permissions.rs`, `CAP_VAULT`. `crates/omabotd/src/tools/vault.rs`, `tools`. En el hub, `vault_login` y `run_vault_login` | `vault_login {site}` solo acepta el dominio. Concesión por bot o pregunta de 120 s. Un turno contaminado vuelve a preguntar. Relee la referencia y lanza un programa fijado por la persona con `OMABOT_VAULT_USERNAME` y `OMABOT_VAULT_PASSWORD` tras limpiar el entorno. | El programa puede transmitir esas variables a descendientes. No usarlo para referencias externas ni para el navegador. |
| En ese mismo hub, `scan_pipe` y `audit_vault_engine_output`. `crates/omabotd/src/hub/receipts.rs`, `ReceiptDraft::new` y `receipt_action` | Salida del programa descartada, detección literal incluso entre lecturas, alerta de fuga y recibos. `crates/omabotd/tests/mcp.rs`, `vault_is_write_only_and_audits_destination_leaks`, prueba el destino actual. | Separar el canal de datos del gestor de los diagnósticos. Distinguir acceso solicitado, envío y resultado incierto. |
| `apps/desktop/src/lib/VaultView.svelte`, `save` y `grant`, `QuestionCard.svelte`, rama `fromVault`, y `crates/omabot-cli/src/vault.rs`, `cmd_vault` | [Bóveda](boveda.md) y CLI local. La CLI recoge los valores por entrada estándar. | Selector privado y retirada conjunta sin mostrar valores ni pedir rutas de programas. |
| `crates/omabotd/src/tools/browser.rs`, `admit_tool`, `form_visit` y `approve_form`. En `tools/browser/`, `session.rs::navigate`, `network.rs` (`Network::url`, `fetch`, `Navigation::respond`) y `handoff.rs::run` | [Navegador](navegador.md) aislado, CDP por tuberías, destinos exactos, aprobación por envío y cesión visible. El perfil puede conservar cookies. `form_visit` admite GET y construye el cuerpo antes de aprobar. | Preparar un formulario con huecos y resolverlos después de aprobar. Bloquear las herramientas y capturas durante el relleno privado por CDP. Hoy el navegador del bot bloquea scripts y subrecursos externos. |

## Recorrido desde «Te necesita»

Como referencia de uso, [Grok Bot](https://docs.grok.com/grok-bot/approvals-security-and-privacy.md)
busca primero un acceso guardado, después el gestor y por último ofrece un formulario privado.
En omaBOT la búsqueda empieza en las referencias autorizadas para el bot y el sitio.
No se exploran otras cuentas en segundo plano.

1. **Primera vez.** «Atlas quiere entrar en **cuentas.example** para consultar tus facturas.
   Solo esta vez. La contraseña no aparecerá en el chat». El propósito del bot se muestra
   como texto citado, separado del dominio verificado por el daemon. Acciones
   **Elegir del gestor**, **Escribirla**, **Guardar en el gestor** y **Cancelar**.
2. **Elegir del gestor → 1Password.** «Desbloquea 1Password en su ventana».
   La persona elige cuenta, bóveda y entrada en un selector local. Si hay una sola coincidencia,
   aparece preseleccionada. Se muestran alias y dominio, nunca las notas ni el valor.
   Si falta la integración, **Ver cómo conectarlo** explica cómo activarla en 1Password.
   No hay que pegar una dirección `op://` ni ejecutar una orden.
3. **Confirmar.** «Atlas · Trabajo · https://cuentas.example · Solo esta vez».
   **Entrar una vez** autoriza un único inicio de sesión con usuario y contraseña.
   Si la web los pide por separado, mostrar el progreso con **Enviando usuario**
   y **Enviando contraseña**. Antes de cada paso, revalidar el origen exacto,
   el formulario previsto, la cuenta, la intención, la referencia y la autorización.
   Si algo cambia, detener el flujo. Para iniciar otro hace falta una nueva
   confirmación. **Cambiar quién puede usarlo**
   ofrece un bot, varios o el equipo y muestra los nombres antes de aceptar.
   **Duración** empieza en **Un uso**. Para **Hasta que lo retire** explicar
   «Te preguntaremos antes de cada inicio de sesión. Puedes retirar el acceso en Bóveda».
   Antes de rellenar, avisar «Esta web puede leer lo que escribimos. La sesión
   puede quedar abierta en el navegador de Atlas».
   Con una entrada ya vinculada basta esa tarjeta y el desbloqueo que exija el gestor.
4. **Alternativas.** **Escribirla** abre un formulario privado de un solo uso, sin
   autoguardado, telemetría ni paso por el compositor. Solo pide el login de la web.
   **Guardar en el gestor** abre la interfaz del gestor para crear allí la entrada y
   vuelve a **Elegir**. Nunca se transfiere lo escrito por URL ni portapapeles.
   Si no hay integración, ofrecer **Tomar el control**.
5. **Bóveda → Accesos compartidos.** Por sitio y alias, mostrar quién tiene acceso,
   hasta cuándo, último uso y **Retirar** junto a cada bot y al grupo. Al retirar,
   «Se han bloqueado los próximos usos. Si ya entró, revisa las sesiones en la web».

Objetivo verificable con una persona nueva en Omarchy y el gestor conectado.
Desde el aviso, una selección y una confirmación para una entrada única, sin terminal,
sin copiar secretos ni abandonar la tarea. Medir aparte el desbloqueo del sistema.
Cada nuevo inicio de sesión requiere otra confirmación. Cancelar impide los
pasos pendientes y no revierte lo ya enviado.

## Contrato de la referencia y del uso

Separar tres objetos. Los nombres siguientes son propuestas.

- `LoginRef` persistente. UUID aleatorio, versión, proveedor, identificadores opacos de
  perfil, cuenta, bóveda, elemento y campos, destino HTTPS autorizado y estado.
  Ejemplos conceptuales: `op://VAULT_ID/ITEM_ID/FIELD_ID`, `(server_id, profile_id,
  item_uuid, login.password)`, `(collection_id, entry_uuid, Password)`. Para rutas,
  títulos, correos o identificadores sensibles guardar un localizador privado en el
  llavero y solo su referencia opaca en SQLite. El nombre visible es un alias local.
  No guardar el contenido del elemento, semillas, códigos, claves de sesión, cookies,
  hashes del valor ni respuestas de CLI. La copia de SQLite por sí sola no concede uso.
- `Grant` persistente. ID de concesión, ID y versión de referencia, bots, origen,
  operación (login, código opcional por separado), inicio, vencimiento, usos restantes
  y generación de retirada. Sin comodines. Una referencia puede tener varias concesiones.
- `LoginIntent` efímero. Bot y turno autenticados, referencia y generación, aprobación,
  perfil, navegación, origen, método, acción, identidad del formulario, campos y plazo.
  Usar un identificador aleatorio de un solo uso. Solo vive en memoria. El protocolo
  del bot acepta el sitio y devuelve estados cerrados como `needs_user`, `sent`,
  `denied` o `unknown`. Ni el bot ni una página proporcionan referencias, comandos,
  selectores de destino o un canal al que devolver el valor.

Mantener `vault_login` para el programa heredado. Proponer una acción distinta
`browser_login {site}` bajo **ambas** capacidades `browser` y `vault`, sin activarlas
por defecto. Si coinciden dos cuentas, solo la persona desambigua. Prohibido cambiar
de proveedor, probar la siguiente contraseña o caer en `secret_env` ante un error.
Migración voluntaria, sin trasladar permisos del programa al navegador.

El daemon ofrece internamente `use_login(intent, sink) -> LoginOutcome`. El adaptador
abre los campos solicitados justo antes del uso y los entrega a un único consumidor
interno fijado por la aprobación (relleno CDP o POST privado). Sin API general de lectura, serialización, clonación libre ni
`Debug` del contenido. El canal de datos debe ser privado incluso ante errores.
Eliminar buffers y copias intermedias al salir, también por cancelación. Minimizar la
vida de la memoria y sobrescribir lo controlable. No prometer borrado de copias que
haya hecho el asignador, la biblioteca TLS o el gestor. No registrar en el filtro
global una copia indefinida de cada contraseña leída.

## Adaptadores, por orden de entrega

Las órdenes son especificaciones para los adaptadores y sus dobles, no instrucciones
para pegar en una terminal. Sus salidas pueden contener secretos. Cada palabra es
un argumento, sin shell, interpolación ni historial. Los nombres en mayúsculas se
sustituyen únicamente por identificadores validados. Fijar ejecutable de confianza
fuera de cualquier worktree, entorno vacío con lista mínima para la integración
local, directorio neutro, sin depuración, volcados, archivos de salida o descriptores
heredables. Nunca pasar credenciales, tokens ni claves de sesión en argumentos.
Los identificadores visibles en la lista de procesos han de ser opacos.

Drenar en paralelo ambas tuberías privadas. Limitar tiempo (30 s para leer,
120 s para intervención humana), bytes (64 KiB por campo, 1 MiB para una página
de metadatos) y número de elementos. Ante exceso, salida ambigua, error de
decodificación, cancelación o bloqueo, terminar el grupo y descartar todo. No
interpretar un código de error como contraseña vacía. No recortar espacios del
valor. Aceptar solo formatos cuya delimitación sea inequívoca. Recibir el valor
esperado por stdout del lector es normal. Una copia en stderr, un diagnóstico
mezclado o datos fuera del esquema invalidan el uso. Nunca reenviar ni registrar
salida cruda, aun si el filtro no reconoce nada. Para el selector proyectar solo
alias e identificadores permitidos en la interfaz privada. No guardar el catálogo.

Con `op read --no-newline` la salida es el campo completo. No hay forma general
de distinguir un prefijo de diagnóstico de una parte válida de la contraseña.
Exigir un lector de confianza y un único campo por invocación. Rechazar cualquier
salida en stderr durante esa lectura. No intentar rescatar la última línea.

### 1. 1Password

Requiere la aplicación desbloqueada por la persona y la integración de CLI activada
en **Ajustes → Desarrollador** de 1Password. Autenticación del sistema en Linux.
El daemon no solicita contraseña maestra, Secret Key, token de servicio ni
`OP_SESSION`. No ejecutar `op signin` para sortear un fallo de la integración.

```text
op --version
op account list --format=json
op vault list --account ACCOUNT_ID --format=json --cache=false
op item list --account ACCOUNT_ID --vault VAULT_ID --categories Login --format=json --cache=false
op read --account ACCOUNT_ID --cache=false --no-newline op://VAULT_ID/ITEM_ID/username
op read --account ACCOUNT_ID --cache=false --no-newline op://VAULT_ID/ITEM_ID/password
op read --account ACCOUNT_ID --cache=false --no-newline op://VAULT_ID/ITEM_ID/OTP_FIELD_ID?attribute=otp
```

- Elegir una cuenta ya conectada y fijar su ID en **cada** consulta posterior.
  El selector filtra las URL del elemento por el origen propuesto y muestra la
  coincidencia a la persona. Aceptar solo elementos Login con ID inequívoco,
  campos estándar identificados o ID de campo validado. Si hay sección, incluir su
  ID antes del campo. Construir la URI en el adaptador, sin aceptar consultas libres.
  No pedir el objeto completo ni el campo OTP sin `attribute=otp`.
- Antes y después de leer, comprobar cuenta, elemento, URL y versión con los
  metadatos del gestor. Si cambian entre campos, descartar el conjunto. Si la
  versión instalada no permite comprobarlo, bloquear el uso automático. Al rotar
  la contraseña en el mismo elemento se vuelve a resolver. Cambiar de sitio,
  cuenta o ID exige nueva vinculación.
- La autorización de CLI por cuenta caduca tras 10 min de inactividad o 12 h
  como máximo según la documentación. No asumir que dos procesos comparten
  autorización ni mantenerla viva. **Bloquear** en 1Password y **Desconectar**
  en omaBOT son acciones distintas. Al desconectar, cancelar solicitudes locales
  y retirar concesiones. Ante app cerrada, rechazo, cuenta ausente, elemento
  eliminado o sesión del daemon incompatible, parar con «Abre 1Password y
  confirma el acceso» o «Vuelve a elegir la entrada». Sin reintentos silenciosos.

Referencias de 1Password: [integración](https://developer.1password.com/docs/cli/app-integration/),
[autorización](https://developer.1password.com/docs/cli/app-integration-security/),
[opciones](https://www.1password.dev/cli/reference),
[selección](https://www.1password.dev/cli/reference/management-commands/item),
[referencias](https://developer.1password.com/docs/cli/secret-reference-syntax/) y
[lectura](https://developer.1password.com/docs/cli/reference/commands/read/).

### Corte 0 en paralelo · clave de sesión de Bitwarden y Vaultwarden

Investigación documental, sin ejecutar clientes ni usar cuentas. La
[CLI de Password Manager](https://bitwarden.com/help/cli/) documenta dos
entradas para la clave de sesión de una orden que lee la bóveda. No documenta
un parámetro para leer esa clave por stdin, descriptor, archivo ni llavero.
`bw unlock --raw` permite recoger la salida por tubería. Eso resuelve cómo
recibir la clave una vez, pero no cómo entregársela al siguiente `bw get`.
Con Vaultwarden cambia el servidor, no esta interfaz del cliente.

| Vía | Qué podría ver otro proceso del mismo usuario en Linux | Decisión propuesta |
|---|---|---|
| `--session` | La clave completa en los [argumentos](https://man7.org/linux/man-pages/man5/proc_pid_cmdline.5.html) mientras corre la orden, si puede consultar el proceso. | Descartar incluso sin shell. |
| `BW_SESSION` | La clave en el [entorno inicial](https://man7.org/linux/man-pages/man5/proc_pid_environ.5.html) si el control de acceso de Linux lo permite. También la recibe cualquier hijo que herede ese entorno. | No exportar. Limitarla a un hijo acorta la exposición pero no aísla por sí solo. |
| Tubería privada de salida de `unlock --raw` | Ni argumentos ni entorno contienen el resultado. Quien pueda inspeccionar memoria o duplicar descriptores podría leerlo. | Útil solo para recibir. No hay entrada equivalente documentada en `get`. |
| `--passwordfile`, `--passwordenv`, clave de API o SSO | Las dos primeras exponen la maestra en un archivo legible por el mismo usuario o en el entorno. API y SSO autentican, pero aún requieren desbloqueo para leer. | Ninguna sustituye la clave de sesión. |
| [API local](https://bitwarden.com/help/vault-management-api/) de `bw serve` | Otro cliente local puede intentar operar contra el puerto del servicio desbloqueado sin conocer la clave. Comprobar el encabezado Origin no identifica un proceso local. | Descartar el servidor compartido. |
| [API pública](https://bitwarden.com/help/public-api/) y [Secrets Manager](https://bitwarden.com/help/secrets-manager-cli/) | La primera administra organizaciones sin acceso a las entradas individuales. El segundo usa otros secretos y un token de máquina, también expuesto si se pasa por argumento o entorno. | No dan acceso equivalente a un Login personal. |

**Recomendación.** Mantener la cesión manual para ambos hasta demostrar el
aislamiento del intermediario descrito abajo. No hay una tercera vía documentada
para pasar la sesión a `bw get`. Como alternativa de diseño, un lector en proceso
evitaría argumentos y entorno pero seguiría expuesto a un depurador autorizado.
No se presupone una API compatible ni se propone instalar nada en este corte.
Para aceptar la automatización, exigir con un doble y un observador del mismo
usuario que la clave testigo no aparezca en argumentos, entorno accesible,
descriptores compartidos ni procesos hijos. Probar también el bloqueo al cancelar.
Si falla, ofrecer **Tomar el control**. Esta decisión puede avanzar a la vez que
1Password y no bloquea sus entregas.

### 2. Bitwarden y Vaultwarden

Perfil dedicado por pareja servidor/cuenta, con `BITWARDENCLI_APPDATA_DIR` distinto,
privado y fuera del árbol de trabajo. No reutilizar la sesión personal de la CLI.
Para Bitwarden usar el servidor oficial de la región elegida. Para Vaultwarden
la persona fija previamente su URL HTTPS, por ejemplo `https://claves.example`.
Validar certificado y origen, incluidos los endpoints de identidad y API. Sin
redirecciones a terceros, cambios de servidor por el bot ni excepciones TLS.
Esto no añade el servidor a los dominios permitidos del navegador.

```text
bw --version
bw config server
bw config server https://claves.example
bw status
bw login --raw
bw unlock --raw
bw sync
bw get item ITEM_UUID
bw get totp ITEM_UUID
bw lock
bw logout
```

- `config server URL` solo en un perfil desconectado y por decisión humana.
  `status` comprueba servidor, estado e ID de usuario antes de operar. Para
  cambiar de cuenta usar otro perfil. No modificar uno activo. Probar compatibilidad
  de versión con [Vaultwarden](https://github.com/dani-garcia/vaultwarden)
  de forma separada. Si el servidor cambia, falla la sincronización o no admite
  la operación, cancelar en vez de usar datos locales antiguos o la nube pública.
- La persona interactúa directamente con `bw login --raw` en el primer acceso
  o `bw unlock --raw` si ya está conectada, **en una terminal de confianza del
  gestor**, con stdin del usuario y stdout privado conectado al intermediario
  de sesión. Sin grabar la terminal. La app desbloqueada no desbloquea por sí
  sola la CLI. No pedir la maestra por formulario, archivo ni variable. Si la
  CLI requiere un segundo factor, lo completa la persona en ese mismo diálogo.
- **Condición previa de seguridad.** La [CLI de Bitwarden](https://bitwarden.com/help/cli/)
  usa `--session` o `BW_SESSION`. La primera vía expone la clave en argumentos.
  La segunda permite que la hereden descendientes. No se autoriza ninguna como
  variable exportada del daemon, del shell o del motor. El diseño exige un
  intermediario aislado que reciba la clave por tubería y la limite al proceso
  `bw` de cada operación, con entorno construido para ese hijo, sin posibilidad
  de ejecutar descendientes ni inspección desde el bot. **Hasta demostrar ese
  aislamiento, no habilitar el adaptador CLI**. Si no es viable, preferir una
  API en proceso revisada aparte o la cesión manual. No arrancar `bw serve`.
- Enlazar por UUID elegido en el gestor. Tras sincronizar, `get item` puede
  devolver notas y semilla además del login. Comprobar ID devuelto, tipo,
  cuenta y origen porque la CLI también busca por texto. Extraer exclusivamente
  usuario y contraseña en el intermediario, desechar el resto antes de responder.
  Nunca listar toda la bóveda descifrada. Solo `get totp` para un código autorizado.
- Clave de sesión solo en memoria. Una operación o cinco minutos, lo que ocurra
  antes. `bw lock` al terminar, caducar, retirar o bloquear pantalla. Tras caída,
  bloquear antes de reutilizar el perfil. Si falla, marcarlo inutilizable y pedir
  bloqueo externo. `bw logout` solo al desconectar ese perfil expresamente.
  No prometer que borrar una variable invalide una sesión. Los datos cifrados
  que mantiene la propia CLI pertenecen al perfil del gestor.

### 3. KeePassXC y llavero del sistema

En Linux preferir la [integración Secret Service de KeePassXC](https://keepassxc.org/docs/KeePassXC_UserGuide).
La persona abre su base en KeePassXC, desbloquea allí y elige qué grupo exponer.
Advertir que lo verá el servicio de sesión. No cambiar el proveedor del escritorio
ni desplazar otro llavero. Si hay conflicto, ofrecer cesión manual.

Contrato D-Bus según [Service](https://specifications.freedesktop.org/secret-service/latest/org.freedesktop.Secret.Service.html)
e [Item](https://specifications.freedesktop.org/secret-service/latest/org.freedesktop.Secret.Item.html).
En `org.freedesktop.secrets` abrir `Service.OpenSession` con transporte cifrado
compatible, buscar con `Service.SearchItems(attributes)` y comprobar colección y
atributo estable único acordado al vincular. Ante bloqueo, `Service.Unlock([item])`
y, si procede, `Prompt.Prompt(window_id)` en el escritorio. Revalidar y llamar
`Item.GetSecret(session)`, luego `Session.Close()`. Jamás persistir como ID estable
la ruta efímera del objeto D-Bus. Si no hay UUID estable verificable, exigir nueva
selección. Varias bases se distinguen por colección y entrada, nunca por título.
No solicitar atributos sensibles innecesarios. Sin TOTP automático si solo hay semilla.

Por contraste, `keepassxc-cli show -s -a Password BASE.kdbx GRUPO/ENTRADA`
([manual](https://man.archlinux.org/man/keepassxc-cli.1.en)) abre otra sesión de
base y puede exigir su clave. No usarlo como atajo de la app desbloqueada ni
pasarle la maestra. Para el llavero nativo usar `with_secrets` y `get(reference)`
con un ítem propio por cuenta. No invocar `secret-tool` desde un bot. En ambos
casos limitar a un uso, invalidar al bloquear colección o pantalla, cerrar sesión
o cambiar el propietario del servicio. Si falta o hay dos coincidencias, no elegir
la primera. Retirar un permiso no borra el ítem de la persona.

### 4. pass

`pass show RUTA_OPACA` ([manual](https://man.archlinux.org/man/pass.1.en)) entrega
la entrada completa. Admitir solo una ruta relativa opaca por cuenta en un almacén
preseleccionado mediante `PASSWORD_STORE_DIR`. Sin opciones, recorrido de directorios,
enlaces, extensiones ni portapapeles. Fijar también el perfil GPG. La persona
desbloquea en Pinentry de GnuPG. Aceptar solo el formato acordado de primera línea
de contraseña y una única línea `login: USUARIO` para el usuario, sin interpretar
otras líneas como órdenes. Si la ruta revela datos, el formato es ambiguo, falta la clave o se
cancela el diálogo, detenerse. Una lectura por uso. La caché de `gpg-agent` tiene
su propio plazo. Bloquear omaBOT cancela la concesión local, sin matar el agente
compartido ni garantizar que se haya vaciado su caché.

## Quién puede usar cada entrada

1. **Conceder.** En los cortes 1 a 5 usar la tarjeta privada de #340 y los
   controles actuales de las aprobaciones. Conservar todas las comprobaciones de
   cliente, capacidades, destino, contaminación y vencimiento. El daemon prepara
   el resumen y liga la respuesta de un uso a la operación, referencia, versión,
   bots, origen y duración. Ni el chat ni una decisión del modelo valen como respuesta.
   Si se cancela, caduca o falta la confirmación, denegar. No conceder capacidades.
   La tarjeta comparte el límite del socket actual. Un proceso del mismo usuario
   puede hacerse pasar por un cliente. No demuestra por sí sola presencia humana.
   El canal externo del [ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md)
   queda a decisión de la persona y no condiciona estos cortes. Cuando exista,
   exigirlo con el mismo resumen y desafío ligado a la operación, sin alternativa
   silenciosa por socket. Esto no cambia las reglas de otras acciones protegidas.
2. **Compartir.** Por defecto un bot y un uso. Opciones adicionales de 15 minutos,
   hasta cerrar la sesión, un día o **Hasta que lo retire**. Solo una elección
   expresa permite guardar una concesión sin fecha de caducidad. Persiste entre
   reinicios normales, nunca prolonga el desbloqueo del gestor y exige confirmar
   cada inicio de sesión. En un flujo de dos pasos se reserva un uso para el flujo completo
   y se consume al exponer el primer campo. Solo esa intención puede completar el segundo
   paso tras revalidar la concesión. Selección múltiple y «Equipo actual» crean
   una lista fija de IDs con acceso individual revocable. Un bot nuevo o recreado
   con el mismo nombre no entra. Al salir del equipo pierde acceso. La pantalla
   avisa de bots sin capacidades y los excluye. Nunca compartir cookies entre bots.
   Si ya hay sesión de otra cuenta en el perfil, detenerse y pedir a la persona
   que cierre esa sesión antes de cambiar de cuenta.
3. **Usar.** Comprobar al pedir, al resolver y antes de enviar. Reservar un uso en
   transacción para que dos turnos no gasten el mismo. No mantener el cerrojo
   durante el diálogo o la consulta externa. Bajo el mismo control que la retirada,
   comparar la generación y consumir la reserva al comprometer la primera
   escritura por CDP o el envío del POST privado. El plazo
   efectivo es el menor entre tarjeta, turno, concesión y sesión del gestor.
   Usar reloj monotónico durante el turno. Tras reinicio invalidar intenciones,
   reservas y permisos de sesión. Ante reloj incoherente exigir nueva confirmación.
   Un turno que leyó texto externo no recibe autorización silenciosa.
4. **Retirar.** Incrementar generación, invalidar tarjetas, cancelar lecturas,
   cerrar el contexto y descartar las cookies de esa sesión en el perfil del bot. Repetir al cambiar el destino o la cuenta,
   quitar una capacidad o eliminar el bot. Si la petición ya salió, registrar
   «Envío iniciado, resultado desconocido» y no repetir. La web puede conservar
   una sesión que solo ella permite cerrar. Separar **Retirar acceso** de
   **Desvincular de omaBOT**. Ninguna borra la entrada de un gestor externo.
5. **Registrar.** Antes de leer, crear recibo. Si no se puede, denegar. Añadir
   fecha, ID de operación, bot, tarea, referencia opaca, ID del destino, tipo de
   acción, decisión, plazo y resultado enumerado. Resolver dominio y alias solo
   en la vista privada. Registrar también denegación, caducidad, retirada,
   posible fuga y fallo del proveedor. Sin URL completa, nombre de usuario,
   argumentos, errores originales, valores ni huellas derivadas de ellos.
   Si falta el resultado tras un reinicio, mostrar «No sabemos si se envió».

## Relleno y envío en el navegador

### Camino principal del corte 2 · rellenar en Chromium
El [diseño del corte 2](relleno-1password.md) detalla la autorización de un uso,
las carreras con la retirada y las pruebas previas a habilitarlo.

1. **Reservar.** Tomar en exclusiva el navegador aislado del bot como en
   `browser_handoff`. Antes de leer secretos, bloquear herramientas, capturas,
   eventos hacia el motor y peticiones en cola. Cancelar o drenar las ya iniciadas.
   Usar el perfil de ese bot, nunca el personal. No compartirlo con otro bot.
   El [navegador actual](navegador.md) bloquea scripts. Este corte necesita un
   modo privado limitado a la entrada que permita scripts, recursos y peticiones
   de la aplicación del mismo origen bajo mediación del daemon. Mantener el
   aislamiento de red, DNS e IP pública comprobados en cada conexión. Cortar
   canales no mediados, terceros, descargas y ventanas auxiliares. Si el sitio
   necesita otros orígenes, ofrecer la cesión humana. No ampliar la navegación
   ordinaria del bot.
2. **Identificar.** Obtener por CDP la navegación y el origen efectivo del marco
   superior. Exigir HTTPS válido, puerto normal y host DNS exacto autorizado por
   la persona, el gestor y `OMABOT_BROWSER_DOMAINS`. Comparar orígenes canónicos,
   sin sufijos. Rechazar IP, credenciales en URL, punto final ambiguo y caracteres
   de control. Mostrar también el dominio internacionalizado en ASCII al vincular.
   `example.org`, `login.example.org` y `example.org.falso.invalid` son distintos.
   Rechazar iframes incluso del mismo origen, campos ocultos, ambiguos o duplicados,
   GET con credenciales y destinos ajenos. Comprobar la acción efectiva, incluida
   la base del documento y el botón. No aceptar selectores del modelo.
3. **Confirmar y rellenar.** Vincular la tarjeta al documento, marco, origen,
   destino, campos visibles y propósito del paso. Tras aprobar, comprobarlos
   otra vez, resolver solo los campos de ese paso y revalidar inmediatamente
   antes de escribir y de enviar. El propio daemon escribe por su tubería CDP
   privada en el contexto ligado al documento y activa el envío. Sin puerto
   de depuración, trazas de protocolo, grabación, portapapeles, autoguardado
   ni herramientas del bot. Un cambio de documento invalida los identificadores.
   Bloquear una redirección de origen o reenvío del cuerpo. Si la página pudo
   leer el campo antes de abortar, informar de posible uso y no reintentar.
4. **Dos pasos.** Si la web pide primero el usuario, enviar solo ese campo.
   Para la pantalla de contraseña exigir continuidad de cuenta, intención y
   origen exacto, incluso tras redirección. Identificar el nuevo formulario
   y revalidar la referencia, su versión y la autorización original antes de
   leer la contraseña, sin pedir otra aprobación. Mantener el bloqueo entre
   pasos. Un salto de dominio, caducidad o retirada impide la segunda lectura.
5. **Devolver.** Solo comunicar un estado al bot. No devolver DOM, texto,
   imágenes, consola, tráfico, cookies ni historial de la fase privada. Cerrar la
   pestaña privada sin restaurarla ni permitir volver atrás. Abrir una página
   limpia del mismo origen con ese perfil y comprobar que no quedan campos
   rellenados, copias visibles ni un reto abierto antes de reactivar herramientas
   y capturas. Si no puede comprobarse, conservar el bloqueo y pasar a la persona.
   Un HTTP 200 no acredita el inicio de sesión. Sin señal positiva, devolver
   resultado desconocido. Las cookies quedan en el perfil del bot y pueden
   sobrevivir al reinicio. Retirar el acceso no garantiza cerrar la sesión remota.

**Límite del relleno.** Los scripts de la web legítima ven la contraseña desde
que se escribe, igual que si la tecleara la persona. Pueden copiarla incluso
antes de enviar. Comprobar el origen no protege frente a un sitio comprometido.
El navegador y su canal privado son parte del receptor autorizado durante esta
fase. No se ofrece esta vía a quien necesite mantener el valor fuera de Chromium.

### Opción más estricta · POST privado

Solo con HTML nativo sin scripts y destino inequívoco. Mantener el bloqueo, la
tarjeta y las mismas comprobaciones de origen y retirada. Usar un contexto
efímero sin persistencia. Fijar método POST, ruta, codificación, campos y CSRF.
Resolver los huecos en el transporte del daemon tras aprobar, sin DOM, CDP con
valores ni el `Visit` que copia el cuerpo. Descartar respuesta y cookies al terminar.
Rechazar 307/308, bucles y cambios de origen. En 301/302/303 solo un GET nuevo
a ruta autorizada sin arrastrar cuerpo, parámetros ni cabeceras sensibles. Sin
señal fiable devolver estado desconocido. Nunca pasar de esta opción al relleno
por CDP sin otra elección explícita.

### Segundo factor y cesión

**Código de un uso.** Una solicitud adicional, con permiso específico, para un
reto del mismo origen, cuenta y sesión. Confirmar antes de resolver. Pedir
solo el código actual, nunca la semilla. No cachearlo ni reintentar tras un
timeout. Si se conoce su periodo y quedan menos de cinco segundos, esperar
al siguiente antes de leer y volver a validar el plazo. Si caduca, solicitar
otro acto humano. Sin soporte, CAPTCHA, clave de acceso (WebAuthn), SSO en otro
origen o scripts que requieran salidas no autorizadas, ofrecer **Tomar el control**. Destruir antes los
datos temporales. La persona completa el paso en la ventana visible con su
red normal. Bloquear herramientas y capturas durante la cesión. No copiar valores al perfil personal. Si no se puede aislar la devolución, terminarla
sin reanudar automáticamente la sesión.

## Amenazas y límites que verá la persona

| Situación | Respuesta y límite |
|---|---|
| Una página imita el sitio o cambia el formulario durante la aprobación | Dominio obtenido del navegador, origen y acción exactos, sin marcos y con nueva comprobación tras desbloquear. Una web legítima comprometida puede leer lo que recibe. Solo habilitar destinos de confianza. |
| Un script de la web copia el campo al escribir o lo conserva después | El relleno por CDP expone el valor a ese origen. Bloquear salidas externas, destruir la pestaña y verificar la vista de retorno. Si hay dudas, cesión. El POST privado evita exponerlo al script. |
| Se recupera una sesión abierta desde el perfil | Las cookies permiten actuar sin releer la clave. Separar perfiles, limitar el acceso al sitio tras retirar y avisar de que puede hacer falta cerrar sesiones en la web. |
| Un bot pide «muéstrame la clave», envía una referencia propia o intenta abrir otro destino | Esquema cerrado, sin lectura arbitraria ni ejecución de comandos elegidos por el bot. El modelo solo recibe estado. Retirar capturas y lecturas durante el acceso. Tampoco ofrecer el login a un motor con acceso directo al gestor por shell o bus sin aislamiento demostrado. |
| Una orden imprime el secreto en un error, partido entre bloques o codificado | Canales privados, errores de catálogo y descarte completo incluso de bytes no reconocidos. Detección literal con solape mientras vive el valor y alerta sin contenido. El filtro no garantiza detectar transformaciones. No basar el aislamiento en él. |
| Otro programa del mismo usuario usa el socket, lee el entorno o sustituye una CLI | Verificar procedencia del ejecutable y aplicar los controles de aprobación actuales. Hasta contar con el canal externo, un proceso del mismo UID podría responder a la tarjeta. Separar del bot el bus, las sesiones del gestor y los descriptores. Un programa que controla el escritorio, depura el daemon o ya lee el llavero queda fuera de esta garantía. Política recomendada ante falta de aislamiento: acceso manual. |
| Caída, retirada simultánea o restauración de una copia antigua | Invalidar operaciones en curso. Vincular las concesiones a una generación local ajena al respaldo de SQLite y rotarla al restaurar. Sin ella pedir nueva autorización. Nunca repetir un POST de resultado incierto. |

## Entregas pequeñas y comprobables

Cada fila incluye un resultado utilizable y su condición de aceptación. Las que
siguen a la primera reutilizan el contrato anterior. Se pueden desactivar por
proveedor sin afectar al resto. Usar dobles locales, reloj controlado, transporte
HTTP ficticio y datos sintéticos. Ninguna prueba necesita una cuenta, red real,
una bóveda personal ni el navegador de la persona.

| Orden | Resultado | Prueba de aceptación propuesta |
|---|---|---|
| 0, paralelo | Decidir la vía de sesión de Bitwarden y Vaultwarden con el análisis documental anterior. | Revisar la matriz de exposición con la persona. Documentar la vía descartada y la condición para aceptar el lector sin ejecutar gestores reales. |
| 1 | En Bóveda se puede conectar 1Password, elegir un Login y desvincularlo. La tarjeta muestra «Vinculado», sin ofrecer todavía un envío. | Un `op` simulado con dos cuentas y títulos iguales recibe IDs explícitos. Seleccionar, cancelar, bloquear y volver a abrir. No se lee ningún campo al vincular. SQLite solo conserva la referencia. |
| 2 | Entrar con 1Password por CDP en una web con scripts, en uno o dos pasos del mismo origen. | Con Chromium y gestor simulados, un script observa el campo solo tras aprobar. El bot recibe solo estado. Comprobar ambos pasos y el POST estricto según los casos de abajo. |
| 3 | Compartir una entrada de 1Password con varios bots y retirarla desde la misma pantalla. | Dos solicitudes concurrentes para un uso permiten un solo inicio de sesión. Un miembro nuevo no entra. Retirar uno conserva al otro. «Hasta que lo retire» sobrevive al reinicio y vuelve a preguntar por cada inicio de sesión. Una restauración no revive permisos caducados o retirados. |
| 4 | Completar el segundo paso con código de 1Password o ceder el control. | El doble recibe la petición de código tras confirmar y nunca devuelve la semilla. Probar límite de tiempo, rechazo, código vencido, CAPTCHA y WebAuthn sin capturas. |
| 5 | Escribir una vez o vincular una entrada del llavero local. | Con almacén en memoria, cancelar deja cero escrituras. Un uso manual no persiste. Bloquear la colección entre aprobación y envío corta el acceso. |
| 6 | Usar Bitwarden cuando se demuestre el aislamiento del intermediario. | Doble `bw` con bloqueo, UUID incorrecto, sesión vencida y salida malformada. Intentar iniciar un descendiente debe fallar. Si la clave es observable fuera del lector autorizado, no publicar el acceso automático. |
| 7 | Elegir un servidor Vaultwarden sin modificar Bitwarden. | Dos perfiles con el mismo UUID y servidores distintos no se mezclan. Certificado rechazado, redirección externa y fallo de sincronización cancelan sin consultar otro servidor. |
| 8 | Elegir una entrada de KeePassXC en el grupo expuesto. | Servicio D-Bus simulado con dos colecciones, cambio de propietario y bloqueo a mitad. Nunca elegir por un título repetido ni pedir la clave de la base. |
| 9 | Usar una entrada de pass con Pinentry. | Doble con texto multilínea, ruta inválida, cancelación, salida excesiva y error que repite el valor. Solo el receptor autorizado ve la primera línea. |

**Medición de recursos de otros dominios (corte 2).** Servir una página local
con scripts, hojas de estilo, fuentes, imágenes, marcos y redirecciones de
terceros simulados. Comparar el formulario con y sin cada recurso para medir
cuáles necesita para mostrarse y funcionar. Usar solo valores testigo en memoria.
Comprobar en receptores ficticios el orden de carga, las URL, las cabeceras y los
cuerpos de cada petición y cada salto. Ningún tercero debe recibir testigos,
cookies, credenciales ni datos sensibles en la cabecera `Referer`.

Mantener bloqueados los terceros durante el uso real. Antes de proponer una
excepción, justificar cada tipo de recurso y origen, validar cada destino y
redirección y demostrar que el aislamiento impide leer o reenviar los campos.
La prueba no contacta con dominios públicos ni habilita tráfico externo.

**Casos del corte 2.** Simular capturas ya en vuelo y órdenes durante la fase
privada. Ninguna llega al bot. En dos pasos, comprobar que basta una confirmación
y que, si falla la revalidación del segundo paso, no se consulta la contraseña.
Cambiar la cuenta, la referencia o la intención entre pasos.
Probar cambio de marco, acción, subdominio, salto 307,
retirada durante la lectura y denegación. Ningún destino nuevo recibe datos.
Si persiste un campo relleno en la vista de retorno, la persona recibe
la cesión y el bot sigue bloqueado. Probar retorno limpio con cookies solo en el
perfil correcto, rotación de contraseña y cierre tras fallo. Con POST estricto
el doble HTTP recibe un único envío y el testigo nunca aparece en CDP ni DOM.
En ambos caminos, comprobar con tarjeta simulada la caducidad y el rechazo de
una respuesta repetida o ligada a otro destino sin necesitar el canal futuro.

**Prueba transversal obligatoria antes de habilitar cada uso.** Generar en memoria
valores testigo distintos para usuario, contraseña, código y sesión. Inspeccionar
chat, entrada y salida del motor simulado, MCP, eventos, errores, recibos, log,
SQLite y WAL, ficheros temporales, perfil, argumentos y entorno de procesos ajenos.
Buscar también representaciones codificadas en la prueba. Simular eco en stderr
fragmentado y en la respuesta HTTP. La prueba falla si encuentra cualquier testigo
fuera del lector y del receptor autorizados, si falta el aviso de fuga simulada
o si un segundo intento puede reutilizar la autorización. Comprobar que el mensaje
de fallo de la propia prueba tampoco imprime el testigo.

## Decisiones para la persona

| Decisión pendiente | Recomendación y efecto |
|---|---|
| ¿Qué se entrega primero? | 1Password de escritorio y relleno privado por CDP. Ofrecer POST privado cuando el sitio lo permita. La primera entrega permite vincular y la segunda entrar. Mantener el programa de #208 separado y sin migración automática. |
| ¿Qué cuenta como confirmación humana? | Usar la tarjeta actual para los cortes 1 a 5 y adoptar el canal externo del ADR 0007 cuando esté disponible. La persona decide su implantación. |
| ¿Hasta dónde llega compartir? | Un uso por defecto, equipo congelado en la selección, «Hasta que lo retire» solo por elección expresa, sin TOTP implícito. Confirmar cada inicio de sesión. |
| ¿Crear o modificar entradas externas? | Abrir la interfaz del gestor. Evita permisos de escritura y copias intermedias. Posponer escritura directa y cualquier dependencia nueva hasta revisión expresa. |
| ¿Qué hacer si la CLI no se puede aislar? | Dejar el proveedor en modo manual. Priorizar una integración sin clave de sesión en el entorno si Bitwarden requiere otro diseño. No habilitar servicios, cambiar el llavero del escritorio ni relajar TLS. |
| ¿Cuánto conservar del historial? | Proponer 30 días de recibos mínimos, visibles para la persona, con borrado automático. Separar la retención del historial de la vigencia de los permisos. |
