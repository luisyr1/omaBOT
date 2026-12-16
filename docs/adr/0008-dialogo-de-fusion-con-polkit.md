# ADR 0008: Quién puede pedir el diálogo de fusión a polkit

- Estado: propuesta
- Fecha de registro: 2026-12-10
- Relación: precisa el nivel 2 del [ADR 0007](0007-autorizacion-humana-no-es-uid.md) para `approve_merge`, sin sustituirlo.

## Contexto

El [ADR 0005](0005-merge-humano-ligado-a-sha.md) liga la aprobación a repositorio, PR y SHA. El ADR 0007 exige además comprobar el par del socket y obtener un acto humano fuera de él. El diálogo debe mostrar el destino y el SHA comprobados por el daemon, no texto elegido por quien pide la fusión. El daemon corre con el UID de la persona, el mismo que los procesos de los bots. No podemos tratar ese UID como una credencial exclusiva del daemon.

El obstáculo es concreto. La API local de polkit documenta que enviar detalles a `CheckAuthorization` requiere un llamante autorizado. Entre esos detalles está `polkit.message`, que permite personalizar el mensaje. El binario instalado identifica como llamantes de confianza a root y a los propietarios de la acción. Un daemon de usuario al que no se le ha dado esa confianza no puede usar el mensaje dinámico directamente. La propuesta no cambia la autorización actual ni instala nada.

Hoy `approve_merge` comprueba el SHA y la CI, pero un proceso del mismo UID puede pasar la comprobación de cliente con un nombre de `hello` que no sea el del puente MCP. Ninguna de las opciones siguientes elimina la comprobación del par ni la de SHA y CI.

## Opciones

### A. Hacer propietario de la acción al usuario local

La persona instala como administradora una política para una acción exclusiva de omaBOT y añade `org.freedesktop.policykit.owner` para su usuario. En la sesión activa se pide `auth_self`, no `auth_self_keep`, mediante un agente de escritorio. Las sesiones inactivas y los demás usuarios no deben quedar autorizados por defecto. No se añade ningún proceso privilegiado de omaBOT. La política se puede retirar o modificar con los mismos permisos.

El coste es bajo, pero la confianza abarca a todos los procesos de ese UID. Un bot podría solicitar la misma acción con un mensaje inventado, incluso idéntico al de una fusión pendiente. El resultado de su llamada se devuelve a quien llamó por D-Bus. No es una autorización que pueda enviar a omaBOT: la API del daemon no aceptaría comprobantes del cliente y solo continuaría tras el resultado de su propia petición no reutilizable. Esto se apoya en el contrato de llamada y respuesta de D-Bus, no en una prueba de integración con un agente real.

Así se impediría que una aprobación de una llamada ajena fusionase por sí sola, o que bastase con usar la CLI auténtica y el SHA correcto. No se evita inundar la sesión ni engañar a la persona con un diálogo que no pidió. Si coexisten un diálogo inventado y uno legítimo, puede confundirlos. El tope de omaBOT no limitaría las llamadas directas de otros procesos. Además, ser propietario de la acción no decide qué agente presenta el desafío genuino. Sin resolver esa segunda cuestión, A no cumple el ADR 0007.

### B. Intermediario del sistema con identidad propia

La persona instala con permisos de administración un servicio mínimo y una política cuyo propietario es la cuenta dedicada del servicio, no la cuenta que comparten los bots. Un proceso root también podría llamar con detalles, pero no es necesario si una cuenta dedicada puede poseer la acción. El servicio no necesita credenciales de forja ni debe ejecutar órdenes de fusión.

Un socket con `SO_PEERCRED` no basta para autenticar a un daemon del mismo UID que los bots. Tampoco basta una ruta de ejecutable que cualquier proceso pueda lanzar, ni un secreto accesible al mismo UID. Haría falta, por ejemplo, un canal privado entregado por un supervisor confiable a la instancia concreta de un daemon de usuario lanzado y verificado por él. Otra posibilidad es dar al daemon una identidad de sistema separada, pero eso cambia el acceso a worktrees, motores y credenciales y exige un diseño propio. No se ha comprobado ninguna de esas integraciones.

Con el canal correcto, los procesos del mismo UID no podrían pedir mensajes arbitrarios a esta acción ni conseguir que el intermediario se hiciera pasar por el daemon. Eso no protege la selección del agente si el sujeto sigue siendo un proceso del usuario. Aun así pueden invocar flujos legítimos de la app o CLI y provocar solicitudes genuinas, y la persona puede confirmar una sin leer. El coste es el mayor: instalación, actualizaciones conjuntas, fuente de confianza adicional y pruebas de identidad, caída y recuperación. Si se usa root también aumenta el impacto de un error del servicio. Retirarlo es posible, pero obliga a desinstalar o desactivar el servicio y la política y deja la fusión por omaBOT sin ese segundo nivel.

