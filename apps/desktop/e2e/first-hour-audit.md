# Recorrido de la primera hora

La galería monta la `App.svelte` real con respuestas ficticias del puente Tauri. No arranca
el daemon ni representa una captura de la ventana Tauri instalada. En cada caso genera una
imagen ancha (1280×800) y otra estrecha (480×800):

```sh
node e2e/first-hour-capture.mjs --output /tmp/omabot-capturas
```

Este único comando genera las 24 vistas de bienvenida: tres pasos, cuatro estados ficticios
(nada instalado, falta sesión, una IA lista y varias listas) y anchos 1280×800 y 480×800.
El capturador crea un directorio privado corto bajo `/tmp`, lo pasa como
`TMPDIR` a Chromium y usa su subcarpeta `p` como perfil. El perfil y la compilación temporal
se eliminan al terminar, incluso si hay un error; las capturas quedan en `/tmp/omabot-capturas`.
El script prefiere `127.0.0.1`; si el entorno prohíbe abrir sockets, construye una galería
temporal y la abre con `file://`. Chromium conserva el sandbox y usa un perfil temporal.

La ventana Tauri compilada se prueba aparte con `e2e/streaming.py`: abre por defecto
`target/debug/omabot-desktop` (o el de `--bin-dir`) con WebKitGTK, el puente Tauri y un
`omabotd` real con motor falso, perfil y datos temporales. No valida el paquete instalado:
«ventana instalada» queda reservado para una ejecución identificada del binario instalado.
El escenario aislado `onboarding` ejecuta solo el primer arranque:

```sh
xvfb-run -a python3 e2e/streaming.py --scenario onboarding
```

Necesita `tauri-driver`, `WebKitWebDriver` y `xvfb-run`; sin ellos devuelve 77 (omitido).
Guarda capturas `onboarding-*.png` y `onboarding.png` en `target/desktop-e2e-artifacts/` de cada pantalla y
transición: `paso-1-elige-ia`, `ajustes-retomar-guia`, `paso-2-prepara-acceso`
(el motor falso no pide clave: «Motor de pruebas ya tiene acceso» y «Siguiente»),
`paso-3-prepara-coordi`, `chat-coordi`, `forja-opcional` y `equipo-opcional`.
El escenario largo `streaming` ejecuta el mismo recorrido y continúa hasta la primera
respuesta de Coordi:

```sh
xvfb-run -a python3 e2e/streaming.py --scenario streaming
```

Ambos escenarios usan un perfil aislado y `OMABOT_ENGINE=fake`; no necesitan cuentas,
credenciales ni acceso a una forja. La CI ejecuta también el escenario aislado y publica sus
capturas en el artefacto descargable `capturas-onboarding`. La prueba de puente ficticio
`tests/first-use-welcome.test.ts` comprueba que `list_engines` devuelve el catálogo vacío,
muestra cómo instalar un motor y ofrece «Volver a comprobar». El escenario largo guarda además
`primera-respuesta-coordi`.

## Primer encargo de principio a fin

### Sesión continua de #760 tras #851 y #852

Desde `apps/desktop`, con Chromium y ChromeDriver, se puede repetir el escenario
`continua` y guardar las capturas a 480×800 y 1280×800 con este comando.

```sh
OMABOT_JOURNEY_CAPTURES=/tmp/omabot-recorrido node --test --test-isolation=none --test-name-pattern='de la guía a Resultado' tests/first-task-journey.browser.ts
```

Cada ancho abre una sola vez `journey-gallery.html?start=guide` con un perfil nuevo de
ChromeDriver. La app arranca con Coordi sin configurar. En cada paso se comprueban
el tamaño del área de contenido, la identidad del puente ficticio y el ancho del documento,
del contenido principal y del elemento examinado. En Ajustes se comprueban también la
disposición, la navegación y el contenido de la sección. Las capturas son opcionales.

1. Con Coordi solo, elegir Claude Code con «Usar esta IA», «Siguiente» y «Abrir el chat».
   En General se ofrece el primer encargo sin prometer repartirlo.
2. A 480 px, abrir «Menú». La barra pasa de oculta a visible y el chat queda inactivo.
   Pulsar «Ajustes» debe cerrar el menú y reactivar el contenido. A 1280 px, pulsar
   «Ajustes» directamente en la barra, que permanece visible sin botón de menú.
3. En «Bots y permisos» se indica que solo está Coordi. Pulsar «Preparar el equipo».
   La cabecera indica «Ajustes · Bots y permisos» y la propuesta de Redactor muestra
   Claude Code. Pulsar «Añadir Redactor al equipo» y «Continuar al chat». Ambos
   conservan la IA. Coordi ofrece repartir el trabajo y aún no hay envíos.
4. Escribir «Resume en tres puntos la reunión de ayer» y pulsar «Enviar». En «Te necesita», simular
   `askOther()` y `askOffline()` del puente. Tras reconectar, «Responder ahora» enfoca
   la pregunta sobre los asistentes. Pulsar «1 Sí» una vez. Redactor sigue trabajando
   y la pregunta de Coordi sobre la sala queda pendiente.
5. Simular `finish()` y pulsar «Ver el informe en Tareas». En «Resultado» debe caber
   el informe de Redactor con acuerdos, responsables y próxima reunión. Se cuentan una actualización
   de Coordi, una única alta, un envío y una respuesta para `pregunta-asistentes`.

