# Entrar con 1Password en el navegador del bot

Propuesta para el corte 2 de #1603. Hoy [Bóveda](boveda.md) permite vincular
una entrada. El vínculo identifica la cuenta. **Cada inicio de sesión exige
una decisión nueva**, incluso si solo hay una cuenta disponible.

Este diseño concreta el [plan de gestores](plan-gestores-contrasenas.md).
No habilita el relleno, añade dependencias ni modifica `vault_login`. Compartir,
guardar credenciales, usar otros gestores y pedir códigos quedan para después.

## Qué decide la persona

El bot pide `browser_login {site}`. El daemon rechaza argumentos adicionales,
exige las capacidades `browser` y `vault`, un turno activo y un perfil aislado
propio del bot. Ni el bot ni la web eligen la cuenta, los campos que se
entregarán, el destino autorizado o las órdenes del gestor.

Tras reservar e inspeccionar el navegador, una tarjeta privada muestra el bot,
la tarea, el dominio canónico (también en ASCII), el método de entrega, los
campos por paso y el tiempo restante. La persona distingue las entradas
coincidentes por cuenta, bóveda y elemento, incluso con títulos iguales.
Si faltan vínculos, **Abrir Bóveda** termina el intento. Después de vincular
hay que iniciar otra solicitud.

Para el relleno en Chromium, mostrar antes de decidir lo siguiente.

> Los scripts de esta web podrán leer los campos en cuanto se rellenen,
> aunque se interrumpa el envío. El bot puede seguir conectado en su perfil
> después de reiniciar. Si la web pide primero el usuario y después la
> contraseña, este permiso cubre los dos pasos.

Elegir una entrada solo actualiza la tarjeta. **Permitir una vez** confirma el
recorrido mostrado. **Cancelar** lo interrumpe. Mantener los controles de
identidad de la tarjeta y el límite del [ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md).
El desafío de un uso vincula la respuesta con la solicitud. Por sí solo no
demuestra quién responde.

## Estado que conserva el daemon

Cada transición comprueba titularidad de la reserva, turno, vigencia y
cancelación. El plazo termina al primero de los vencimientos de tarjeta,
turno y sesión. Ninguna espera al gestor o a la persona retiene un bloqueo
de base de datos.

| Fase | Condición para avanzar |
|---|---|
| Reserva | Tomar en exclusiva `BrowserHost::admit_tool` y el lugar del bot en `slots`. Una segunda solicitud recibe «ocupado» antes de abrir el gestor. |
| Inspección privada | Bloquear órdenes, capturas y eventos al motor. Cambiar la generación de sesión, drenar o cancelar operaciones previas y descartar respuestas de generaciones antiguas también al entregarlas. |
| Confirmación | Fijar en memoria un `LoginIntent` y aceptar una sola respuesta al desafío vigente. Cambiar la selección invalida el desafío anterior. Rechazar duplicados y respuestas tardías. Registrar la decisión antes de leer. |
| Resolución | Validar el vínculo, la versión y el documento tras el desbloqueo. Resolver únicamente los campos autorizados para este paso. |
| Primera escritura | Bajo el mismo control que la retirada, volver a validar y consumir el permiso al comprometer la primera escritura o el POST. Desde ahí se presume exposición incluso sin acuse. |
| Continuación opcional | Admitir una única transición prevista de usuario a contraseña dentro del mismo intento. La continuación no permite repetir el primer paso. |
| Retorno y cierre | Verificar la vista de retorno. Pasar por el mismo cierre en éxito, error, cancelación o vencimiento. |

`LoginIntent` une el desafío al bot, tarea, turno, perfil y generación,
vínculo y revisión del elemento, origen superior, documento, marco, formulario,
acción efectiva, método, campos, vía de entrega, secuencia permitida y plazo.
La segunda pantalla recibe identificadores nuevos solo tras validar la
transición prevista. Sustituir la pestaña invalida todo el intento.

Si la retirada gana la carrera, impedir la escritura. Si gana la escritura,
impedir los pasos pendientes y advertir que pudo haber exposición. Serializar
también la autorización de cada lectura y envío con la retirada. Cancelar
lecturas en curso y descartar sus resultados tardíos. Nunca reintentar tras
una posible exposición, caída o pérdida de respuesta. Al reiniciar, no
reconstruir permisos a partir de recibos ni reabrir perfiles pendientes de
comprobación al motor.

## Del vínculo al consumidor privado

`password_manager_links` aporta los ID de cuenta, bóveda y elemento. El selector
del corte 1 sigue limitado a metadatos. Su catálogo no acredita la revisión.
Exigir al adaptador una versión verificable del elemento al confirmar y
compararla antes y después de **cada** lectura, junto con los ID, el origen y
la vigencia del vínculo. Una rotación puede aceptarse en otra solicitud.
Si cambia durante el uso, descartar el resultado. Sin versión verificable,
ofrecer la cesión manual antes de leer.

