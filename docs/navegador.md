# Navegador aislado por bot (#206, #207)

El daemon controla Chromium sin ventana mediante CDP por tuberías privadas. No abre un
puerto de depuración ni toma prestada la sesión del navegador personal.

## Activación

1. Ten Chromium instalado y disponible como `chromium` en el entorno del daemon. Si el
   ejecutable de Chromium o Chrome tiene otro nombre, configura `OMABOT_BROWSER_BIN` con
   ese ejecutable. En Linux se requiere `unshare` (util-linux) y que se puedan crear
   espacios de nombres de usuario y red sin privilegios. Si no es posible aislar la
   red, el navegador no arranca. El daemon no desactiva el sandbox de Chromium.
2. En el entorno del daemon, define `OMABOT_BROWSER_DOMAINS` con los dominios públicos
   **exactos** separados por comas. Sin la variable (o con una lista vacía) no se permite
   ninguno. No hay comodines ni permisos implícitos para subdominios. Los saltos por
   redirección también necesitan permiso.
3. En el editor del bot, activa **Navegador aislado** (`browser`). No lo traen los bots
   ni las plantillas por defecto. No lo otorgan las capacidades `web`, `dev` o `review`.

Cada bot tiene su propia página en memoria y su perfil en `<datos>/browser/<id-del-bot>`,
con directorios privados. La página y sus campos se mantienen entre llamadas y turnos
mientras vive el proceso. Las cookies se guardan en el perfil. Incluso una cookie de sesión puede sobrevivir a
un cierre normal, si el sitio y Chromium la conservan. No se conservan pestañas abiertas ni campos rellenados al reiniciar
el daemon. El perfil retirado no se reutiliza para otro bot.

## Herramientas

| Herramienta | Argumentos | Qué hace |
|---|---|---|
| `browser_open` | `url` | Abre un documento HTTP(S) de un dominio permitido. |
| `browser_read` | ninguno | Lee texto visible, selectores CSS y etiquetas básicas de controles. |
| `browser_write` | `selector`, `text` | Rellena un campo de texto sin enviarlo. |
| `browser_click` | `selector` | Abre enlaces, activa casillas, radios o desplegables HTML y, con aprobación, envía formularios. |
| `browser_screenshot` | ninguno | Devuelve la vista actual como imagen JPEG de MCP y una lectura textual para el escáner. |
| `browser_handoff` | `url`, `reason` (`login`, `2fa`, `captcha`), `purpose` (opcional) | Pide que la persona tome el navegador y espera a que lo devuelva. |

Cuando el bot pulsa un botón de envío, el daemon congela el destino, método y campos,
y pregunta a la persona. La tarjeta muestra el origen, método y número de campos, no
sus valores. **Enviar una vez** permite solo ese envío, incluso si es un formulario GET.
Denegar, caducar o interrumpir el turno no lo transmite. No se admite «siempre» ni
concesiones de sesión. El navegador no reenvía el cuerpo tras una redirección ni sigue
redirecciones de un formulario a otro origen.

## Ceder el acceso a la persona

Si un login, 2FA o CAPTCHA impide continuar, el bot puede llamar a `browser_handoff`
desde un turno atendido. El daemon valida la URL inicial con la lista de dominios,
avisa en el chat y en **Te necesita** y pone el turno en **Espera tu decisión**. Si
los avisos de aprobaciones están activados, también llega uno al escritorio.

En la app es una sola tarjeta que cambia de fase. Una frase dice qué bot, en qué web,
para qué y qué tienes que hacer. El dominio destacado es el que ha comprobado el daemon,
con «(sin cifrar)» si la página es HTTP. El motivo (`purpose`, opcional) lo escribe el bot:
va citado, detrás del dominio, en una línea de 120 caracteres como mucho.

1. Pulsa **Tomar el control**. La tarjeta te espera diez minutos. Con **Ahora no** no se
   abre ninguna ventana y se conserva la página que ya tenía el bot.
2. El daemon cierra el Chromium sin ventana antes de abrir un Chromium visible con el
   mismo perfil del bot. Para el escritorio, la ventana es de la clase `omabot-navegador`.
   Comprueba el destino en su barra de direcciones y escribe
   las credenciales o códigos solo allí. Mientras dure la cesión, el daemon
   rechaza todas las llamadas a herramientas MCP de omaBOT de ese bot, incluidas las
   lecturas y capturas. No se conecta a las pestañas de la persona ni captura su
   pantalla, registra pulsaciones o recibe valores de sus formularios. Solo consulta el
   tamaño de la ventana, para saber si sigue abierta. El perfil no guarda contraseñas ni
   recuerda formularios, y Chromium no lo ofrece.
3. Pulsa **Listo, sigue tú** sin cerrar tú la ventana. El daemon cierra
   el Chromium visible y, solo entonces, abre otro sin ventana con el mismo perfil.
   Vuelve por GET a la URL inicial en una pestaña nueva. No reutiliza las pestañas,
   historial de navegación ni campos de la persona como entrada para el bot. El
   mismo turno recibe la confirmación y puede comprobar el resultado con `browser_read`.

La tarjeta dice a qué hora se cierra la ventana y cuánto queda. Son diez minutos, que se
cambian al arrancar el daemon con `OMABOT_BROWSER_HANDOFF_TIMEOUT_S` (600 segundos por
defecto, limitado a 1–1800) y empiezan al publicar la tarjeta, no al arrancar Chromium.
Dos minutos antes del cierre llega un aviso de escritorio si no estás en omaBOT.
**Necesito más tiempo** concede otro plazo entero sin cerrar la ventana.

