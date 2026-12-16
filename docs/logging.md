# Log del daemon

Código: `crates/omabotd/src/logging.rs` (un único módulo). Issue: #22. Redacción: #73
(`crates/omabotd/src/redact.rs`).

## Nivel y destinos

- Nivel con `RUST_LOG` (por defecto `info`; admite filtros por módulo, p. ej.
  `RUST_LOG=info,omabotd::hub=debug`).
- Destinos con `OMABOT_LOG_SINK`:

| Valor | Destinos |
|---|---|
| `auto` (o sin fijar) | Bajo systemd (`JOURNAL_STREAM` presente): journald. Si no: stderr y archivo. |
| `stderr` | Solo stderr. |
| `file` | Solo archivo. |
| `journal` | Solo journald. |

  Un valor desconocido se avisa y se trata como `auto`. Si el archivo o journald no se
  pueden abrir, el daemon avisa y escribe en stderr: nunca se queda sin log ni deja de
  arrancar por eso.
- `omabotd mcp` (el servidor MCP que lanzan los motores) escribe solo en stderr, que recoge
  el motor; no toca los archivos ni el journal del daemon.

## Archivo rotado

- `$XDG_STATE_HOME/omabot/logs/` (por defecto `~/.local/state/omabot/logs/`), directorios
  `0700` y archivos `0600`. Se rechaza un directorio que sea un enlace o lo puedan leer otros.
- Nombre `omabotd-AAAA-MM-DD-NNN.log` (fecha UTC). Se abre uno nuevo al cambiar de día UTC
  o cuando el siguiente evento pasaría de 8 MiB. Un reinicio nunca reabre un archivo
  existente ni sigue enlaces: empieza en el siguiente número.
- Se conservan los 16 archivos más recientes (unos 128 MiB como mucho); los más antiguos se
  borran al abrir uno nuevo. Solo se borran archivos con ese nombre.
- Formato: el mismo texto que stderr, sin colores (marca de tiempo UTC, nivel, módulo,
  mensaje y campos `clave=valor`).

## journald

Protocolo nativo por datagrama al socket `/run/systemd/journal/socket`, sin dependencias
nuevas. Cada evento lleva:

- `MESSAGE`: mensaje y campos `clave=valor` (como en stderr).
- `PRIORITY`: 3 error, 4 warn, 6 info, 7 debug/trace.
- `SYSLOG_IDENTIFIER=omabotd` y `OMABOT_TARGET` (módulo que emite).
- `OMABOT_<CAMPO>` por cada campo del evento (`event`, `bot`, `task`…), en mayúsculas.

Los valores se recortan a 16 KiB para que el datagrama quepa. El envío no bloquea: si el
journal lo rechaza, el evento se pierde y se avisa una vez por stderr. Los campos de los
spans no se exportan (hoy el daemon no usa spans).

Consultas útiles:

```sh
journalctl --user -u omabotd -f                     # como servicio
journalctl -t omabotd OMABOT_EVENT=daemon_failed    # por campo
journalctl -t omabotd -o json-pretty -n 5           # todos los campos
```

## Ciclo de vida

El binario emite eventos con el campo `event`: `daemon_started` (socket escuchando),
`daemon_stopped` (parada limpia) y `daemon_failed` (error al arrancar o al servir). En
journald se filtran con `OMABOT_EVENT=…`.

## Redacción en todos los destinos

Todo lo que sale pasa por `redact::redact_process`: los patrones de secretos conocidos y los
valores exactos de los secretos vivos (llavero, tokens de herramientas, token de
`omabotd mcp`). En stderr y archivo se redacta el evento ya formateado. En journald se
redacta el mensaje y cada campo con su nombre delante (`api_key=…`), para que las reglas de
asignación tapen valores que no tienen forma de token. Tests: `fake_token_in_warn_is_redacted`,
`live_secrets_are_redacted_in_log`, `file_sink_redacts` y
`journal_records_are_structured_and_redacted`.

## `omabot logs`

`omabot logs [-f] [-n N] [--file | --journal]` muestra las últimas N líneas (100) y con `-f`
sigue el log, saltando al archivo siguiente cuando el daemon rota. Sin opción lee los
archivos si los hay y, si no, ejecuta `journalctl --user -u omabotd`. No conecta con el
daemon: funciona aunque esté parado.