### C. Texto fijo en polkit y destino mostrado aparte

La persona instala con permisos de administración una acción con un mensaje fijo y `auth_self`, sin propiedad para el UID local. No se envían detalles a polkit. Una vista de omaBOT mostraría el repositorio, PR y SHA desde datos comprobados por el daemon. Para que añadiera garantías, tendría que distinguirse de una ventana que el bot pudiera imitar y vincular cada vista con su diálogo concreto, no ser una notificación cualquiera. Aquí no se ha identificado una vía que demuestre esa vinculación.

Se conserva el acto humano para la solicitud de la que espera respuesta el daemon. No se evita que otro proceso abra el mismo diálogo genérico ni se le permite a la persona distinguir el destino desde el propio diálogo. Pedirle que coteje dos ventanas resulta especialmente frágil si coinciden dos solicitudes. Tal como está planteada, la opción **rebaja el ADR 0007** y requeriría cambiar su exigencia, no presentarse como una implementación equivalente. El coste inicial es bajo y reversible retirando la política y la vista, pero una segunda superficie fiable puede elevarlo.

### D. Confirmación desde una pasarela emparejada

Es el camino alternativo del paso 7 del ADR 0007, no el predeterminado. La persona empareja y controla una cuenta o dispositivo ajeno al shell de los bots. No requiere instalar una política de administrador, pero sí configurar y mantener la pasarela y dar de alta la cuenta autorizada. El daemon tendría que emitir desde un canal confiable una tarjeta con repositorio, PR, SHA y un desafío de un solo uso, y aceptar únicamente la confirmación recibida de la cuenta emparejada por la vía propia de la pasarela.

**Qué autentica hoy la pasarela.** El [MAC de las tarjetas](../../crates/omabotd/src/hub/gateways/actions.rs) liga servicio, chat, usuario, emparejamiento, pregunta y opción. Su clave se guarda en SQLite y no es una credencial aislada del mismo UID. El [token de pasarela](../../crates/omabotd/src/hub/gateways.rs) se guarda en el llavero, cuya separación frente a ese UID no se ha demostrado. Poseer el token de un bot de Telegram tampoco equivale a controlar la cuenta emparejada. El [adaptador](../../crates/omabotd/src/gateway/telegram.rs) toma el remitente del callback del proveedor y el Hub comprueba el emparejamiento, la tarjeta entregada, su vigencia y la opción firmada. En la lectura del código no se encontró una entrada del socket que convierta un MAC válido en ese callback. La pasarela no permite fusionar hoy y el hueco sigue en la vía local de `approve_merge`.

**Frontera por demostrar antes de desplegar.**

- **Entrada.** Solo una actualización auténtica del proveedor con el remitente de la cuenta emparejada puede consumir el desafío. No se debe aceptar un callback fabricado por un cliente del socket, un endpoint alternativo controlado por el UID de los bots o una llamada local de `approve_merge` como atajo. El transporte y la identidad del proveedor tienen que mantenerse hasta el punto que valida y consume la respuesta.
- **Credenciales.** Hay que separar del UID de los bots la sesión de la persona y las credenciales o la configuración que permitan cambiar el receptor o simular que una actualización viene del proveedor. Hace falta comprobar qué alcance tiene el token del bot, incluso si se filtra. No se presume que el llavero lo aísle ni que ese token sea la credencial de la cuenta humana.
- **Estado.** El emparejamiento, el destino exacto de la fusión y el consumo del desafío no pueden quedar bajo una escritura que el mismo UID pueda usar para falsificar una confirmación o cambiar su destino. Hay que diseñar un límite de confianza para ese estado y su configuración. La clave MAC actual no lo aporta. Una respuesta válida solo puede consumir, de forma indivisible y una vez, el desafío pendiente de ese emparejamiento para ese repositorio, PR y SHA. Antes de fusionar se vuelven a comprobar la cabecera y la CI.

La prueba negativa se hace desde el UID del bot, con una firma local válida, con el token del bot y por la vía local, sin la cuenta emparejada. Ninguna de esas capacidades, tampoco en conjunto, debe habilitar la fusión. La prueba positiva exige un evento auténtico de la cuenta emparejada y comprueba que no sirve al repetirse, tras caducar o para otro repositorio, PR o SHA. Las pruebas con dobles sirven para comprobar el contrato de omaBOT, no para demostrar por sí solas la separación frente al proveedor real. Hasta demostrar esa frontera, D es una línea de investigación.