El lector dedicado de `use_login(intent, sink)` entrega cada campo directamente
al consumidor elegido. Prohibir acceso del motor a ese lector y a sus canales,
incluidos errores y salida del proceso. No obtener el objeto completo ni pasar
valores al selector, portapapeles, almacenamiento, trazas o mensajes de error.
Redactar `Debug` de tipos y errores. Al cerrar, cancelar el lector, sobrescribir
los búferes controlables y liberar las copias temporales.

## Dos vías de entrega independientes

En ambas, exigir HTTPS válido en el puerto estándar y coincidencia exacta del
origen superior con el vínculo, el gestor y la lista del navegador. Revalidar
destino, DNS e IP pública en cada conexión y salto. Rechazar marcos secundarios,
ventanas auxiliares, campos de credenciales ocultos, duplicados o ambiguos,
GET con credenciales y destinos externos. Recalcular la acción efectiva con la
base del documento, formulario y botón tras desbloquear y justo antes de cada
escritura y envío. Bloquear en el transporte cualquier desviación, incluidos
307/308 y todo reenvío del cuerpo.

### Chromium con scripts

Usar una pestaña dedicada y CDP privado por tubería. Permitir scripts solo
durante esta fase, con toda salida mediada y limitada al origen autorizado.
Cerrar canales sin mediación y bloquear terceros, descargas y autoguardado.
Sin aislamiento de red comprobable, detenerse antes de rellenar. Mantener
separadas las rutas habituales de evaluación, capturas e historial.

En una pantalla, validar de nuevo entre campos por si la página cambia al
recibir el primero. En dos, consultar y enviar solo el usuario en la primera.
Antes de consultar la contraseña, identificar el nuevo formulario y comprobar
que corresponde a la misma cuenta, origen, versión e intención. Si no se puede
demostrar continuidad o aparece otro reto, interrumpir y ofrecer la cesión.

Destruir la pestaña privada y abrir una vista nueva del mismo origen sin
historial previo. Solo devolver el control automático tras comprobar que no
quedan campos rellenos, ecos ni retos. Ante duda, transferir el bloqueo a la
cesión humana antes de liberar la reserva. Invalidar eventos privados al
cambiar otra vez de generación. Las cookies permanecen solo en ese perfil.
Desvincular impide usos futuros y puede requerir cerrar sesiones en la web.

### POST privado

Ofrecerlo por separado para HTML sin scripts con destino y campos inequívocos.
La tarjeta avisa de que se descartan las cookies y el bot no conservará esa
sesión. Fijar ruta, POST, codificación, campos y CSRF. Construir el cuerpo una
sola vez en el transporte privado efímero, sin copiarlo a `Visit`, DOM o CDP.
Tras el único envío, descartar respuesta y cookies. Nunca cambiar de vía
sin otra confirmación.

## Qué queda al cerrar

El motor recibe solo un estado. Usar `denied` para una negativa previa a la
exposición, `needs_user` si hace falta intervención y `sent` para un envío
confirmado. Si hubo posible exposición sin confirmación, prevalece `unknown`
aunque se ofrezca cesión. Un HTTP 200 no acredita acceso. Sin señal fiable,
devolver `unknown`. La entrega de un estado nunca levanta el bloqueo por sí sola.

El recibo inicial contiene operación, bot, tarea, referencia opaca, instante
y decisión. Sin recibo no se lee. El cierre único añade el resultado y libera
los recursos aun si falla la actualización. Omitir URL completa, alias,
valores y huellas.

## Pruebas necesarias antes de habilitarlo

Usar reloj controlado, dobles del gestor, tarjeta, Chromium y transporte,
y testigos ficticios en memoria. Son criterios pendientes de demostrar.

| Escenario | Evidencia exigida |
|---|---|
| Cancelar, caducar, retirar, repetir respuesta o fallar el recibo | Cero lecturas sin aprobación y recibo. Como máximo una primera escritura. Probar ambos órdenes de la carrera con la retirada. |
| Títulos iguales, rotación y cambio entre pasos | Solo el ID elegido. Cero lecturas de contraseña tras perder continuidad. La nueva versión exige otra solicitud. |
| Una o dos pantallas, cambio de botón, pestaña sustituida, salto 307 | Una confirmación en el recorrido válido. Ningún dato llega a otro destino. |
| Captura en vuelo, error fragmentado, eco o caída tras escribir | Ningún testigo en motor, MCP, eventos, `Debug`, SQLite/WAL, perfil persistente, registros o temporales. Sin segundo intento. |
| Retorno limpio o incierto | Solo el perfil autorizado conserva la sesión CDP. Ante campos o retos pendientes, las herramientas siguen bloqueadas. |
| POST privado | Un envío, sin testigos en DOM, CDP ni historial y sin cookies persistentes. |
| Recursos de terceros | Con receptores locales simulados, comparar con y sin cada script, estilo, fuente, imagen y marco. Inspeccionar URL, cabeceras, cuerpos y saltos. Cero tráfico externo y cero testigos fuera del destino. |

Mantener deshabilitada la entrega hasta demostrar tanto el aislamiento del
lector frente al motor como la mediación completa de red. Si falta alguna
garantía, ofrecer el [control manual del navegador](navegador.md).
