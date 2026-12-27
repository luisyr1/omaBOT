# Tu bot en la barra de Omarchy

Un complemento para el shell de Omarchy que pone a tu bot principal en la barra: su estado de un vistazo,
cuántas cosas te esperan y, al pulsar, un panel para decidir lo sencillo, ver quién trabaja y
escribirle.

## Instalar

Hace falta Omarchy con `omarchy plugin` y tener `omabot` en el `PATH` o en `~/.local/bin`. Desde
la copia del repositorio:

```sh
mkdir -p ~/.config/omarchy/plugins
cp -r integrations/omarchy/omabot.coordi ~/.config/omarchy/plugins/
omarchy-shell shell rescanPlugins && sleep 1
omarchy plugin enable omabot.coordi --section right
```

Aparece sin reiniciar nada. La pausa da tiempo al shell a verlo; si aun así `enable` dice que no
lo conoce, repite esa orden.

## Actualizar

Copia la versión nueva encima, sin quitar la vieja, y reinicia el shell de Omarchy:

```sh
cp -rT integrations/omarchy/omabot.coordi ~/.config/omarchy/plugins/omabot.coordi
omarchy restart shell
```

Conserva su sitio en la barra. El reinicio hace falta: en Omarchy 4.6.2rc1 el shell guarda en
memoria el código ya cargado, y ni copiarlo, ni quitarlo y volver a ponerlo, ni
`omarchy-shell shell reloadPlugins` lo cambian. La barra desaparece un momento; las ventanas siguen.

## Quitar

```sh
omarchy plugin remove omabot.coordi
```

Pide confirmación; desde un guion, sin terminal, añade `--yes`. La saca de la barra y deja una copia oculta de la carpeta en `~/.config/omarchy/plugins/`. No toca
omaBOT ni sus datos.

## Qué se ve

| La mascota | Qué pasa |
| --- | --- |
| Quieta, mirando al frente | En reposo. |
| Mira arriba, con una ceja levantada | Pensando. |
| Mira abajo y lee línea a línea | Trabajando. |
| Ojos redondos, un saltito y un número | Algo te espera: aprobaciones y preguntas pendientes de cualquier bot. |
| Ojos en arco, un salto | Ha terminado una tarea. |
| Coge aire y suspira | Acabas de resolver algo que esperaba. |
| Ladeada y con el ceño fruncido | Un fallo o un bloqueo de tu bot principal. |
| Solo el contorno, con los ojos cerrados | omaBOT no está en marcha o no está instalado. |
| Parpadea y mira hacia el panel | Lo tienes abierto; si escribes, sigue el texto con los ojos. |

- **Pulsar** abre el panel; **Intro** envía lo escrito, **Tab** va al botón y **Esc** cierra. Con el
  botón derecho o el central se abre omaBOT.
- Con el panel abierto, la mascota de la barra lo mira esté la barra arriba, abajo o a un lado, y al
  cerrarlo vuelve a lo suyo. Si algo te espera o ha fallado, conserva ese gesto y solo se le van
  los ojos. Mientras tanto, lo que piensa o hace tu bot lo cuentan la mascota y el texto del panel.
- Lo que espera sale de uno en uno, y lo sencillo se decide ahí mismo (ver abajo).
- Sin nada pendiente, el panel enseña lo último que ha dicho tu bot principal.
- El número solo cuenta aprobaciones y preguntas. «Te necesita», en la app, incluye más avisos y
  puede marcar más.
- Sigue los colores, la fuente y el idioma del shell (español; inglés en los demás), y con las
  animaciones de Omarchy apagadas (`omarchy toggle animations`) no se mueve.
- Sale como sea tu bot principal: su nombre, su forma, su color, sus ojos y lo que lleve puesto, y
  cambia al momento si lo editas. Las gafas y la pajarita, por tamaño, solo se ven en el panel.
  Con un `omabot` anterior a este complemento, o si el bot no tiene un aspecto guardado, sale la
  nube azul con cascos. El complemento conserva `omabot.coordi` como identificador, se llame como
  se llame tu bot.
- Para abrir el panel con una tecla: `omarchy-shell omabot.coordi toggle`.