D tampoco protege frente a un móvil comprometido ni frente a que la persona confirme una petición engañosa. Añade dependencia de red y otra interacción para cada fusión. Es reversible desemparejando el dispositivo y desactivando el camino remoto.

## Condiciones para A y B

**Sujeto del desafío.** El daemon debe partir del par verificado en el socket, con UID, PID e instante de arranque, y resolver su sesión local activa mediante el gestor del sistema. No debe usar la identidad declarada en `hello` ni confundir el proceso de la app o CLI con el del daemon o el intermediario, que pueden quedar fuera de esa sesión. Si el par no se puede asociar a una sesión válida o esa asociación cambia, se niega. La elección del sujeto cambia qué ámbitos de registro compiten:

| Sujeto | Cuándo se puede interceptar el desafío genuino | Qué queda por asegurar |
|---|---|---|
| Proceso verificado (`unix-process` o nombre de bus que resuelva a él) | Según la revisión del código, un agente no fallback registrado para ese proceso tiene prioridad sobre el agente de sesión. Otro proceso del mismo UID puede ocupar ese ámbito si está libre. Registrar solo para sí mismo no le permite interceptar al par, y no reemplaza un agente ya registrado en el mismo ámbito. | Tener un agente gráfico no reserva el ámbito prioritario del proceso. Hay que asegurar ese ámbito, no solo comprobar que existe un agente de sesión. |
| Sesión explícita (`unix-session`) | La revisión describe una búsqueda de ámbito de proceso para un sujeto de proceso, no para un sujeto que ya es la sesión. Usar la sesión explícita evitaría ese desplazamiento por un agente de proceso, pero no la ocupación previa de un ámbito de sesión libre por un proceso que cumpla las condiciones de registro. Un agente ya registrado en la sesión no se sustituye por otro. | Es una vía candidata si se puede vincular el par a esa sesión y garantizar durante el desafío que el agente de sesión lo arrancó y supervisa un componente confiable. No se ha comprobado esa reserva ni se da por hecho que cualquier registro de otro proceso del UID sea aceptado para cualquier sesión. |
| Unidad de systemd | El binario local indica que los agentes se registran para procesos o sesiones, no para unidades. Usar la unidad como atributo de una regla o comprobar la unidad del llamante no cambia por sí solo a quién se envía el desafío. | Una unidad de sistema protegida podría ayudar a separar al intermediario, pero aún habría que elegir el sujeto de autenticación y asegurar su agente. Una unidad de usuario no es por sí sola una prueba de confianza. |

No se ha encontrado una elección de sujeto que, por sí sola, garantice un agente confiable.

**Presentador del desafío.** Si otro proceso ocupa el ámbito que realmente selecciona polkit, puede recibir el desafío genuino y presentar texto distinto. No puede fingir éxito solo por haberse registrado: según la revisión, la respuesta requiere un componente privilegiado y se valida con la identidad y la cookie. Precisamente por eso una autenticación real puede quedar asociada al desafío genuino aunque la persona haya visto otro texto. La premisa del ADR 0007 de que el bot no controla quién pinta el diálogo dejaría de cumplirse tanto en A como en B.

La garantía exige que el sistema reserve el ámbito efectivo a un agente confiable, incluidos los ámbitos que tengan prioridad, o que dé al daemon una prueba verificable de qué agente recibió y presentó **ese** desafío con el texto correcto. Una comprobación previa de que hay un agente gráfico, un nombre del bus o un PID conocido no impide un cambio entre la comprobación y el diálogo. No se ha identificado una garantía así en el resultado público de `CheckAuthorization` de la instalación examinada. Un intermediario que solo reenvíe la llamada no la añade. Sin esa garantía, A y B quedan pendientes. Desplegarlas igualmente rebajaría el ADR 0007.

**Autenticación nueva.** Con el mismo sujeto y la misma acción, una consulta sin interacción debe responder «necesita autenticación», no «ya autorizado». Luego se permite interacción para una sola solicitud. Se rechazan cancelación, caducidad, ausencia de agente, errores, sujeto cambiado y resultados de autorización temporal. `is_authorized` sin identificador temporal no prueba por sí solo que hubo un diálogo nuevo. El diseño debe verificar además que la política efectiva exige `auth_self` sin concesiones ni modificaciones durante la solicitud y que la autorización procede del desafío nuevo presentado por el agente confiable. La consulta previa ayuda a detectar una política permisiva, pero dos llamadas separadas no prueban esa última propiedad. No se habilita el flujo hasta demostrarla para la política y el agente elegidos.

