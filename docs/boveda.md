# Bóveda de logins (#208)

Guarda un usuario y una contraseña por dominio exacto en el llavero del sistema.
La bóveda no es lo mismo que «Secretos» del agente. Una credencial de la bóveda
no se incorpora al entorno del motor ni a las órdenes ordinarias del bot.

1. Abre **Bóveda** en la barra lateral y guarda el dominio, un programa de confianza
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
