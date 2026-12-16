# omaBOT en integración continua

La CLI usa el socket Unix de `omabotd`. En CI, arranca una instancia propia
con un socket y directorio de datos temporales. La CLI no levanta el daemon ni
necesita la app de escritorio. Usa la CLI y el daemon de la misma versión.

## Envía una instrucción y espera

```sh
omabot run Coordi "Prepara el resumen de esta ejecución" --wait --timeout 120 --json > eventos.jsonl
```

`BOT` es un nombre (sin distinguir mayúsculas) o un UUID. La instrucción se guarda
en el canal del bot. Si está ocupado, el nuevo turno espera sin interrumpirlo,
dirigirlo ni fusionar su instrucción con otros mensajes. Las frases de control
del chat se envían como texto literal. Para texto que empiece por un guion, pon
las opciones antes de `--` y el texto después.

La espera incluye el turno inicial, sus delegaciones directas e indirectas y
los turnos que deriven del cierre de sus intentos o de sus controles de
desarrollo. No espera rutinas, sondeos de forja ni otros trabajos independientes.
Un objetivo iniciado por separado con `omabot objetivo TAREA iniciar …` o desde la app
no pertenece a la ejecución de CI. Consulta su estado con `omabot objetivo TAREA`.
La espera tampoco equivale a esperar que un PR se fusione o que termine un
sistema externo.
El plazo es de 300 segundos por defecto y abarca la conexión, la cola y la
ejecución. Si vence o se pierde la conexión, el daemon puede seguir trabajando.
No reenvíes la instrucción sin comprobar primero su historial.

Con `--json`, stdout contiene un objeto JSON UTF-8 por línea. `run_started` da
el id del turno inicial. Le siguen los eventos de esta ejecución, con los
mismos campos que en el protocolo (`message_delta`, `message_done`, `turn_plan`,
`tool_activity`, `dispatch_updated`, `turn_cancelled` o `error`).
`run_finished` es el último objeto y lleva `status` (`done`, `failed`,
`cancelled`, `timeout` o `error`). Si respondió el daemon, incluye el recuento
de turnos y el de intentos incompletos y controles agotados en `outcome`.
Las líneas son eventos en vivo, no un registro que se pueda reanudar. Sin
`--json` se imprimen las respuestas completas. Los diagnósticos van por stderr.
El JSONL puede contener el texto de los bots. Revísalo antes de publicarlo.

## Declara el equipo en TOML

```toml
[[bots]]
name = "Agenda"
role = "assistant"
engine = "fake"
capabilities = []

[[bots.routines]]
name = "Parte de ejemplo"
instruction = "Resume lo pendiente."
trigger = { kind = "cron", expr = "0 9 * * *", tz = "Europe/Madrid" }
enabled = false
```

```sh
omabot team apply equipo.toml --dry-run   # Muestra el plan, sin escribir
omabot team apply equipo.toml            # Aplica si no hay nuevas concesiones
omabot team apply equipo.toml --check     # Comprueba que coincide, sin escribir
```

- El bot se identifica por nombre, sin distinguir mayúsculas. El `role` es el
  id de una plantilla del daemon. Al crear un bot o cambiar su rol se siembra su
  identidad de esa plantilla, sin copiar sus capacidades sugeridas. Si se omiten
  `role` o `engine`, se conservan en bots existentes. Uno nuevo, sin motor
  explícito, usa el motor por defecto del daemon. El alta no lanza un saludo.
- `capabilities` es la lista exacta. Si se omite, equivale a una lista vacía.
  No se importan reglas de aprobación, configuración personal ni credenciales.
  Las nuevas concesiones fuera del valor por defecto se muestran en el plan. Si
  las apruebas, repite el comando con `--allow-capabilities`, que confirma todas
  las nuevas capacidades **del fichero**. Sin esa opción, no se escribe nada
  si el plan necesita alguna concesión. La opción no es necesaria para
  conservar una que ya existe, ni para revocarla.
- Una rutina se identifica por bot y nombre. Usa los disparadores `cron`,
  `event` y `once` del protocolo, salvo la espera de una orden que solo registra
  el bot que la lanzó. Si omites `enabled`, queda en pausa. `catch_up` por
  defecto es `true` y `session` por defecto usa el canal. No se sobrescriben
  rutinas con ajustes avanzados, como precomprobaciones u otra lista de herramientas.
- Reaplicar la misma configuración no crea duplicados ni modifica entidades
  que ya coinciden. Los bots y las rutinas que no figuran en el fichero se
  conservan. Se valida el plan completo antes de escribir. Las escrituras
  reutilizan las operaciones normales del daemon y no forman una transacción
  global. Si falla el almacenamiento a mitad, comprueba el estado con
  `--dry-run` y vuelve a aplicar el plan.

## Códigos de salida

| Código | Significado |
| --- | --- |
| 0 | Turnos completados, equipo aplicado o sin diferencias, o simulacro válido. |
| 1 | Uso incorrecto, configuración inválida, error de E/S o de protocolo. |
| 2 | Falló algún turno, quedó un intento sin resultado satisfactorio o se agotaron los controles de desarrollo. |
| 3 | Algún turno se canceló y no hubo fallos. |
| 4 | `team apply --check` detectó diferencias. |
| 5 | `team apply` no escribió porque faltaba confirmar nuevas capacidades. |
| 124 | Se agotó el plazo de `run --wait`. |

En un paso de CI, redirige el JSONL a un fichero para conservarlo sin alterar
el código de salida. Si usas `tee` en Bash, activa antes `set -o pipefail`.
