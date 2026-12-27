# Bóveda

La pantalla **Bóveda** tiene dos partes que no comparten datos ni permisos. Arriba,
las entradas de 1Password que has vinculado. Debajo, los logins que guardas tú en
el llavero de este ordenador.

## 1Password (#1619)

Sirve para decirle a omaBOT qué entrada de 1Password corresponde a cada web. Por
ahora solo eso: no lee ni guarda la contraseña, no da permiso a ningún bot y
todavía no entra en ninguna web. Solo está disponible en Linux y desde la
aplicación de escritorio.

**Una sola vez, en 1Password**

1. Abre la aplicación y desbloquéala.
2. En sus ajustes, en **Seguridad**, activa el desbloqueo con la contraseña o la
   huella del ordenador.
3. En **Desarrollador**, activa la integración con **1Password CLI**. Es un
   complemento oficial que se instala aparte y que omaBOT busca en `/usr/bin/op`.

**Vincular**

1. En **Bóveda**, pulsa **Conectar 1Password**.
2. Escribe la web o pega su dirección entera. Solo se usa el nombre del sitio.
   Si lleva tildes o eñes verás también cómo se escribe en internet (`xn--…`).
3. Acepta en 1Password si pide permiso.
4. Elige la cuenta, si hay varias, y la entrada. Si solo hay una, ya sale elegida.
   Si hay varias, verás un número y el final del identificador de cada una.
   El nombre se muestra solo mientras eliges y se omite si se repite o parece una dirección.
5. Ponle un nombre y pulsa **Vincular**. Queda en la lista como **Vinculada**.

Tienes unos dos minutos para confirmar. Después hay que buscar otra vez, y la
pantalla conserva lo que habías puesto. **Cancelar** funciona en cualquier momento,
también mientras 1Password pregunta. Si la entrada se acababa de
guardar, se quita. Si no consta que la guardara esa petición, no se borra nada y la
pantalla pide que mires la lista. Salir de Bóveda también cancela. Si cierras la ventana en ese mismo
instante, mira la lista al volver a abrirla.

**Desvincular** hace que omaBOT olvide la entrada. En 1Password no se borra nada.

| Qué ves | Qué hacer |
| --- | --- |
| Falta instalar «1Password CLI» | Instálalo con el instalador de programas de tu sistema. El paquete suele llamarse `1password-cli`. |
| 1Password no está disponible | Comprueba que 1Password esté abierto y desbloqueado y que la integración con «1Password CLI» esté activada. |
| 1Password no ha contestado a tiempo | Comprueba si espera tu permiso y vuelve a intentarlo. |
| No se ha podido guardar el vínculo | Comprueba el almacenamiento del ordenador y vuelve a intentarlo. |
| No se sabe si ha llegado a guardarse | Revisa la lista antes de volver a intentarlo. |
| Ya hay otra búsqueda en marcha | Espera a que termine y vuelve a intentarlo. |
| No se pueden distinguir algunas coincidencias | Revisa el listado en 1Password antes de volver a elegir. |
| No hay ninguna entrada para esta web | La web debe coincidir con la apuntada en 1Password: `www.ejemplo.com` y `ejemplo.com` son distintas. Si no aparece ninguna de ninguna web, repasa también la integración. |
| Entradas que no se enseñan | Su título es muy largo o lleva caracteres que no se ven. Cámbialo en 1Password. |
| Este omaBOT todavía no puede conectar 1Password | La aplicación y el servicio son de versiones distintas, o la aplicación se abrió desde otra carpeta. Cierra omaBOT y ábrelo desde el menú de aplicaciones. Si sigue igual, actualízalo. |

Para verificar la pantalla con datos ficticios: a 480 px de ancho, recorre con
Tab y Mayús+Tab los botones, la elección de cuenta y el nombre; confirma con
Intro o Espacio y comprueba que el foco llega al título del error. El texto y las
acciones deben quedar visibles sin desplazamiento horizontal. Repite con plazo
agotado, almacenamiento cerrado y respuesta perdida; esta última debe ofrecer
revisar la lista.

omaBOT guarda la web, el nombre que le pones, la fecha y los identificadores de la
cuenta, la caja fuerte y la entrada. Los títulos y nombres de cuenta solo están en memoria mientras
eliges. La aplicación no los escribe en registros, almacenamiento local, direcciones
ni historial. Detalles en [referencias privadas](protocolo-referencias-gestor.md).

## Logins guardados en este ordenador (#208)

Guarda un usuario y una contraseña por dominio exacto en el llavero del sistema.
La bóveda no es lo mismo que «Secretos» del agente. Una credencial de la bóveda
no se incorpora al entorno del motor ni a las órdenes ordinarias del bot.

1. Abre **Bóveda** en Ajustes y, en **Logins guardados en este ordenador**, guarda el dominio, un programa de confianza
   con ruta absoluta y sus argumentos literales, el usuario y la contraseña.
2. En la configuración del agente, activa **Usar la bóveda de logins**. Está
   desactivado por defecto.
3. Pídele que use el login de ese sitio. El agente llama a `vault_login` con solo
   `site` y recibe un estado con la referencia `«secreto:sitio.invalid»`.
4. Revisa el sitio y el programa de la tarjeta y aprueba o deniega ese uso. Si
   quieres evitar la tarjeta, concede permiso al bot para ese sitio concreto
   desde Bóveda. Puedes revocarlo allí. Sustituir o borrar un login invalida las
   concesiones y las aprobaciones pendientes para el anterior.

También puedes gestionarla con la CLI. `guardar` lee dos líneas de stdin (usuario y
contraseña, sin eco si es un terminal), nunca de los argumentos.

```sh
omabot boveda listar
omabot boveda guardar sitio.invalid /opt/login-helper --site sitio.invalid
omabot boveda conceder sitio.invalid Bot
omabot boveda revocar sitio.invalid Bot
omabot boveda borrar sitio.invalid
```

El helper es responsabilidad de la persona que lo instala. Debe ser de confianza,
estar fuera de los worktrees y hacer el login solo en el sitio configurado. No debe
guardar ni retransmitir los valores o dejar procesos en segundo plano. omaBOT lo arranca sin shell implícito, sin
heredar su entorno ni el directorio de trabajo del bot. Solo recibe los valores
como `OMABOT_VAULT_USERNAME` y `OMABOT_VAULT_PASSWORD`. Los argumentos no se
interpretan ni admiten interpolación del bot. El helper comunica éxito con código
cero, no por el texto de salida. No pongas valores secretos en el programa ni
en sus argumentos. No hay destino de navegador en esta versión. Queda pendiente
ligar el uso de la credencial al formulario y al origen aprobados, y evitar que
el valor reaparezca en el DOM, en capturas, en respuestas del sitio o en
redirecciones. La lista de dominios del navegador no basta para aislar ese flujo.

El daemon descarta stdout y stderr. Si encuentra un valor literal en cualquiera
de los dos, avisa de una posible fuga en el resultado, en la línea de tiempo y en
el log. Las transformaciones del valor no se reconocen, pero tampoco se entrega
ningún byte de salida al motor. Consulta los límites del modelo de confianza en
[amenazas](amenazas.md#bóveda-de-logins).