## Informes de pánico y `omabot bugreport`

Si omabotd entra en pánico, antes del mensaje de siempre en stderr guarda un informe en
`$XDG_STATE_HOME/omabot/crashes/omabotd-<ms>-<pid>.txt` (`crates/omabotd/src/crash.rs`):
versión, sistema, hilo, mensaje y lugar, la traza y las últimas 50 líneas del log en archivo.
Pasa por `redact::redact_process` y el directorio personal sale como `~`. Directorio `0700`,
archivos `0600`, como mucho 20 informes. Test: `crates/omabotd/tests/crash.rs`.

### Fallos en un binario sin símbolos

El perfil `release` quita los símbolos. El informe conserva la versión, el hilo, el mensaje, el
fichero y la línea del pánico y el log, que suelen bastar para encontrarlo. Se pierde la cadena
de llamadas: casi todas las líneas de la traza salen como `<unknown>`, sin dirección, así que
ese informe no se puede traducir después aunque compiles los símbolos.

Para recuperarla hay que repetir el fallo con un binario que los conserve, de la misma revisión
y con el Rust de `rust-toolchain.toml`:

```sh
cargo build --locked --release --config 'profile.release.strip="debuginfo"' \
  --target-dir target/simbolos -p omabotd
```

Ejecútalo aislado, con `OMABOT_DATA_DIR`, `OMABOT_SOCKET` y `XDG_STATE_HOME` temporales, nunca
sobre los datos del daemon en uso. La traza trae entonces los nombres de las funciones. Para
tener también fichero y línea en cada una, añade
`--config 'profile.release.debug="line-tables-only"'` y usa `strip="none"`.

Un cierre por señal (por ejemplo, un fallo en SQLite) no es un pánico y no deja informe, con
símbolos o sin ellos. Si el sistema guarda volcados, `coredumpctl info omabotd` lo muestra; para
ver los nombres hace falta igualmente repetirlo con el binario con símbolos.

`omabot bugreport [-o FICHERO] [-n LÍNEAS]` junta en un Markdown local las versiones, el
diagnóstico de `omabot doctor`, los errores recientes de los bots, las últimas LÍNEAS (200) del
log y los tres últimos informes de pánico. El log y los errores los da el daemon (petición
`bug_report`), redactados con sus secretos vivos; si no responde, la CLI lee los archivos de
log, que ya se escribieron redactados. Se guarda en `$XDG_STATE_HOME/omabot/bugreports/`
(`-o -`: por stdout). **Nada se envía**: la persona lo revisa y lo adjunta a mano si quiere.

## Comprobación manual con journald

Los tests normales usan un socket local en lugar del de systemd. Para comprobar el journal
real, en una sesión con systemd:

```sh
cargo test -p omabotd --lib journald_real -- --ignored
```

Manda un evento con una marca única y un token falso, lo busca con `journalctl` y comprueba
`PRIORITY`, el campo propio y que el token sale redactado. De extremo a extremo, con un
daemon desechable (motor falso, datos y socket temporales, nunca el daemon en uso):

```sh
tmp=$(mktemp -d)
OMABOT_LOG_SINK=journal OMABOT_ENGINE=fake OMABOT_SECRETS=memory \
  OMABOT_DATA_DIR="$tmp/data" OMABOT_SOCKET="$tmp/omabotd.sock" \
  target/debug/omabotd & pid=$!
sleep 2; kill -TERM "$pid"; wait "$pid"
journalctl -t omabotd --since -1min -o json-pretty | grep OMABOT_EVENT
```

Deben aparecer `daemon_started` y `daemon_stopped`.

## Origen

Retoma el borrador de #292 (sumidero tipado con rotación y ciclo de vida). Se conservan sus
garantías del archivo (directorio privado, `create_new`, sin seguir enlaces, rotación por día
UTC y tamaño) y el envío nativo a journald, pero dentro del único suscriptor de `tracing` y
con la redacción de #73 en lugar de un vocabulario cerrado de eventos.
