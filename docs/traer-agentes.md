# Traer un agente de OpenClaw o de Hermes (#1604)

En **Ajustes → Bots y permisos → Traer un agente**, o en «Nuevo agente», la aplicación
convierte un agente de OpenClaw o de Hermes en un bot nuevo de omaBOT.

1. Al entrar solo se comprueba si existen `~/.openclaw`, `~/.openclaw-<perfil>`, `~/.clawdbot` y
   `~/.hermes` (o `HERMES_HOME`).
   También se puede escribir otra carpeta: la de la aplicación entera o la de un agente.
2. «Mirar qué trae» lee la carpeta y enseña cada parte. Se marca lo que se quiere y se corrige.
3. «Crear el bot» lo crea **sin permisos**, con las habilidades apagadas. Lo que sabe de ti
   queda como propuesta en «Sobre ti».
4. «Deshacer» quita el bot y las habilidades que se crearon. Lo que ya hayas usado o cambiado se
   queda, y se explica por qué. La regla es que un bot se va solo si todo lo que omaBOT sabe de él
   es lo que creó la importación: su carpeta y cualquier tabla que lo nombre (tareas, rutinas,
   rondas, canales, permisos, credenciales de forja). Vale también más tarde: vuelve a mirar la
   misma carpeta. Si se cortó a medias, ahí mismo se ofrece terminar.

La carpeta original no se toca y nada se envía a ninguna IA.

## Qué viene y qué no

| En omaBOT | OpenClaw (`workspace/`) | Hermes |
| --- | --- | --- |
| Nombre | `IDENTITY.md` si es seguro, o «Agente N» | «Hermes» o «Perfil N» |
| Personalidad (`SOUL.md`) | `SOUL.md` y el carácter de `IDENTITY.md` | `SOUL.md` |
| Instrucciones (`AGENTS.md`) | `AGENTS.md` | `AGENTS.md` |
| Memoria | `MEMORY.md`; el diario `memory/*.md` entra sin marcar | `memories/MEMORY.md` |
| Propuestas en «Sobre ti» | `USER.md` | `memories/USER.md` |
| Habilidades, apagadas | `skills/` del agente y las comunes | `skills/`, también por grupos |

Varios agentes: en OpenClaw, los de `agents.entries` o `agents.list` y las carpetas
`workspace-*`. En Hermes, `profiles/*`. Se traen de uno en uno. Un agente que se guarda fuera
de la carpeta elegida se menciona, pero no se abre.

- **Nunca se abren** `.env`, `auth.json`, credenciales, tokens, sesiones, bases de datos ni
  registros. En «Se queda fuera» se cuentan las exclusiones de la carpeta raíz por motivo,
  incluidos los enlaces. Las ubicaciones del diario se indican por número de entrada y línea.
  Solo se añade una fecha al texto de la nota si el fichero se llama `AAAA-MM-DD.md` y la
  fecha existe en el calendario.
- De `openclaw.json` y `config.yaml` solo se aprovechan los nombres de los apartados y dónde está
  cada agente. Ahí puede haber claves: los valores se descartan al leerlos. No hay lector de YAML
  entre las dependencias, así que `config.yaml` se recorre por líneas, sin anclas ni etiquetas.
- Se examina el original completo antes de quitar comentarios, preparar la identidad o
  separar notas. Una pista de clave, incluso una etiqueta sin valor, oculta todo el fichero.
  La vista previa muestra «Fichero N» y un aviso. Las claves reconocidas quedan excluidas.
  Cuando solo hay dudas, la casilla empieza desmarcada. Comprueba el original antes de
  marcarla. Cada casilla autoriza exclusivamente ese fichero y su contenido exacto.
- Los originales dudosos se conservan en memoria en el escritorio durante la selección.
  Al confirmar, el servicio vuelve a comprobarlos y los incorpora como texto completo en
  su destino. La identidad protegida solo aporta personalidad, nunca el nombre del bot.
  Una memoria o propuesta protegida debe caber como una sola entrada. Si no cabe, se rechaza
  el alta sin recortar el fichero. Una habilidad con indicios en cualquiera de sus ficheros
  queda fuera entera, incluso si se marca la habilidad.
- Las carpetas detectadas y los perfiles se identifican por número. La interfaz recibe la
  huella del origen y nombres genéricos para los apoyos, sin sus rutas.
- Las tareas de `cron/jobs.json` y los servidores MCP se proponen por posición, hasta 100 de
  cada tipo. Se omiten los nombres y comandos. Si no se entiende el calendario se indica que
  hay una carpeta de tareas. Nada se activa.
- Para considerar idénticas dos habilidades se comparan descripción, cuerpo, licencia y los
  nombres y contenidos de los ficheros de apoyo. Se excluyen sesiones, registros y bases
  de datos incluso dentro de grupos de habilidades. Tampoco se abren ficheros llamados
  `secrets`, `credentials` o `tokens`, con o sin extensión. Las habilidades que no se han
  podido revisar se cuentan por motivo, sin mostrar sus nombres. También se oculta el nombre
  si la habilidad completa es demasiado grande para revisarla.
