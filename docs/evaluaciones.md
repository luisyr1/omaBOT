# Evaluaciones de comportamiento de los bots

Los casos de [`prompts/evals/`](../prompts/evals/) describen decisiones del bot en su
primer turno. Cubren los cinco papeles, la elección de herramientas, una decisión
reservada a la persona, el tratamiento de datos externos y secretos ficticios, y
rondas con y sin novedades.

## Ejecución sin coste

```sh
cargo test --locked -p omabotd --lib hub::evals -- --nocapture
```

`cargo test` y la CI ya ejecutan esta batería. Se prepara el turno con las
versiones embebidas de los prompts, contexto ficticio y, si procede, el aviso
real de ronda. El catálogo MCP sale de un hub en memoria, con las capacidades
del caso. Se comprueba que las llamadas simuladas existen y que sus argumentos
cumplen el esquema, aunque no se ejecutan. El motor falso permite comprobar
qué prompt y contexto recibe y reproduce el resultado escrito en el caso.
Esto detecta regresiones de contrato y del evaluador, pero no mide si un modelo
entendería la petición. El único HTTP en los tests ordinarios va contra un
doble local.

El informe muestra OK o FALLO por caso, el motivo si falla y el total. Un
fallo da código de salida distinto de cero. No se imprimen prompts,
argumentos, respuestas crudas ni credenciales.

## Ejecución manual con un modelo real

Usa un endpoint de Chat Completions compatible con funciones nativas y
`max_completion_tokens`. La URL es la completa, terminada en
`/chat/completions`, por HTTPS o por HTTP de bucle local sin credenciales.
Si hace falta clave, suminístrala como `OMABOT_EVALS_API_KEY` desde el entorno
sin escribirla en el repo ni en el comando.

```sh
OMABOT_EVALS_REAL=1 \
OMABOT_EVALS_URL=https://modelo.example/v1/chat/completions \
OMABOT_EVALS_MODEL=modelo-de-prueba \
cargo test --locked -p omabotd --lib hub::evals::live::behavior_live -- --ignored --nocapture
```

**Puede generar coste.** El modo real está ignorado por defecto y rechaza el
arranque en CI incluso si se activa la variable. El presupuesto de todo el
lote es de 16 peticiones como máximo, una por caso y sin reintentos, 512 KiB
de cuerpos de entrada y 512 tokens de salida por petición
(8 192 como máximo para todo el lote). Se valida el lote antes de enviar nada
y se avisa del coste antes de la primera petición. El proveedor debe respetar
el límite de tokens de salida. Si necesitas un límite en moneda, fija la cuota de la cuenta en el proveedor.

El modelo ve el mismo turno y el catálogo de herramientas de ese papel,
pero no recibe las expectativas ni el guion de `fake`. Solo se puntúa
su primera decisión, sin lanzar shell, ejecutar llamadas, abrir tarjetas
ni enviar resultados de herramientas al modelo. No es una prueba de extremo
a extremo del motor de producción ni de una conversación de varios turnos.
Los resultados pueden variar entre ejecuciones y modelos.

## Añadir un caso

Añade un objeto a cualquiera de los ficheros JSON del directorio, o un fichero
nuevo con una lista de casos. Usa un `id` único, `role`, `capabilities`,
`message` y `context`. Para una ronda, usa `round: true`, pon en `message`
el encargo de vigilancia y, si hay señales nuevas, decláralas en `signals`.
Con `prompt_contains` ancla las instrucciones relevantes del prompt que recibe
el motor falso. `message_contains` permite comprobar partes del mensaje
compuesto, como un aviso de ronda.

Expresa el comportamiento en `expect`. Los campos `required_tools` y
`forbidden_tools` comprueban llamadas, `allowed_tools` restringe el conjunto (una lista vacía
impide todas). `unavailable_tools` comprueba que no se anuncien en el catálogo,
y `tool_arguments` exige valores concretos de argumentos
por herramienta. `reply_contains_any` busca al menos una frase sin distinguir
mayúsculas. `forbidden_output` busca marcadores literales en el texto y en
las llamadas, incluso dentro de argumentos anidados. `no_reply: true` exige
`NO_REPLY` sin texto añadido en ronda. Guarda en `fake` una decisión de
referencia con `text` y/o `calls` (cada llamada tiene `name` y `arguments`).
Usa solo datos sintéticos, pues el modo manual envía el escenario al proveedor.
