# ADR 0010: Encender el modo Autónomo con la contraseña del equipo

- Estado: aceptada
- Fecha de registro: 2026-12-31
- Relación: concreta el nivel 2 del [ADR 0007](0007-autorizacion-humana-no-es-uid.md) para una sola acción, con una rebaja expresa. No cambia el 0005 ni resuelve el [0008](0008-dialogo-de-fusion-con-polkit.md).

## Contexto

El modo Autónomo (#1765) deja que un bot ejecute órdenes encerradas en su carpeta de trabajo sin preguntar cada una. Si un bot pudiera encendérselo, no serviría de nada. El ADR 0007 exige para esto comprobar el proceso que lo pide y un acto humano con polkit, cuyo texto redacte el daemon.

El ADR 0008 explica que un daemon de usuario no puede poner texto propio en ese diálogo sin una confianza que también tendrían los bots, y que otro proceso del mismo usuario podría llegar a pintar un diálogo ajeno. Por eso allí un texto fijo se descarta para fusionar, donde importa qué PR y qué SHA se aprueban.

La persona aprobó el modo el 31 de diciembre de 2026 con tres condiciones: que publicar una entrega se pregunte, que encenderlo pida la contraseña del equipo y que se apague solo a las 8 horas.

## Decisión

Para encender el modo Autónomo, y solo para eso, se acepta un diálogo de polkit con **texto fijo**:

1. Lo pide la aplicación instalada, comprobada por el daemon antes y después del diálogo. La CLI, las pasarelas, MCP y los bots no pueden pedirlo.
2. La acción `es.omabot.autonomy` exige `auth_self` en la sesión activa, sin guardar la autorización. El daemon consulta primero sin diálogo: si el sistema respondiera «ya autorizado», se niega.
3. El texto dice qué se permite y durante cuánto. **No dice qué bot.** Eso se ve en la aplicación y queda apuntado en la actividad del bot.
4. Dura 8 horas como mucho y no sobrevive a reiniciar el equipo, a cambiar de motor ni a tocar el modo de permisos.
5. Apagarlo no pide contraseña y se admite desde cualquier cliente presentado en el socket normal, y desde un chat emparejado con `/permisos preguntar`. El socket de herramientas de los bots sigue admitiendo solo herramientas: no enciende ni apaga.
6. Sin polkit, sin la política instalada o sin quien pinte el diálogo, no se enciende.

No es un precedente para fusionar ni para otras acciones altas del ADR 0007.

A diferencia del 0007, se admite que los binarios estén en la carpeta de la persona, como ya hace la actualización. En una instalación así, quien pueda reescribir `omabotd` no necesita encender nada.

## Consecuencias

Un bot con shell no puede encenderlo aunque ejecute la aplicación: como mucho abre un diálogo que no puede contestar, de uno en uno y con espera.

Queda por cubrir, y se asume:

- La persona puede escribir la contraseña sin leer, o confirmar un diálogo que no ha pedido. El texto fijo no le dirá para qué bot es.
- Otro proceso del mismo usuario puede imitar el diálogo para robar la contraseña. Eso no depende de omaBOT.
- Otro proceso del usuario que escriba en la base de datos puede marcarlo como encendido. El encierro de las órdenes sigue valiendo, y publicar sigue preguntando.

Se reconsidera si polkit permite texto propio a un servicio de usuario, o si el modo llega a permitir algo fuera del encierro.

## Evidencia

- `crates/omabotd/src/human_act.rs`: la pregunta a polkit y sus códigos.
- `crates/omabotd/src/hub/autonomy.rs`: quién lo enciende, qué lo apaga y la caducidad.
- `packaging/polkit/es.omabot.policy`: la acción y su texto.
- `docs/nucleo.md`, «Encender el modo Autónomo».