Tras el diálogo, el daemon volverá a comprobar par, sesión, repositorio, PR, SHA y CI. La fusión enviará el SHA completo y no se reutilizará la autorización. No se ofrecerá `pkttyagent`. La prueba de puesta en marcha debe cubrir un agente ajeno para el mismo sujeto, dos solicitudes simultáneas, una regla que preautorice y una autorización temporal.

## Recomendación pendiente de decisión

**Qué mejora respecto a `hello`.** A añadiría una autenticación real vinculada a la llamada del daemon, pero no aseguraría el texto que vio la persona si se intercepta el desafío. B añadiría además una identidad separada para solicitarlo, sin resolver por ello quién lo pinta. C añadiría un acto humano ante un aviso genérico, pero sin acreditar que la persona vio el destino exacto y con el mismo problema de selección de agente. D añadiría una confirmación vinculada al SHA procedente de otra sesión, si esa sesión y la entrada al daemon están realmente separadas del UID de los bots. En ningún caso basta el nombre de cliente.

**La recomendación cambia.** Investigar primero **D** como posible vía inicial para fusiones, no desplegar A ni B mientras quede abierta la selección del agente. Una cuenta remota separada evita depender de qué agente local pinta el desafío genuino y no instala un servicio privilegiado. A cambio, cada fusión dependería del dispositivo emparejado y de la red. Antes de elegir D hay que demostrar que el shell de un bot no puede leer o usar la sesión remota ni hacer que el daemon acepte una confirmación por el socket local. No basta con esconder un desafío en una tarjeta o firmarlo con una clave local accesible al mismo UID.

Adoptar D como vía inicial requeriría revisar expresamente la **decisión 2** del ADR 0007 para `approve_merge`, su **respuesta 1** que fija polkit por defecto y el orden del **paso 7** de despliegue. No cambia la atadura del par ni la exigencia de aprobar repositorio, PR y SHA. Si se prefiere seguir confirmando en el escritorio, la alternativa es investigar primero cómo reservar o identificar el agente confiable, con A de menor coste o B si se quiere aislar además al solicitante. C no es equivalente.

**Pregunta para la persona: ¿dónde quieres confirmar las fusiones?**

1. **En el chat emparejado.** Revisarías el PR y el SHA en el móvil o la cuenta vinculada y confirmarías allí. Necesitarías el dispositivo y conexión. Solo se desplegaría si se demuestra que los bots no pueden hacerse pasar por esa cuenta.
2. **En el escritorio.** Seguirías viendo y confirmando los datos en un diálogo local, pero no activaríamos la nueva fusión hasta demostrar que el bot no puede controlar quién muestra ese diálogo. Puede requerir instalación adicional.
3. **Aplazar el cambio.** La app y la CLI seguirían comportándose como hoy, con el riesgo documentado de que el nombre de cliente no demuestra que haya una persona.

## Evidencia y límites de la comprobación

- La documentación instalada de libpolkit, `/usr/share/gir-1.0/Polkit-1.0.gir`, describe `check_authorization`, el uso de `polkit.message` y la exigencia de autorización para enviar detalles no vacíos.
- El binario instalado de `polkitd` anuncia en su interfaz D-Bus los parámetros `subject`, `action_id`, `details`, `flags` y `cancellation_id`, y un resultado de esa llamada. Sus diagnósticos indican que solo llamantes de confianza, como root o un propietario, pueden pasar detalles. Las políticas instaladas de `systemd-resolve` usan la anotación de propietario para una cuenta de servicio. Esto comprueba que la instalación conoce el mecanismo, no que omaBOT lo haya probado.
- La versión instalada es polkit 128-1. Su binario contiene los diagnósticos de que solo `unix-process` y `unix-session` admiten registro de agentes, que no se duplica un agente para el mismo sujeto y que se comprueba la coincidencia del usuario. Estos mensajes no demuestran el orden de selección.
- El orden de selección y el riesgo de registro por el mismo UID proceden de la lectura de código upstream aportada en la revisión. Para la comprobación de la versión desplegada, la referencia fija es [la implementación de registro, selección y respuesta en polkit 128](https://github.com/polkit-org/polkit/blob/128/src/polkitbackend/polkitbackendinteractiveauthority.c). El comportamiento con un sujeto de sesión explícito es una inferencia de esa descripción de la búsqueda, no una prueba realizada aquí.
- No se ha invocado polkit, iniciado un agente, abierto diálogos ni instalado políticas. El comportamiento de un agente concreto, el aislamiento de diálogos simultáneos y el funcionamiento de un futuro intermediario quedan por comprobar.