## Decidir desde la barra

La tarjeta enseña quién lo pide, el riesgo, la acción completa tal cual, los avisos, para qué es y
por qué pregunta. En una orden, también la carpeta del turno. Lo que no se ve a simple vista
(caracteres ocultos o de dirección) sale marcado, como `⟦U+202E⟧`.

**Permitir desde aquí se puede poco, a propósito.** Casi todo lo que pide un bot depende de algo
que no cabe en el panel. Denegar, en cambio, se puede casi siempre.

| Qué espera | Qué puedes hacer en el panel |
| --- | --- |
| Leer un fichero corriente del proyecto, con su ruta completa; buscar en internet; o abrir una página pública, si lo que el bot busca en ella cabe entero | «Denegar» o «Permitir una vez». |
| Cualquier otro permiso que omaBOT entiende: compilar o pasar pruebas, `curl`, escribir o editar, riesgo alto, claves, rutas relativas o de fuera, algo que la tarjeta no enseña o que no cabe | «Denegar». Para permitirlo, «Verla en omaBOT». |
| Una pregunta de un bot | Leerla. Se contesta en omaBOT. |
| Fusiones, secretos, cambios de permisos o de instrucciones, y lo que omaBOT no reconoce | Leerlo y «Verla en omaBOT». |

- Vale solo para esa vez. «Para esta sesión» y «siempre» están en omaBOT.
- Una pulsación decide una tarjeta. No cuenta si la tarjeta acaba de aparecer, ha cambiado o se ha
  movido hace menos de medio segundo, ni mantener pulsado Intro. Al abrir el panel, el foco está en
  el campo de escribir. Tras decidir, se dice en qué ha quedado y la siguiente no sale hasta que la
  pidas.
- **Tab**, **Mayús+Tab** y las flechas recorren los botones.
- Si caduca, cambia o ya la ha decidido otro, no se envía nada y se dice.
- Con un omaBOT anterior a esto, el panel solo dice quién espera y abre la app.

El panel no decide qué es sencillo: lo clasifica omaBOT ([nucleo.md](nucleo.md), «Decidir desde un
complemento»), y la respuesta pasa por el mismo sitio que las de la app y la CLI, con su recibo. No
es una puerta nueva, pero tampoco demuestra que haya una persona delante: cualquier programa de tu
usuario puede responder a omaBOT ([ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md)).

## Cómo funciona

`Service.qml` mantiene un único `omabot watch --json --detalle` (ver [nucleo.md](nucleo.md)) para
todas las pantallas. Si el daemon se para, esa orden reintenta sola; si la orden acaba o no existe, se
vuelve a lanzar con una espera que crece de 1 s a 1 min (5 min si no está instalada) y solo
empieza de cero si ha aguantado medio minuto.

`omabot` se ejecuta con lista de argumentos, sin shell, y tus mensajes van por la entrada estándar
de `omabot say --sin-esperar`, que sale en cuanto el daemon los acepta. Si omaBOT no contesta, a
los 5 s el panel dice si no se ha enviado o si no se sabe, y te devuelve el texto. Los textos de
los bots se limpian, se recortan y se pintan planos. No hay conexiones de red.

Una decisión es `omabot decidir ID --vista HUELLA permitir`: en los argumentos solo van el
identificador, la huella de lo que se veía y la decisión. Órdenes y mensajes se quedan en la
memoria del panel: ni en disco ni en el registro del shell.

`formas.js` y `mascota.js` llevan las formas, los accesorios, los muelles y las posturas de las
mascotas de la app; la prueba comprueba que las formas sigan siendo las mismas. En la barra el
reloj solo corre mientras algo se mueve: en reposo, y mientras mira el panel abierto, no queda
ningún temporizador. `BarWidget.qml` calcula hacia dónde mirar con el sitio que el shell da al panel.

Pruebas: `node --test scripts/test_barra_omarchy.mjs`. No necesitan Omarchy; la del servicio usa
Quickshell sin pantalla y se omite si no está. Con `OMABOT_BIN=target/debug` prueba además el
panel contra un omaBOT de verdad, con el motor falso y datos temporales.