- El servicio aplica lo mismo al crear: lo seguro se rechaza siempre; lo dudoso, si no viene
  confirmado.
- Los caracteres que no se ven se quitan y se avisa. Un texto que parece querer dar órdenes a
  omaBOT no se puede traer sin corregirlo.
- Límites: 16 KiB de personalidad, 32 KiB de instrucciones y 16 KiB de memoria (los de cualquier
  bot), 60 habilidades de solo texto, 60 días de diario y 4 MiB leídos por agente.

- Lo que lleva algún aviso sale desmarcado: HTML o comentarios ocultos, letras de otros alfabetos o
  textos que suenan a órdenes. Las notas se revisan también todas seguidas.
- Lo que se quita de los textos (comentarios, casillas vacías, cabeceras) se cuenta en «Se queda
  fuera». Un comentario sin cerrar no se quita.
- Las habilidades que Hermes trae de serie (`skills/.bundled_manifest`) no se ofrecen.
- Las subcarpetas, enlaces y otros ficheros omitidos del diario o de la memoria, los perfiles
  enlazados y las habilidades omitidas se cuentan por motivo sin mostrar sus nombres.

La detección de claves y de órdenes usa patrones y **puede dejar pasar alguna**: no sustituye a leer
lo que se trae. Es más estricta que la del registro (`agent_import/clues.rs`) y puede quitar una
línea inocente. El límite de verdad es que el bot nace sin permisos.

## Quién lee la carpeta, y por qué

La lee **la aplicación** (`apps/desktop/src-tauri/src/agents.rs`), no el daemon:

- El daemon no gana ninguna petición que abra rutas. Un bot que llegara al socket no podría
  usarla para leer ficheros con los permisos del servicio.
- El servicio tiene `PrivateTmp` y `ProtectSystem`. La aplicación no, así que funciona igual con
  la carpeta en `/tmp` o en otro disco.

La lectura baja de carpeta en carpeta desde descriptores abiertos, sin seguir enlaces, sin
cambiar de disco y solo con ficheros normales de un único nombre. La carpeta elegida sí puede ser un
enlace de la persona.

## Protocolo

Canal privado del escritorio, fuera de `Request` y de MCP, como el de
[1Password](protocolo-referencias-gestor.md). El daemon anuncia `agent_import_v2` solo a la
aplicación instalada a su lado y comprueba el proceso en cada petición. Tiene el mismo límite de
identidad que allí (ADR 0007). Los tipos están en `omabot_proto::agent_import`.

| Petición | Qué hace |
| --- | --- |
| `agent_import_check_original` | Examina el fichero íntegro y devuelve solo el nivel de riesgo. |
| `agent_import_check` | Revisa textos. No guarda nada. |
| `agent_import_check_skill` | Revisa una habilidad y propone un nombre libre. No guarda nada. |
| `agent_import_earlier` | Qué bots se trajeron ya de esos orígenes. |
| `agent_import_create` | Vuelve a revisarlo todo y crea el bot. |
| `agent_import_add_skill` | Añade una habilidad a esa importación, sin activarla. |
| `agent_import_undo` | Deshace la importación. |

`{"state":"refused","message":…}` explica por qué no se ha hecho, sin citar el contenido, y `doubtful` enumera las partes sin confirmar. La
petición de crear no admite capacidades, rutas, motor ni plantilla. La procedencia se guarda como la
de un paquete (`pack_installs`). El escritorio calcula una huella SHA-256 del proveedor y la
ruta antes de consultar o crear. Solo se envía la huella como identificador. Las huellas para
deshacer están en `daemon_settings` (`agent_import.<importación>`).

## Probarlo de punta a punta

En Linux, `original_files_require_individual_consent_from_disk_to_creation` usa el lector
de escritorio, la selección privada y un Hub de prueba con ficheros inventados. Comprueba
los avisos serializados y el rechazo de confirmaciones incompletas o reutilizadas.

La prueba adicional `round_trip_with_a_real_daemon` necesita un omabotd de prueba, con motor `fake` y datos
temporales, y que el programa de pruebas esté a su lado con el nombre `omabot-desktop`:

```sh
cp target/debug/omabotd "$PRUEBA/omabotd"
cp RUTA_DEL_PROGRAMA_DE_PRUEBAS "$PRUEBA/omabot-desktop"  # la enseña cargo test -p omabot-desktop --lib
export OMABOT_ENGINE=fake OMABOT_DATA_DIR="$PRUEBA/datos" OMABOT_SOCKET="$PRUEBA/s/omabot.sock"
"$PRUEBA/omabotd" &
"$PRUEBA/omabot-desktop" --ignored round_trip_with_a_real_daemon
```
