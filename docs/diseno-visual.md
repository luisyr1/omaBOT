# Diseño visual y movimiento

Guía para que toda la app se sienta la misma. Parte de las decisiones de #541, #544 y #545.

## Carácter

- Expresiva pero discreta. Con mucha vida, nunca infantil: sin mofletes, bocas ni confeti por todo.
- Lo que se mueve tiene un motivo: responde a la persona, cuenta un cambio o dice quién trabaja.
- Mucho aire, pocas cajas. Se separa con espacio y tono antes que con bordes.
- Las tres pieles (Noche, Grafito, Cálido) y el tema de Omarchy cambian variables, no componentes.

## Movimiento

| Variable | Uso |
| --- | --- |
| `--t-1` (120 ms) | Pulsar, pasar el ratón, cambiar de color. |
| `--t-2` (200 ms) | Aparecer o irse algo pequeño, mover una selección. |
| `--t-3` (320 ms) | Entrar un panel, una tarjeta o un diálogo. |
| `--t-4` (520 ms) | Un momento especial: tarea terminada, bienvenida. |

- `--ease-out` para entrar, `--ease-in` para salir, `--ease-in-out` para lo que viaja y
  `--ease-spring` para lo que la persona toca. Salir dura menos que entrar.
- Solo `transform` y `opacity` en lo que se anima. Nada de animar `height`, `top` ni sombras grandes.
- Nada en bucle en reposo, salvo las mascotas, que llevan su reloj a 24 fps (`anim.ts`): WebKitGTK
  repinta la ventana entera con cada fotograma (#110). Un indicador de trabajo solo vive mientras
  haya trabajo y se para con la ventana oculta.
- Una lista entra escalonada como mucho en sus ocho primeros elementos, y solo la primera vez.
- Con `prefers-reduced-motion` las duraciones valen 0 y no hay animación propia. WebKitGTK no
  reevalúa la regla en caliente: lo hecho en JavaScript consulta `reducedMotion` de `anim.ts`.

## Relieve y forma

- Radios: `--r-1` controles, `--r-2` filas y campos, `--r-3` tarjetas, `--r-4` diálogos.
- `--lift-1` reposo, `--lift-2` al pasar por encima, `--lift-3` lo que flota. `--edge` da el filo
  de luz superior. `--glow` solo para el foco de atención, uno por pantalla.

## Accesibilidad

- Contraste AA en las tres pieles. El color nunca es la única señal.
- Todo lo que se hace con el ratón se hace con teclado, con el foco visible.
- Objetivos de 32 px o más. A 480 px de ancho nada se desborda.
