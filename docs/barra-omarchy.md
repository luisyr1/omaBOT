# Tu bot en la barra de Omarchy

Un complemento para el shell de Omarchy que pone a tu bot principal en la barra: su estado de un vistazo,
cuántas cosas te esperan y, al pulsar, un panel para ver quién trabaja y escribirle.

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
| Ladeada y con el ceño fruncido | Un fallo o un bloqueo de tu bot principal. |
| Solo el contorno, con los ojos cerrados | omaBOT no está en marcha o no está instalado. |
| Parpadea y mira hacia el panel | Lo tienes abierto; si escribes, sigue el texto con los ojos. |

- **Pulsar** abre el panel; **Intro** envía lo escrito, **Tab** va al botón y **Esc** cierra. Con el
  botón derecho o el central se abre omaBOT.
- Con el panel abierto, la mascota de la barra lo mira esté la barra arriba, abajo o a un lado, y al
  cerrarlo vuelve a lo suyo. Si algo te espera o ha fallado, conserva ese gesto y solo se le van
  los ojos. Mientras tanto, lo que piensa o hace tu bot lo cuentan la mascota y el texto del panel.
- El panel no concede ni niega permisos: eso se decide en omaBOT, donde se ve la orden completa.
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

## Cómo funciona

`Service.qml` mantiene un único `omabot watch --json` (ver [nucleo.md](nucleo.md)) para todas las
pantallas. Si el daemon se para, esa orden reintenta sola; si la orden acaba o no existe, se
vuelve a lanzar con una espera que crece de 1 s a 1 min (5 min si no está instalada) y solo
empieza de cero si ha aguantado medio minuto.

`omabot` se ejecuta con lista de argumentos, sin shell, y tus mensajes van por la entrada estándar
de `omabot say --sin-esperar`, que sale en cuanto el daemon los acepta. Si omaBOT no contesta, a
los 5 s el panel dice si no se ha enviado o si no se sabe, y te devuelve el texto. Los textos de
los bots se limpian, se recortan y se pintan planos. No hay conexiones de red.

`formas.js` y `mascota.js` llevan las formas, los accesorios, los muelles y las posturas de las
mascotas de la app; la prueba comprueba que las formas sigan siendo las mismas. En la barra el
reloj solo corre mientras algo se mueve: en reposo, y mientras mira el panel abierto, no queda
ningún temporizador. `BarWidget.qml` calcula hacia dónde mirar con el sitio que el shell da al panel.

Pruebas: `node --test scripts/test_barra_omarchy.mjs`. No necesitan Omarchy; la del servicio usa
Quickshell sin pantalla y se omite si no está.