Si se acaba el tiempo, cierras la ventana o no llega a abrirse, la misma tarjeta lo cuenta
y ofrece **Abrir otra vez**. Si ya habías terminado, pulsa **Listo, sigue tú** sin abrirla.
Mejor no cierres tú la ventana: Chromium olvida entonces las cookies de sesión sin fecha
de caducidad y algunas webs vuelven a pedir el acceso.
El bot no se entera de esos tropiezos: sigue esperando en la misma llamada, hasta una hora
en total. Mientras, su turno deja libre la plaza para otros bots y la recupera una sola vez,
con la ventana ya cerrada. Los plazos y los botones no esperan a esa plaza. El bot, sí. Lo que la web haya guardado con fecha en el perfil se conserva; lo escrito a medias en un
formulario, no.

Con **Ahora no**, **No he podido** o si nadie responde, el bot recibe que no se ha
completado el acceso y el daemon rechaza que lo vuelva a pedir para esa web en el mismo
turno. Si llegas tarde, **Ya puedo, pídemelo otra vez** le manda un mensaje normal y el bot
sigue con la conversación que tenía. Al interrumpir el turno se cierra la ventana. Las
tarjetas no se reanudan tras un reinicio del daemon.

La ventana requiere una sesión gráfica local de Linux (Wayland o X11). Como servicio, el
daemon puede arrancar antes que el escritorio: al abrir cada ventana pregunta por la
pantalla al gestor de servicios de la persona, donde la publica el escritorio (ver
[servicio](servicio.md)).
Las directivas de `packaging/systemd/omabotd.service` permiten abrir la ventana en Wayland.
Con `PrivateTmp`, X11 depende de su socket abstracto y no está comprobado.

Codex y Claude Code reciben un plazo MCP superior al del daemon para que la espera
no se corte antes de devolver el control. En motores con un plazo de MCP más corto,
la espera puede terminar antes. Consulta [la configuración de Codex](https://developers.openai.com/codex/config-reference)
y [las variables de Claude Code](https://code.claude.com/docs/en/env-vars).

La fase visible usa la conexión normal del escritorio para que funcionen scripts y
redirecciones de SSO. La lista de destinos, el aislamiento de red y la aprobación de
formularios vuelven a aplicarse al navegador **del bot** al devolverlo. No se garantiza
reanudar un sitio que depende de una pestaña concreta, de JavaScript o de cookies
que el transporte automatizado no puede reenviar (por ejemplo, las particionadas).
El bloqueo es en las herramientas MCP de omaBOT, no un aislamiento general de
procesos locales del mismo usuario.

## Demo reproducible

Con Chromium disponible, ejecuta desde el repositorio:

```sh
cargo test --locked -p omabotd --lib chromium_completes_search_without_bypassing_approval_or_profile -- --nocapture
```

La demo usa un servidor HTTP local con páginas inventadas y un transporte que se
inyecta **solo en el test**, sin relajar la validación del dominio de producción. En el
perfil del bot, abre el «Catálogo de lunas», ejecuta `browser_read`, escribe «Europa»
en `#q` y pulsa `#enviar`. Primero se rechaza la tarjeta y el servidor no recibe el
formulario. En un turno nuevo, al elegir **Enviar una vez**, el bot extrae con
`browser_read` el dato «Europa orbita alrededor de Júpiter» y obtiene una captura.
El mismo test comprueba el rechazo de destinos no permitidos y que otro bot no
recibe la cookie del perfil de la primera.

Para comprobar el traspaso sin escritorio, estas pruebas usan un doble
de Chromium que solo acepta abrir, medir y cerrar la ventana por CDP:

```sh
cargo test --locked -p omabotd --lib browser::handoff -- --nocapture
```

Para las demos con ventana real (devolver con el botón y tras cerrar la ventana), ejecuta desde una sesión gráfica, con Chromium y
`unshare` disponibles:

```sh
cargo test --locked -p omabotd --lib handoff_visible_ -- --ignored --nocapture --test-threads=1
```

Los tests aceptan las tarjetas por protocolo y abren un formulario ficticio. El sitio
de prueba entrega una cookie de sesión sin fecha de caducidad a la ventana visible.
Al devolverla, el sitio devuelve «Sesión iniciada» a Chromium sin ventana. No se usan
credenciales reales ni se toca el navegador personal.

También puedes usar una instancia de desarrollo aislada con `OMABOT_ENGINE=fake`,
un bot con **Navegador aislado** y un sitio de pruebas público que controles en
`OMABOT_BROWSER_DOMAINS`. Envía al bot el siguiente comando, cambiando la URL por la
de tu sitio, y sigue los pasos de la tarjeta en la app:

```text
/tool browser_handoff {"url":"https://sesion.example/entrada","reason":"login","purpose":"descargar la factura"}
```

## Alcance

Chromium arranca en un espacio de nombres de red propio, sin salida directa. El daemon satisface por CDP
solo la navegación principal que espera. Reutiliza el validador de URL y el
resolutor DNS de `web_fetch`, sin proxies externos, credenciales en URL, puertos no
estándar, redes locales ni reservadas. Revalida el destino en cada redirección
y conecta únicamente a IP comprobadas. Se bloquean scripts, marcos, subrecursos
externos, subidas y descargas. Los formularios admitidos son HTML nativo GET y
POST con codificación URL, sin ficheros. Estas restricciones se aplican al bot, no a
la persona que acepta la cesión.

El texto de la página se marca como no fiable y contamina el turno al leerlo.
Pasa por el mismo escáner de inyección que `web_fetch`. En modo de bloqueo, una
detección en esa lectura retira también la captura. El escáner no hace OCR y no
interpreta instrucciones dibujadas solo en píxeles. La lista de destinos del
navegador no gobierna la salida de red de otras herramientas o del motor.
