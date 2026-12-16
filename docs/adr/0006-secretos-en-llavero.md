# ADR 0006: Secretos persistentes solo en el llavero

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

El daemon administra claves de API de motores y tokens de forja. La base
de datos, los logs, la UI y los respaldos no deben convertirse en copias
del almacén de credenciales.

## Decisión

Las credenciales que administra omaBOT se persisten únicamente en el llavero
del sistema, con `keyring` y Secret Service en Linux. SQLite guarda
referencias opacas. El daemon recupera el secreto cuando hace falta para
autenticar una operación, sin devolver su valor a clientes ni registrarlo.
Los tests pueden usar el backend en memoria, que no persiste.
Cuando el daemon empuja la rama de una tarea, el token llega a `git` por un
`askpass` temporal, nunca en la URL ni en argumentos. El log del daemon
redacta además los patrones de secreto conocidos, como segunda barrera.
Las credenciales que administran CLIs externas quedan fuera de este almacén.

## Consecuencias

Un backup de SQLite no recupera los secretos. Sin llavero operativo o si se
pierde una referencia, hay que volver a configurar las credenciales por una
vía segura. Se hace E/S bloqueante del llavero fuera de la ejecución
asíncrona normal. No usamos un archivo de texto como respaldo.

## Evidencia

- [Backends y referencias opacas](../../crates/omabotd/src/secrets.rs).
- [Selección de backend](../../crates/omabotd/src/config.rs).
- [Lecturas y escrituras aisladas](../../crates/omabotd/src/hub.rs).
- [Push con askpass temporal](../../crates/omabotd/src/devgit.rs).
- [Redacción del log](../logging.md).
- [Persistencia y protocolo de secretos](../nucleo.md).