**Límites.** Si faltan Chromium o ChromeDriver o se bloquea el puerto local de Vite,
el caso figura como omitido. El puente simula la IA, el alta, la delegación, las preguntas,
la reconexión y la entrega. Quedan fuera los servicios reales, la ventana Tauri instalada
y la revisión visual manual de las capturas. Se permite desplazamiento vertical para
llegar a los controles del equipo.

### Comprobación anterior por tramos de #760 en `main` (`fcad225f`)

Recorrido por tramos con el puente ficticio, sin repositorio ni daemon. Se compilaron las
galerías en memoria con Vite y se accionaron los controles en JSDOM a 480×800 y 1280×800.
Los dos tamaños dieron los mismos resultados. Se simularon las consultas de ancho y el
desplazamiento. La comprobación cubre texto, selección y llamadas al puente.

| Pasos para repetir | Resultado observado en ambos anchos |
| --- | --- |
| En `first-hour-gallery.html?screen=welcome-engine&state=una-lista`, elegir Claude Code con «Usar esta IA», pulsar «Siguiente» y «Abrir el chat». | La guía distingue la sesión personal activa del acceso aún sin comprobar de Coordi y permite elegir la mascota. Se esperaba el chat, pero aparece «No se pudo preparar el chat». El puente de esta galería no devuelve el bot actualizado. |
| En `team-gallery.html?screen=team&state=solo`, cambiar la IA de Coordi a Codex con la propuesta de Redactor abierta, como en `tests/team-engine-change.test.ts` (#837, `e63c6d6c`). | Con evento, la propuesta cambia de Claude Code a Codex. Sin evento, el primer clic en añadir pide revisar la IA y registra cero altas. Al confirmar la propuesta actualizada se crea un único Redactor con Codex en ambos casos. |
| Pulsar «Continuar al chat» con Coordi solo y repetir tras añadir a Redactor (#834, `a3e0b617`). | En ambos casos aparece «Prueba tu primer encargo». Solo con el compañero confirmado se añade «puedo repartir el trabajo con el equipo». |
| En `journey-gallery.html`, continuar al chat, enviar «Resume en tres puntos la reunión de ayer» y abrir el panel → «Te necesita». Simular `askOther()` y `askOffline()` de `window.__journey`. | Un envío a Coordi. Al reconectar están la pregunta de Coordi sobre la sala y la de Redactor sobre los asistentes. «Responder ahora» selecciona la de Redactor sin enviar nada. |
| Retener la lectura con `holdAttention(true)` y `attentionChanged()`. Pulsar dos veces «1 Sí», pasar a «El bot» y volver a «Te necesita». Liberar con `holdAttention(false)`. | Una llamada a `answer_question` y una respuesta «Sí» para `pregunta-asistentes`. La pregunta no reaparece. La de Coordi sigue pendiente y Redactor vuelve a trabajar. |
| Simular `finish()` y pulsar «Ver el informe en Tareas». | «Resultado» muestra el resumen de Redactor con acuerdos, responsables y próxima reunión. Sigue habiendo un solo envío al chat. |
| Ejecutar aparte `checkRecovery()` de `e2e/task-result-recovery.ts` (#838, `5f6e059a`) sin eventos de entrega ni PR. | «Leyendo» → «No se pudo leer» → «Volver a intentar» recupera el informe de actas sin repetir el encargo. Al pasar de agenda a notas, el fallo tardío de agenda no sustituye el informe de notas. Solo se leen actas dos veces, agenda y notas. |

La sesión continua cubre ahora la primera lectura. Quedan por comprobar la reapertura
del mismo resultado y la visibilidad del reintento. Los informes largos y los filtros
se revisan por separado.

### Cobertura de la galería del encargo

`tests/first-task-journey.browser.ts` recorre con clics, a 1280×800 y 480×800, la galería
`e2e/journey-gallery.html`: equipo recién preparado (Coordi y Redactor) → «Continuar al chat»
sin repositorio → encargo escrito a Coordi → ruta «Coordi → Redactor» con su estado → panel del
bot con «Te necesita» y la actividad del equipo → Tareas desde el propio encargo → informe de
Redactor en «Resultado» sin recargar → vuelta al chat de Coordi. Es una simulación en Chromium
con el puente Tauri falso: no arranca omabotd ni es la ventana instalada. La galería reproduce
lo que hace el daemon con una tarea sin PR: al entregar el informe la tarea sigue `in_progress`,
porque `merged` exige PR.

Con `OMABOT_JOURNEY_CAPTURES=DIR` guarda `primer-encargo-NN-paso-ANCHO.png`. La prueba apunta
lo que vería la persona y falla al final con la lista. Sobre `main` (`7e013e23`) listaba, a 480 px:
nombre de Coordi cortado en la cabecera, «**Redactor**» sin formato en su aviso, título de la
tarjeta fuera del tablero con la actividad abierta, tarjeta «en curso» tras la entrega e informe
ausente en Tareas; a 1280 px, los tres últimos salvo el título. Arreglos: la cabecera baja los
iconos a otra fila antes de cortar el nombre; la puntuación tras `**…**` ya no se toma por una
ruta; Tareas lee los intentos (`list_dispatches`, ya en el protocolo) y muestra «Resultado» con el
informe y el enlace al chat del principal; con una tarea elegida en estrecho se oculta la
entradilla y la tarjeta se lleva a la vista. Una tarea sin PR con el informe entregado sale de
«En curso» a la sección «Entregadas» («informe por revisar» hasta abrir su resultado, luego
«informe visto»; la cabecera dice «N por revisar» o «Todo visto»), solo en la app: el daemon la
sigue teniendo en curso. Sin PR no se muestra «Comprobaciones · Sin datos»; con PR, las comprobaciones siguen.

El caso de arranque vacío de Tareas se audita además en `tests/tasks-live.browser.ts`, con la
`App.svelte` real y datos ficticios del puente Tauri. Recorre siempre ambos anchos (1280×800 y
480×800): primera lectura vacía, salida al chat de Coordi y vuelta con un borrador intacto y cero
envíos, lectura lenta, error, reintento vacío confirmado, desconexión y reconexión con el primer
encargo creado durante el corte. La lectura antigua conserva su propia copia vacía y se libera
después de la lectura nueva con la tarea. Comprueba que la respuesta vacía obsoleta no quite la
tarjeta, que haya una sola tarjeta y que un error posterior conserve la tarea. Guarda capturas de
cada estado a ambos anchos con:

```sh
OMABOT_TASKS_CAPTURES=/tmp/omabot-tareas-carga node --test tests/tasks-live.browser.ts
```

La galería usa un equipo ficticio recién creado, Coordi y un encargo sin repositorio; no arranca
omabotd ni representa la ventana instalada. Las aserciones de ambos tamaños se ejecutan aunque no
se active la captura. La vista ya distinguía correctamente carga, error, vacío y desconexión, así
que no se cambió su comportamiento ni hay una diferencia visual antes y después que atribuir a
este corte. La pantalla esperada es «Cargando las tareas del equipo…» durante una lectura,
«No se pudieron cargar las tareas» con «Volver a intentarlo» tras un fallo inicial, el aviso de
conexión durante el corte y una única tarjeta después de reconectar; un fallo posterior deja la
tarjeta visible con el aviso de lista conservada. La ventana instalada sigue fuera de este alcance.

Segundo caso, `resultado-en-chat`: el informe llega mientras la persona está en el chat, con
otra tarea abierta (la agenda). Antes, el pie decía «2 tareas abiertas» y el globo de Tareas
seguía en 2 tras «Redactor ha terminado». La tarea sigue `in_progress` en el daemon y en la
galería, pero su único paso pendiente es leer el resultado. Ahora sale de las abiertas y, hasta
que se ve su «Resultado» en Tareas, el pie dice «1 resultado por revisar · 1 tarea abierta», el
globo la suma y su etiqueta lo explica. Pulsar el pie abre esa tarea. Una vez visto, queda solo
«1 tarea abierta». Lo visto se guarda por intento en `localStorage` (`omabot.seenResults`). La
tarjeta del encargo en el chat queda en una línea («Redactor · Resumir la reunión de ayer ·
Terminado · 01:06»), sin repetir el título en los detalles, partida en estrecho y con la hora en
24 h, igual que en Tareas.

### «Ahora mismo» en el panel de General

Antes, a 1280 y 480 px, «Ahora mismo» decía «Sin datos de actividad en este canal» con Coordi
recién delegado. En parte era un **defecto de la galería**: respondía `bot_timeline` con una lista
vacía. Pero también había **fallos reales de la app**: el mismo texto servía para un canal sin
actividad y para la falta de conexión; un error de lectura decía «Sin datos de actividad», sin
reintento; no decía quién tenía el encargo ni dónde estaba el informe; y los mensajes salían con el
Markdown a la vista («\*\*Redactor\*\*»).

Ahora la galería simula `bot_timeline` por bot y con canal, con el inicio y el fin de cada turno. Hay entradas de Redactor en su canal
y una de Coordi en otro canal, que General no debe enseñar. También tiene una pregunta ficticia
de Redactor que la prueba pone y quita. El panel distingue estos casos:

- «Conectando con omabotd…» mientras conecta.
- «Sin conexión con omabotd: la actividad vuelve al reconectar», sin datos viejos.
- «Cargando actividad…» mientras lee.
- «No se pudo leer la actividad de Coordi», con «Reintentar».
- «Coordi no ha tenido turnos recientes en este canal» cuando está vacío.

Encima de la actividad, una línea por encargo de los que ya enseña la tarjeta de este chat (misma
regla que el chat: nada de otros canales):

- «Redactor trabaja en «…»» con «Seguir en Tareas».
- «Redactor espera una decisión en «…»».
- «Redactor entregó «…»: el informe está por revisar» con «Ver el informe en Tareas».

Un informe ya visto no se repite.

Tras ver la captura 04, el integrador pidió dos ajustes, ya hechos:

- **«Te necesita» con un solo mensaje de vacío.** Ahora solo queda «Nada pendiente.» en la
  cabecera, sin lista vacía; antes salía también «Nada te necesita ahora mismo». Con una petición
  real, la lista aparece y la pregunta se lee entera. En el panel estrecho antes se cortaba en
  «Redact…»; ahora va en dos líneas: tipo y hora arriba, la petición debajo. La cabecera dice
  «1 cosa pendiente», en singular.
- **«Ahora mismo» sin repetir el chat.** Ya no hay lista numerada de mensajes con horas. Solo
  salen hitos de los turnos del bot en este canal: «Empieza un turno», «Termina el turno»,
  errores y cancelaciones. Sin turnos, una frase y ninguna lista. (Con la primera petición de
  permiso se juntaron en una línea por estado; ver abajo.)

Revisión de Lupa:

- Si una tarea se vuelve a encargar a otro bot (Coordi → Redactor y luego Coordi → Editor), el
  directo de Redactor ya no enseña el intento de Editor. Llegue por evento o por lectura, el
  último intento tiene que cumplir la misma regla del chat; si no la cumple, la tarea se omite.
  General, donde Coordi encargó los dos intentos, sí lo enseña.
- El recorrido entra en Tareas con el botón «Seguir en Tareas» del panel, no por la tarjeta del
  chat. Comprueba que queda elegida la tarea del encargo y que su Actividad se ve.

El recorrido lo comprueba a 1280 y 480 px:

- Primer caso:
  - ni lista vacía ni numerada;
  - un solo vacío en «Te necesita»;
  - la petición ficticia de Redactor visible y, al contestarla, vuelta al vacío;
  - error y reintento, corte y reconexión;
  - cambio a Redactor (su turno empieza y no termina) y vuelta a Coordi.
- `resultado-en-chat` y `reconexion`: el informe por revisar con dos turnos de Coordi y sin
  repetir su aviso, también tras reconectar.

Capturas `primer-encargo-04-panel-actividad`, `-05-panel-peticion`, `-06-panel-actividad-error`,
`-07-panel-sin-conexion` y `-08-panel-actividad-redactor`, más `*-panel-informe-por-revisar-*`.
No cambia ni el protocolo ni los permisos.

### Primera pregunta en «Te necesita»

Escenario `primera-pregunta` del mismo recorrido, a 1280 y 480 px. Con el encargo de Redactor en
curso llega una pregunta de Coordi sin relación con él y, durante un corte, la primera pregunta de
Redactor («¿Incluyo la lista de asistentes?»). La persona la contesta en el panel y el encargo
sigue hasta el informe. La galería contesta como el daemon: una sola vez por pregunta, y simula
fallos de lectura y de respuesta y una lectura retenida.

Sobre `main` (`ed7807aa`), la prueba apuntaba ocho obstáculos en los dos anchos:

- Con la lectura de la bandeja fallida, la cabecera decía «Nada pendiente.», sin «Reintentar».
  El fallo se tragaba y podía ocultar peticiones reales.
- Mientras leía también decía «Nada pendiente.».
- Sin conexión decía «2 cosas pendientes» con los botones apagados y sin explicar por qué.
- «Ahora mismo» decía «Redactor trabaja en …» aunque Redactor esperaba la respuesta.
- Un error al responder decía solo «No se pudo: Error: …».
- Con otra lectura de la bandeja en curso, la pregunta ya respondida seguía con sus botones
  activos. Al pulsarla otra vez, el daemon la rechazaba y quedaba un error a la vista.

Ahora:

- La cabecera distingue «Cargando lo pendiente…», «No se pudo leer lo pendiente.» (con «Puede
  haber peticiones sin ver.» y «Reintentar») y «Sin conexión con omabotd: lo pendiente vuelve al
  reconectar.». «Nada pendiente.» solo sale con la bandeja leída, conectada y vacía. Lo ya leído
  se sigue contando: «2 cosas pendientes · Sin conexión con omabotd: podrás responder al
  reconectar.». Un omabotd que no conoce `attention` sigue dando la bandeja vacía.
- Lo respondido desde el panel sale de la vista en cuanto el daemon lo acepta, aunque la bandeja
  aún no se haya puesto al día; las demás peticiones no se tocan. «Responder» también se apaga
  sin conexión.
- Un error al responder añade «Sigue pendiente; puedes volver a intentarlo.».
- En «Ahora mismo», si el bot del encargo tiene una pregunta o aprobación pendiente: «Redactor
  espera tu respuesta para seguir con «…»: la tienes en «Te necesita».». Al contestar vuelve a
  «Redactor trabaja en «…»» y, al entregar, «Redactor entregó …».

La prueba comprueba además quién pregunta y qué («Pregunta · Redactor: ¿Incluyo…?», entera), que
la pregunta perdida en el corte aparece al reconectar, que con doble pulsación se envía una sola
respuesta (`answers` de la galería) y que la de Coordi sigue pendiente al final. Capturas
`primera-pregunta-NN-*` con `vacio`, `error-lectura`, `cargando`, `pendiente` (a 480 también
`pendiente-ahora-mismo`), `sin-conexion`, `error-respuesta`, `respondida` y `encargo-continua`.
Para el antes se pasó la misma prueba y galería sobre una copia de `main`. No cambia ni el protocolo
ni los permisos; la bandeja sigue siendo la de todo el equipo, como antes.

Tras ver la captura 04, el integrador pidió dos ajustes, ya hechos:

- **«Responder ahora».** Cuando Redactor espera una respuesta, el botón de «Ahora mismo» ya no es
  «Seguir en Tareas». Ahora es «Responder ahora» (nombre accesible: «Responder ahora a Redactor: ir a
  su pregunta en «Te necesita»»). Elige en la bandeja la petición vinculada a ese encargo (ver
  abajo, no basta con que sea del mismo bot), la lleva a la vista por debajo de las pestañas fijas y pone el foco en ella. No responde nada.
  La galería pone primero la pregunta de Coordi, así que es la elegida al llegar. La prueba
  comprueba que el botón elige y enfoca la de Redactor, que la de Coordi sigue pendiente y que no
  se envía ninguna respuesta.
- **El pie sin «+1».** Decía «2 preguntas pendientes · +1», y el «+1» era el bot trabajando. Ahora
  nombra también la segunda cosa con su cantidad: «2 preguntas pendientes · 1 bot trabajando».
  Con tres o más, el resto se cuenta como «N más», y el detalle sigue en el tooltip. Mandan la
  primera (color y destino al pulsar) y el pie parte líneas en estrecho. A 480 la prueba abre el
  menú y comprueba que el pie se ve entero (`pie-preguntas`).

Capturas nuevas: `primera-pregunta-04-pendiente`, `-05-responder-ahora` y, a 480, también
`-05-pendiente-ahora-mismo` y `-07-pie-preguntas`; la numeración de las siguientes se desplaza.

La revisión del PR #778 encontró cuatro fallos, ya corregidos:

- **Borrador compartido.** «Otra respuesta» era un solo texto para todas las preguntas: si fallaba
  el envío y se elegía otra, el texto de una se enviaba con el ID de otra. Ahora cada pregunta
  tiene su borrador (`data-reply-for` con su clave), solo se borra el que el daemon confirma y
  Escape borra solo el suyo. La prueba escribe en la de Redactor, hace fallar el envío, elige la
  de Coordi (campo vacío, «Responder» apagado) y vuelve: el texto sigue en la de Redactor.
- **Pregunta atribuida por bot.** «Ahora mismo» tomaba cualquier pregunta del bot, aunque fuera
  de otro chat u otro encargo. Ahora el daemon vincula cada pregunta al intento del turno
  autenticado que la hizo y lo publica en `task_id` (detalle en `docs/protocolo.md`); la app solo
  dirige «Responder ahora» a una pregunta con el `task_id` de ese encargo. Sin vínculo, la
  pregunta queda en «Te necesita» sin atribuir. Cubierto con dos encargos del mismo bot,
  reasignación, otro bot, sin credencial y reinicio (prueba del daemon) y en la app.
- **Respondida otra vez al volver a montar.** Lo respondido vivía en la vista y se perdía al
  cambiar de pestaña. Ahora vive en el estado de la app hasta que una lectura deja de traerlo.
  Tras un fallo se vuelve a leer la bandeja antes de recomendar: «Sigue pendiente», «Ya no está
  pendiente» o, si no se puede leer, «No se sabe si llegó: comprueba «Te necesita»…». La prueba
  cuenta las llamadas `answer_question` (no lo que acepta la galería) y, con la lectura retenida,
  cambia a «El bot» y vuelve: la respondida no reaparece y sale una sola llamada.
- **Atajos sin conexión.** «1», «a» y «s» llegaban a omabotd aunque los botones estuvieran
  apagados. Ahora cualquier acción comprueba la conexión al ejecutarse y dice «Sin conexión con
  omabotd: no se ha enviado nada.»; el aviso se quita al reconectar. La prueba pulsa los tres
  atajos durante el corte: cero llamadas.

La segunda revisión (sobre `0724a549`) encontró que, al volver a encargar la misma tarea al
mismo bot, la pregunta del intento anterior perdía su vínculo sin que la bandeja lo anunciara: la
huella no incluía `task_id` y el panel seguía con la lectura anterior. Ahora la huella lo incluye
(prueba del daemon con el evento) y la app solo atribuye a un intento preguntas creadas desde su
inicio y aún vigentes; con varias vigentes, la primera de la bandeja. Tras un fallo al responder,
«Sigue pendiente» solo sale con una lectura empezada después del fallo; con otra lectura en curso
dice «No se sabe si llegó» (comprobado en el recorrido con la lectura retenida).

Límites: el vínculo vive en la memoria del daemon (al reiniciarse se pierde y la pregunta queda
sin atribuir) y solo se acredita en el turno que abrió el intento o al que se delegó; una pregunta
de un turno posterior del mismo intento tampoco se atribuye. La pregunta de la galería no es
`grantable`, así que «s» no hace nada en ella; comparte la misma comprobación que los otros.

### Primera petición de permiso en «Te necesita»

Escenario `primer-permiso` del mismo recorrido, a 1280 y 480 px. Con el encargo de Redactor en
curso, Coordi pide abrir `calendario.example` (sin relación con el encargo) y, durante un corte,
Redactor pide escribir `notas/resumen-reunion.md` para el encargo. La galería imita el puente de
permisos del motor: «Permitir» y «Denegar» (la segura), `approval {action: "tool:…", scope}`,
explicación y `grantable`. Decide una sola vez por petición, solo concede «para esta sesión» si se
admite y simula fallos de respuesta y una lectura retenida.

Sobre `main` (`863bcc01`), decidir ya alcanzaba solo la petición pulsada, con una sola llamada
aunque hubiera doble pulsación, y los atajos sin conexión no enviaban nada. La prueba apuntaba
once obstáculos de comprensión en los dos anchos:

- «Ahora mismo» decía «espera tu respuesta» y «Responder ahora» anunciaba «ir a su pregunta»,
  aunque era un permiso.
- La tarjeta no decía qué bot pedía permiso para qué encargo, ni qué hacía cada opción: «1
  Permitir» no decía que era solo esta vez y «Permitir para esta sesión» no decía hasta cuándo ni
  dónde se revoca.
- En una petición sin «para esta sesión» no se explicaba por qué faltaba.
- Tras permitir para la sesión, denegar o permitir una vez, la petición desaparecía sin decir
  qué se había decidido.

Ahora:

- «Ahora mismo» dice «Redactor espera tu permiso para seguir con «…»: lo tienes en «Te
  necesita».» y el botón se anuncia como «ir a su petición de permiso».
- Bajo la explicación de la orden, la tarjeta dice «Redactor pide permiso para seguir con «…».» y
  qué hace cada opción ofrecida: «Permitir una vez» (si vuelve a pedirlo, preguntará otra vez),
  «Permitir para esta sesión» (no volverá a pedir permiso para esa acción y alcance hasta reiniciar
  omaBOT; se revoca en su panel, «Permitido en esta sesión») y «Denegar» (no lo hace y recibe la
  negativa). Sin `grantable` lo dice, y con plazo, la hora y la respuesta con la que se resuelve.
  El botón afirmativo pasa a «1 Permitir una vez». En grupos responde a la primera petición
  y «Aprobar las N» responde al grupo cuando todas admiten esa opción.
- Tras decidir, un aviso (`role="status"`) dice el resultado: «Permitido para esta sesión a
  Redactor: «…». No volverá a preguntar por esto…», «Denegado a Redactor: «…». No lo hará y ya
  tiene tu respuesta.» o «Permitido una vez a Coordi: «…». Si vuelve a pedirlo, te preguntará otra
  vez.». Solo con una de las opciones claras y si el daemon la aceptó; un fallo no lo enseña.
- El error al responder ya no repite «No se pudo: Error: No se pudo…»: dice el motivo una vez y
  si sigue pendiente.

La prueba recorre también: la petición perdida en el corte aparece al reconectar; sin conexión,
`a`, `s` y `d` no envían nada; el fallo al permitir para la sesión no crea concesión y sigue
pendiente; con doble pulsación y la bandeja retenida sale una sola llamada, solo para Redactor y
con `grant`, y la concesión es de Redactor, `tool:Write` y ese fichero; la de Coordi sigue
pendiente. Después deniega otra de Redactor (sin «para esta sesión») y permite una vez la de
Coordi sin crear concesión, y el encargo sigue hasta el informe. Capturas `primer-permiso-NN-*`:
`pendiente` (a 480 también `pendiente-ahora-mismo`), `responder-ahora`, `opciones`,
`sin-conexion`, `error`, `permitido-sesion`, `denegado`, `permitido-una-vez` y
`encargo-continua`. Para el antes se pasó la misma prueba y galería sobre el código de `main`. No
cambia el protocolo, los permisos, las reglas ni el suelo de seguridad: solo textos del panel.

Tras ver las capturas, el integrador pidió tres retoques, ya hechos:

- **La acción en palabras.** El panel decía «no volverá a preguntar por WebFetch en
  «calendario.example»» y la casilla del chat «(tool:WebFetch · calendario.example)». Ahora los dos
  dicen «abrir páginas de «calendario.example»» (`approvalInWords`): escribir, editar o leer un
  fichero, ejecutar una orden, buscar en internet. El alcance va siempre exacto, entre comillas;
  sin traducción conocida queda la herramienta («usar mcp__x en «…»»), nunca `tool:`.
- **«Permitir una vez» también en el chat.** El botón afirmativo de la tarjeta del chat lo dice
  mientras no haya marcada una casilla de «para esta sesión» o «siempre» (con ella, concede más).
- **«Ahora mismo» sin turnos repetidos.** En vez de «Empieza un turno · 01:00 / Termina el turno ·
  01:00» por turno: el turno en curso («Turno en curso · desde 01:00»), los terminados juntos
  («Terminó un turno · 01:00» o «Terminó 2 turnos · el último, 01:06») y cada error o
  cancelación aparte; como mucho tres líneas.

La prueba comprueba la petición de Coordi en el panel y en la tarjeta del chat (sin `tool:` ni
«WebFetch») y las líneas de turnos en los cinco escenarios. Captura nueva a 480:
`primer-permiso-01-tarjeta-chat` (el panel tapa el chat; se pliega para verla), y la numeración
del resto se desplaza.

La revisión de Lupa sobre `406ed20d` encontró tres fallos, ya corregidos:

- **Tecla mantenida (bloqueante).** Con `s` mantenida, al terminar la primera decisión la
  repetición elegía la tarjeta siguiente y la concedía también, incluso tras un corte. Ahora las
  repeticiones (`repeat`) de `a`, `d`, `s` y `1`–`9` se ignoran antes de elegir la tarjeta: cada
  decisión exige una pulsación nueva. La prueba envía repeticiones al reconectar (cero llamadas) y
  mantiene `a` sobre la de Coordi: solo se decide esa y la de Redactor sigue pendiente.
- **Sesión sin detalle.** Si `list_questions` fallaba al reconectar, la bandeja traía la petición
  pero no su acción ni su alcance, y «para esta sesión» se podía conceder igual. Ahora exige el
  detalle de esa misma pregunta y ese bot (`hasSessionDetail`) en el botón, en `s` y al enviar;
  sin él lo dice y ofrece «Recargar el detalle». La galería hace fallar `list_questions` en ese
  corte (captura `falta-detalle`).
- **Acuse de sesión.** Decía lo permitido con el resumen de la petición, que puede ser de IA. Ahora
  dice la acción y el alcance confirmados («escribir el fichero «…»»), que vale en cualquier
  encargo del bot hasta revocarlo o reiniciar omabotd (cerrar la ventana no lo quita), y el
  resumen aparte («La petición decía «…»», con su aviso si es orientativo).

La segunda revisión de Lupa, sobre `4431715c`, encontró dos más, ya corregidos:

- **Recarga vieja (bloqueante).** «Recargar el detalle» sustituía toda la lista de preguntas: si
  mientras tanto se contestaba una (A) y llegaba otra (B), la lectura vieja devolvía A y quitaba B.
  Ahora `store.reloadQuestion` no sustituye la lista: descarta la lectura si cambió la conexión o
  llegó otra lectura entera, y descarta cada pregunta con un evento posterior o ya contestada.
  Aplica la pedida (mismo id y bot, pendiente en «Te necesita») y completa las otras pendientes que
  siguen sin detalle, sin tocar las que ya lo tienen. La galería retiene `list_questions`
  (`holdQuestions`) y la prueba comprueba A y B en el panel y en el chat (captura
  `detalle-recargado`). Con la recarga antigua, la prueba falla en los tres puntos.
- **Acciones en minúsculas.** El Hub guarda acción y alcance en minúsculas (`normalize_approval`),
  así que `tool:write` salía como «usar write en …». El diccionario usa ahora las claves
  normalizadas y la galería envía las aprobaciones como el Hub. Si la petición original solo
  cambia en mayúsculas («notas/Acta.MD»), se dice lo concedido y la petición tal como vino, con el
  aviso de que la sesión no distingue mayúsculas. El resumen orientativo sigue aparte.

La tercera revisión de Lupa, sobre `efdcc225`, encontró la misma carrera en la recarga general al
reconectar: `reload()` leía las preguntas al principio del lote y las asignaba al terminar, así
que una respuesta (A) o una petición nueva (B) llegadas mientras tanto se perdían. Ahora `reload()`
toma la marca de `#questionSeq` al empezar y concilia por id (`#applyQuestions`): de las preguntas
con un cambio posterior manda lo que hay ahora, incluidas las bajas. Lo mismo hacen las relecturas
tras un error al responder (`#refreshQuestions`), y las respuestas propias marcan su pregunta
(`#dropQuestion`). La galería retiene `list_briefs` (`holdBriefs`) para alargar el lote, y la
prueba comprueba A y B en el panel y en el chat. Con la asignación antigua falla en los tres puntos.

Límites: la tarjeta de permiso del chat (`QuestionCard`) solo cambia en esos dos textos (el chat
es de Cincel, #752). «Permitir para esta tarea» (#554) no sale en la galería, que no anuncia `task_grants`; tiene su
propia explicación. El texto de «para esta sesión» supone la concesión sin `ttl_s` que pide la app.

### Permisos agrupados en «Te necesita»

Se comparó el HTML del panel compacto en `c271f1dd` y en este cambio con dos peticiones
de Redactor y una de Coordi para escribir el mismo fichero ficticio. Antes decía que
«Denegar» respondía a todas, aunque «2 Denegar» solo contesta la primera. Tampoco explicaba
cuánto duraba el permiso. Ahora la guía distingue la primera, el grupo y la sesión.
Coordi conserva su propia tarjeta. También quedan separadas las rutas originales que
solo coinciden al pasar a minúsculas.

El panel daba por respondido todo el lote aunque el daemon devolviera menos respuestas.
Ahora solo retira las confirmadas y conserva los borradores de las demás. El aviso indica
cuántas se confirmaron, incluso cero, e identifica las omitidas. La siguiente lectura
determina cuáles siguen pendientes.

Pantalla esperada en el escenario `permisos-agrupados` a 1280 y 480 px, con puente ficticio
y sin repositorio. Para guardar las cinco vistas desde `apps/desktop` se usa
`OMABOT_JOURNEY_CAPTURES=./node_modules/.capturas node --test --test-name-pattern=agrupados tests/first-task-journey.browser.ts`.

1. En `grupo` se ven Redactor, el encargo, el fichero y cinco peticiones. El texto se ajusta al ancho.
2. En `solo-primera`, tras llegar otra de Coordi y pulsar 1, quedan cuatro de Redactor y la de Coordi.
3. En `parcial`, la doble pulsación en «Aprobar las 4» envía un lote. Se confirma una,
   caduca otra y dos siguen disponibles. El aviso dice «1 de 4 respuestas».
4. En `denegadas`, tras el corte y la reconexión, las teclas mantenidas no deciden nada.
   Una nueva pulsación de `d` deniega las dos de Redactor. Coordi sigue pendiente y no hay concesiones.
5. En `sesion`, tras un doble clic en «Permitir una vez» con acuse rápido, solo se ha respondido
   a la primera de tres nuevas peticiones. Con conexión, `s` responde a la segunda y crea un único
   permiso simulado para Redactor, escritura y el fichero indicado. La tercera y Coordi siguen pendientes.

En `0b8f44b2`, pulsar «Aprobar las 2» y soltar tras llegar una tercera enviaba las tres.
El segundo clic tras un acuse rápido también permitía la siguiente petición. Al repetir ambos
casos en la galería compilada con jsdom a 1280 y 480, ahora se cancela el grupo cambiado
con un aviso y el doble clic envía una única respuesta. El atajo `s` mantuvo su alcance antes
y después. Los anchos simulados comprueban las decisiones, sin medir la disposición visual.

La ejecución directa quedó sin capturas porque el entorno bloqueó el puerto de WebDriver
y el arranque de Chromium sin servidor. Los 16 casos de navegador pasaron en el entorno de
`task_check`, incluido el recorrido ampliado en Chromium a ambos anchos. Quedan pendientes
la revisión visual de las capturas antes y después y la ventana instalada.

## Inventario y límites

| Pantalla | Comportamiento que cubre el código | Pendiente visual |
| --- | --- | --- |
| Guía inicial | Selección de IA, acceso y mascota. En la galería con una IA lista falla el paso al chat | Valorar las 24 capturas históricas y repetir la transición al chat en ambos anchos |
| Preparar equipo | Selección de compañeros y salida al chat; desde Ajustes → Bots y permisos → «Preparar el equipo» (antes solo por General → Retomar la guía → Configurar equipo). Cada bot dice si está disponible, trabajando o esperando y el siguiente paso, en Ajustes y en la guía; la sección explica solo el principal, carga y sin conexión | Capturas antes/después a 1280 y 480 con `node e2e/team-capture.mjs --output DIR` (galería `e2e/team-gallery.html`); prueba de interacción en `tests/team-status.test.ts` |
| Chat y canales | Bienvenida con y sin compañero confirmado (#834), General tras el alta en la misma sesión simulada, historial, turnos y composición | Revisar las capturas de General. Chat, borradores, adjuntos y delegación se coordinan con #752 y #525 |
| Te necesita | Preguntas, aprobaciones individuales y agrupadas, errores y PR listos. «Ahora mismo» muestra encargos del chat, actividad del canal y estados de conexión, carga, error y vacío | «Ahora mismo», la primera pregunta (vacío, carga, error de lectura y de respuesta, sin conexión con atajos, borrador por pregunta y respondida) y la primera petición de permiso (una vez, para la sesión y denegar, con error, doble pulsación, dos a la vez y corte) con capturas antes/después a 1280 y 480 en el recorrido. Para grupos hay comparación de HTML y recorrido automatizado pendiente de verificación visual en ambos anchos. Faltan errores de bot, PR listos y borradores |
| Tareas | Tablero por estado, línea de tiempo y datos de PR; vacío, carga lenta, error, reintento, borrador al salir al chat, respuesta antigua, reconexión sin duplicados y error conservando tarea, a 1280 y 480 px (`tests/tasks-live.browser.ts`) | Ventana instalada; la galería Chromium acredita el recorrido con puente ficticio, no la instalación |
| Rutinas | Lista vacía, editor, historial y resultados | Capturas en vacío, carga, error y estrecho |
| Ajustes y páginas | Secciones y búsqueda de #589 ya integradas por #603 (`610eaadb`) | Verificar ancho/estrecho y las tres pieles; no se reimplementa #589 |
| Skills, agente, canal y biblioteca | Rutas secundarias de la aplicación | Inventario visual y errores de carga |
| Parte del día | El caso cero no muestra una línea de permisos; con datos positivos dice cuántas acciones permitió automáticamente el equipo | Pruebas de componente cubren cero y positivo; capturas antes/después anchas y estrechas pendientes; la galería aún no tiene esta vista |

Esta tabla recoge cobertura y pendientes. Las capturas anteriores corresponden a las
versiones indicadas en cada recorrido. En un sandbox de
agente, Chromium puede abortar al arrancar (`setsockopt: Operation not permitted` en Crashpad,
o `sandbox_host_linux.cc:41 Check failed` con `SIGABRT`): no se desactiva su sandbox; hay que
capturar en un entorno que permita iniciarlo con sus protecciones activas.
La galería responde `reactions: []` y un catálogo de motores por estado; sin `reactions`, la
carga se cortaba y las 24 vistas mostraban «reactions is not iterable». Cada caso respeta
la IA que se elegiría: Claude Code (la propuesta) en una y varias listas, y OpenAI (motor real
de API con datos ficticios: sin clave, sin modelos y sin red, porque el puente está simulado)
en nada instalado y falta sesión. El paso 2 pide clave solo con OpenAI. Con Claude Code
indica que la sesión personal está activa y ofrece «Siguiente». Por eso los pasos 2 y 3 tienen dos
variantes por ancho y algunas vistas coinciden a propósito.
Los nombres de archivo señalan el paso (`paso-1-elige-ia`, `paso-2-prepara-acceso` o
`paso-3-prepara-coordi`), el estado ficticio y el tamaño.
El texto de estado usa `--text-strong` sobre `--bg` también en tarjetas no elegibles; el
contraste calculado es 15.26:1 en Noche, 18.84:1 en Grafito y 15.62:1 en Cálido (mínimo AA:
4.5:1). El bloque de orden cambia a una columna hasta 520 px y permite partir líneas largas.
Las 24 capturas de la guía inicial están generadas (tres pasos, cuatro estados y dos anchos) y
mostradas al integrador en el PR #764; falta su valoración visual.

## Requisitos relacionados ya integrados

- **#544, mascotas:** formas, estilos, ojos, estados y movimiento reducido están en `Mascot.svelte`
  y sus módulos. La issue aún pide capturas de barra lateral, chat, editor y mención, y una
  medida de CPU en reposo con cinco mascotas visibles.
- **#545, estructura y pieles:** los cortes de carril, equipo/canales, chat y panel derecho ya
  están en main. La issue aún pide capturas por piel, evidencia de contraste AA, teclado y
  lector de pantalla en el carril, y medida de CPU en reposo.
- **#589, Ajustes:** navegación por secciones y contenido agrupado ya están integrados por
  #603. Este encargo no vuelve a implementar ese diseño.
- **#758, instalación y motores:** la rama de Forja (`6bd853c6`) está integrada en este PR
  (`82a46f83`) para poder conectar la bienvenida con sus órdenes y notas por distribución. Ya
  está en `main` con #763, y esta rama se actualizó con `main`.
