# Avisos móviles con ntfy

El daemon puede enviar avisos opcionales cuando queda una aprobación pendiente o un PR está
listo. Configura `OMABOT_NTFY_SERVER` (por ejemplo, `https://ntfy.sh`) y
`OMABOT_NTFY_TOPIC` (letras, números, guion y guion bajo). Si falta cualquiera de las dos
variables, los avisos quedan apagados. El cambio requiere reiniciar `omabotd`.

El mensaje contiene únicamente «Hay una aprobación pendiente en omaBOT.» o «Hay un PR listo en
omaBOT.»; nunca incluye el texto de la pregunta, nombres, enlaces, repositorios ni
identificadores. El daemon no envía credenciales ni sigue redirecciones.

Para revisar la configuración y el resultado sin cuentas reales, sirve una captura ficticia de
la pantalla de configuración del servicio con servidor `https://ntfy.example` y tema
`omabot-demo`, junto a una notificación del cliente titulada «omaBOT» y el mensaje genérico de
aprobación. Usa datos inventados; no hace falta iniciar sesión ni contactar un servicio real.
