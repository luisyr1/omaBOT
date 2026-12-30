//! `omabot`: cliente de línea de órdenes de omabotd.
//!
//! Síncrono y sin dependencias pesadas (ni tokio ni parser de argumentos): el coste de
//! arranque es prácticamente el de conectar al socket.

mod app;
mod bots;
mod brief;
mod bugreport;
mod campaign_report;
mod checkpoints;
mod ci;
mod contacts_lists;
mod contacts_report;
mod drafts;
mod fallback;
mod gateways;
mod goals;
mod inbox;
mod injection;
mod invoice_report;
mod local_csv;
mod logs;
mod memory;
mod merge;
mod notes;
mod openai_api;
mod pages;
mod permissions;
mod program;
#[cfg(target_os = "linux")]
mod purge;
mod receipts;
mod rounds;
mod routines;
mod search;
pub mod search_report;
mod secrets;
#[cfg(target_os = "linux")]
mod service;
mod sharing;
mod skills;
mod system;
mod terminal;
pub mod update;
mod usage;
mod utility;
mod vault;
mod watch_json;
mod web;
mod webhooks;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use omabot_proto::{
    Attachment, Bot, BotId, BotProposal, BotProposalState, BotVersion, BotVersionSource,
    ClientMessage, ConfigChange, DEFAULT_CHANNEL, Dispatch, Event, FormFieldKind, FormValues,
    GrantRequest, PermissionRule, Question, QuestionForm, QuestionState, Reply, Request,
    ServerMessage, Task, TaskState, UPLOAD_CHUNK_SIZE, Urgency, to_line, transport::LocalStream,
};

mod decide;
mod doctor;
mod queue;

/// Carpeta de datos de omaBOT: `OMABOT_DATA_DIR`, o `omabot` en `XDG_DATA_HOME` (o en
/// `~/.local/share`). Misma resolución que omabot-store, sin enlazar el almacén SQLite a la CLI.
pub(crate) fn data_dir() -> std::path::PathBuf {
    std::env::var_os("OMABOT_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::data_dir().map(|base| base.join("omabot")))
        .unwrap_or_else(|| std::env::temp_dir().join("omabot"))
}

const USAGE: &str = "\
omabot — habla con tu equipo de bots

Uso:
  omabot status                  Estado del daemon
  omabot web [--puerto N] [--carpeta DIR] [--abrir]
                                 Sirve la interfaz web solo en este equipo
  omabot actualizar              Muestra la revisión y pide confirmación en terminal.
  omabot actualizar --comprobar [--json]
                                 Compara la revisión instalada con la del canal de desarrollo.
  omabot actualizar --si --canal development --url URL --rama RAMA --sha SHA [--json]
                                 Instala solo si el origen y el SHA completo siguen coincidiendo.
  omabot actualizar --resultado [UUID] [--json]
                                 Recupera el último resultado del perfil.
  omabot actualizar --cancelar UUID [--json]
                                 Solicita cancelar la espera de esa operación.
  omabot modelos auxiliares [USO MOTOR[:MODELO]|ninguno|heredar]
                                 Consulta o cambia los modelos auxiliares sin reiniciar
  omabot config path             Ruta del archivo config.toml
  omabot config show             Ajustes efectivos y su origen
  omabot doctor [--json] [--detalle]
                                 Dice si omaBOT está listo o qué paso falta y, debajo, el
                                 diagnóstico: daemon y protocolo, datos y base de datos,
                                 motores, forjas, repositorios, log, sesión y llavero;
                                 ✓ bien, ! aviso, ✗ fallo (sale con 1 si es crítico), · no
                                 aplica. Sin secretos; --json para la app; --detalle muestra
                                 una a una las cuentas de forja sin verificar
  omabot bugreport [-o FICHERO] [-n LÍNEAS]
                                 Informe de fallo local: versiones, doctor, errores recientes,
                                 las últimas LÍNEAS (200) del log redactadas y los pánicos.
                                 Lo guarda en $XDG_STATE_HOME/omabot/bugreports (-o -: por
                                 stdout) para que lo revises; no envía nada
  omabot revisar-contactos [--json] ARCHIVO.csv
                                 Únicos, duplicados, coincidencias dudosas y filas aptas o
                                 excluidas de una lista de contactos, en Markdown (--json: un
                                 solo objeto). No muestra correos, nombres ni empresas: solo
                                 números de fila. «Apto» es que el archivo indica permiso y no
                                 consta baja, no una autorización legal. Lee un CSV UTF-8 de
                                 hasta 5 MiB, sin usar la red ni necesitar omaBOT en marcha.
                                 Columna obligatoria: correo; baja y permiso hacen falta para
                                 que haya aptos; nombre y empresa son opcionales. Con más de
                                 200 filas, la tabla solo lleva las excluidas y las dudosas.
  omabot revisar-contactos --exportar-aptos SALIDA.csv ARCHIVO.csv
                                 Guarda en SALIDA.csv los contactos aptos, uno por fila y en
                                 el orden de los aptos, con las columnas originales. Antepone
                                 un apóstrofo a las celdas que empiezan por =, +, -, @
                                 (también de ancho completo), tabulador, retorno o salto de
                                 línea. Nunca sobrescribe: si SALIDA.csv existe,
                                 falla. Por pantalla solo sale el recuento
  omabot revisar-contactos --exportar-revision SALIDA.csv A.csv [B.csv …]
                                 Guarda en SALIDA.csv una fila por fila de entrada: lista,
                                 fila, id de contacto, clase, apto (sí/no) y causa de
                                 exclusión. Sin correos, nombres ni empresas. El id son los 16
                                 primeros hex del SHA-256 del correo normalizado (vacío si no
                                 es válido): igual en cualquier lista y ejecución. Nunca
                                 sobrescribe
  omabot revisar-contactos [--json] A.csv B.csv [C.csv …]
                                 Cruza de 2 a 5 listas por correo: cada fila sale como «lista
                                 N, fila M», en el orden de los archivos, nunca con su nombre.
                                 Si una lista indica baja o un permiso denegado o desconocido,
                                 el contacto queda excluido aunque otra dé permiso, y el
                                 motivo dice qué lista y fila lo indican. Repetir un archivo
                                 no añade contactos
  omabot informe-campana [--json] ARCHIVO.csv
                                 CTR, conversión por clic, CPA y ROAS por campaña y moneda, en
                                 Markdown (--json: un objeto por línea). Lee un CSV UTF-8 de
                                 hasta 5 MiB, sin usar la red ni necesitar omaBOT en marcha.
                                 Columnas obligatorias: fecha (AAAA-MM-DD) y moneda; para las
                                 métricas, impresiones, clics, conversiones, gasto (o coste) e
                                 ingresos; campaña y periodo son opcionales. No distingue
                                 mayúsculas ni tildes. También valen en inglés: date, currency,
                                 impressions, clicks, conversions, spend, revenue, campaign y
                                 period
  omabot informe-campana [--json] --comparar ANTERIOR.csv ACTUAL.csv
                                 Valor anterior, actual, diferencia y cambio por campaña y
                                 moneda (--json: un solo objeto). Avisa si los periodos se
                                 solapan, duran distinto o tienen días incompletos
  omabot informe-ventas-netas [--json] VENTAS.csv GASTO.csv
                                 Venta neta (ingresos menos devoluciones) y ROAS para campaña,
                                 moneda y periodos alineados. Lee dos CSV locales sin red
  omabot informe-facturas [--json] --archivo PLATAFORMA PERIODO MONEDA FICHERO [--archivo PLATAFORMA PERIODO MONEDA FICHERO …]
                                 Concilia exportaciones Holded, Quipu y Odoo; separa moneda,
                                 anulaciones y abonos. Cada incidencia cita archivo y fila.
                                 Lee CSV locales de hasta 5 MiB sin red ni identificadores
  omabot informe-busquedas ANTERIOR.csv ACTUAL.csv [--json] [--umbral N] [--volumen N (por defecto 1000; 0 desactiva)] [--exportar-tareas SALIDA.csv] [--revision AAAA-MM-DD]
                                 Compara CSV locales de Search Console: clics, impresiones, CTR,
                                 diferencia de CTR en puntos y cambio relativo de clics por
                                 consulta, página, dispositivo y país. Marca muestras pequeñas
                                 con menos de 100 impresiones ( --umbral N; 0 desactiva);
                                 marca «volumen alto, CTR bajo» con --volumen N (mínimo 3 filas
                                 del mismo dispositivo y país) y lista aparte la posible
                                 competencia interna. Markdown muestra 200 filas; --json todas.
                                 --exportar-tareas crea una tarea por marca; --revision fija la
                                 próxima revisión (por defecto, hoy + 28 días).
  omabot bots                    Lista los bots
  omabot bots create --name NOMBRE --engine MOTOR [--role PLANTILLA | --template PLANTILLA]
                                 Crea un bot sin conceder capacidades ni reglas de plantilla.
                                 Hereda el modo global (Automático si no se ha configurado).
  omabot bot borrar BOT [--nuevo-principal BOT] [--si]
                                Retira un bot. Confirma con «sí» o --si.
  omabot bot BOT permisos auto|preguntar|heredar
                                 Cambia el modo de permisos. Sin modo, consulta el efectivo
  omabot permisos --global [auto|preguntar]
                                 Consulta o cambia el modo de permisos global por defecto
  omabot run BOT TEXTO --wait [--json] [--timeout SEGUNDOS]
                                 Envía una instrucción al bot y espera a sus turnos derivados.
                                 Plazo total, 300 s por defecto.
                                 --json: un evento JSON por línea en stdout
  omabot team apply FICHERO [--dry-run | --check | --allow-capabilities]
                                 Aplica un equipo TOML. --dry-run muestra el plan sin escribir.
                                 --check también simula y sale con 4 si hay diferencias.
                                 --allow-capabilities confirma las nuevas concesiones del fichero
  omabot plantillas --help       Exporta e importa plantillas de bots o equipos
                                 con vista previa y confirmación de capacidades
  omabot say [-c CANAL] [-a FICHERO]… [--modo MODO] [--sin-esperar] TEXTO…
                                 Habla con el Coordinador y muestra la respuesta en directo
                                 (sin TEXTO, lo lee de stdin; con -a adjunta ficheros). Si el
                                 bot está ocupado, MODO dice qué hacer: cola (por defecto:
                                 espera su turno y no se queda esperando la respuesta),
                                 dirigir (lo mete en el turno en curso si el motor sabe; si no,
                                 a la cola) o interrumpir (corta el turno y va el primero).
                                 «para» o «stop» como mensaje entero paran al bot ocupado sin
                                 pasar por la cola. --sin-esperar sale en cuanto el daemon
                                 acepta el mensaje, o a los 5 s si no contesta. Sale con 75
                                 si no se sabe si ha llegado. También: omabot enviar
  omabot cola [BOT] [-c CANAL|BOT] [--json]     Lo que espera turno en un bot (o en todos), en orden: tus
                                 mensajes primero, luego los de otros bots y los avisos
  omabot cola editar ID TEXTO…   Cambia el texto de un mensaje tuyo en cola (ID: el corto de
                                 la lista o el completo)
  omabot cola ya ID              Para el turno en curso y atiende ese mensaje tuyo el primero
  omabot cola quitar ID          Quita un mensaje de la cola (o cancela el turno que espera)
  omabot cola vaciar BOT         Vacía la cola de BOT; su turno en curso sigue
  omabot watch [--json [--detalle]] [--orden-exacta]
                                 Muestra eventos o un resumen JSON por cambio; --detalle añade
                                 lo que espera una decisión y los últimos mensajes
  omabot buscar [--en ÁMBITO] [--canal CANAL] [-n N] [--json] CONSULTA…
                                 Busca en las conversaciones, la memoria de los bots, las
                                 tareas y rutinas y las skills, sin distinguir mayúsculas ni
                                 tildes (sin LLM). Todas las palabras tienen que aparecer;
                                 \"entre comillas\", frase exacta; -palabra, que no aparezca.
                                 ÁMBITO: todo, mensajes, memoria, tareas, rutinas o skills;
                                 con --canal, solo los mensajes de ese canal
  omabot tasks [--state ESTADO] [--json]
                                 Lista las tareas (estados: pending, assigned, in_progress,
                                 pr_open, in_review, changes_requested, awaiting_merge,
                                 stopped, merged, cancelled, failed)
  omabot objetivo TAREA [--json] Consulta el objetivo y el último veredicto
  omabot objetivo TAREA iniciar OBJETIVO CRITERIOS ITERACIONES SEGUNDOS COSTE_MICROS
                                 Sigue iterando hasta que el juez confirme. El coste se indica
                                 en millonésimas de USD (1000000 = 1 USD). Para: omabot parar BOT
  omabot dispatches [--json] TAREA
                                 Intentos de una tarea (TAREA: el id corto de `tasks` o el
                                 completo): bot, estado y el informe final de cada uno
  omabot audit [--bot BOT] [--type TIPO] [--since FECHA] [--json]
                                 Consulta la auditoría (fecha UTC o RFC 3339)
  omabot paginas listar CANAL   Lista el título, ID y versión de las páginas del canal
  omabot paginas leer CANAL ID  Imprime la última versión en Markdown
  omabot recibos verificar|exportar
                                 Comprueba la cadena o exporta los recibos como JSONL
  omabot puntos TAREA [deshacer PUNTO|último]
                                 Lista puntos de control o muestra y confirma la restauración
  omabot notas TAREA [--json]    Notas por línea sobre el diff de una tarea: dónde, si están
                                 pendientes o enviadas y si se han quedado desfasadas
  omabot notas TAREA diff [--json]
                                 Diff del worktree de la tarea contra su base (lo confirmado y
                                 lo que no), con números de línea y las notas debajo
  omabot notas TAREA nueva [--viejo] RUTA:LÍNEA TEXTO…
                                 Apunta una nota en esa línea (--viejo: la de la base, para
                                 comentar una línea quitada)
  omabot notas TAREA borrar ID   Borra una nota (ID: el corto de la lista o el completo)
  omabot notas TAREA enviar [TEXTO…]
                                 Manda las pendientes al bot programador de la tarea en un
                                 solo aviso (con TEXTO como comentario general) y le lanza
                                 el turno
  omabot merge TAREA [--sha SHA] [--si] [--json]
                                 PR de la tarea para fusionar: cabecera, CI, conflictos,
                                 resumen del Coordinador y aprobaciones. Si está listo, pide
                                 confirmación y aprueba el merge en esa cabecera (--sha: la
                                 que has revisado; --si: sin preguntar; --json: solo mira)
  omabot worktrees [--json]      Worktrees de las tareas: tarea, rama, estado, tamaño, edad
                                 y qué haría la limpieza
  omabot worktrees prune [--apply] [--keep-days N] [--failed-days N] [--json]
                                 Limpia los worktrees de tareas cerradas, fallidas o
                                 huérfanas según la política; sin --apply solo lo simula.
                                 Archiva los cambios sin confirmar y conserva las ramas con
                                 commits sin empujar
  omabot disco [--json]          Espacio libre del disco de datos y de los worktrees, umbral
                                 del aviso y lo que más ocupa (worktrees, target/, logs)
  omabot disco liberar [--target] [--si] [--json]
                                 Enseña qué se puede borrar sin perder trabajo (worktrees de
                                 tareas fusionadas o canceladas sin cambios ni commits sin
                                 empujar; con --target, también los target/ que nadie usa) y
                                 lo borra tras confirmar (--si: sin preguntar)
  omabot disco umbral [TAMAÑO] [PORCENTAJE%] | off
                                 Avisa en la bandeja con menos de TAMAÑO libre y del
                                 PORCENTAJE del disco (de fábrica, 10G y 5%)
  omabot procesos [--json]       Procesos que lanzaron los bots y siguen vivos (motores,
                                 órdenes en segundo plano, servidores que dejó un turno)
  omabot procesos parar PID… | --bot BOT | --restos
                                 Los para (SIGTERM y, si no, SIGKILL). --restos: los que ya
                                 no son de ningún turno ni orden en marcha
  omabot bandeja [--json]        Lo que te necesita en todos los bots y canales: preguntas y
                                 aprobaciones, propuestas, PR listos, tareas fallidas y bots
                                 en error, en orden, con qué hacer; y los no leídos por canal
  omabot bandeja leido CANAL     Marca el canal como leído (en todos los clientes)
  omabot bandeja posponer CANAL [MIN]  Pospone un chat (MIN minutos o hasta que un bot te
                                 necesite); omabot bandeja archivar CANAL lo archiva y
                                 omabot bandeja despertar CANAL lo devuelve
  omabot questions [--all] [--json] [--orden-exacta]
                                 Preguntas de los bots pendientes de respuesta
  omabot answer [--sesion | --siempre | --siempre-regla] ID TEXTO…
                                 Responde a una pregunta (ID: el corto de `questions` o el
                                 completo; TEXTO: libre o el número de una opción). Si tiene
                                 campos, CAMPO=VALOR… (varias: a,b) o --por-defecto: lo que no
                                 des vale su valor por defecto. En las
                                 aprobaciones, --sesion la permite hasta reiniciar omabotd,
                                 --siempre crea una regla allow exacta en la configuración del
                                 bot y --siempre-regla, la regla sugerida de la tarjeta
                                 (p. ej. Bash(cargo test:*))
  omabot decidir ID --vista HUELLA permitir|denegar
                                 Para complementos (la barra de Omarchy): decide lo que se
                                 ha visto en `watch --json --detalle`, solo por esta vez y
                                 solo si no ha cambiado. Escribe el resultado en JSON.
                                 Las preguntas se contestan en la app o con `answer`
  omabot nueva BOT               Nueva conversación con BOT: olvida la sesión de su motor en
                                 su canal y deja un separador; el historial sigue y conserva
                                 su memoria, sus ficheros y sus rutinas (alias: new-chat)
  omabot cancel BOT              Para el turno en curso de un bot y los que tenga en cola
                                 (BOT: nombre o id); mata los procesos de su motor
  omabot parar [BOT|--todo]     Para a un bot y, en cascada, lo que encargó (bot_send,
                                 tareas); con --todo (o --all), todos los turnos en marcha,
                                 y rutinas y rondas en pausa hasta `omabot reanudar`.
                                 Los mensajes tuyos en cola se quedan; las tareas que se
                                 movían quedan paradas (alias: stop)
  omabot reanudar               Reanuda las rutinas y las rondas que dejó en pausa
                                 `parar --todo` (lo que tocaba mientras no se recupera)
  omabot retomar TAREA          Retoma una tarea parada o fallida con PR abierto y worktree
                                 y avisa a su bot (TAREA: id completo o abreviado; alias: resume)
  omabot aparte BOT PREGUNTA…   Pregunta lateral a un bot: contesta en un turno aparte, sin
                                 herramientas, con su actividad reciente; ni la pregunta ni
                                 la respuesta entran en su conversación y no corta su turno
                                 (alias: btw)
  omabot front [--coordination] BOT
                                 Hace de BOT el bot principal (atiende #general); con
                                 --coordination le da además la capacidad de coordinar
  omabot proposals [--all] [--json]
                                 Cambios de configuración que unos bots proponen para otros
                                 (bot_update), con su diff; nada se aplica sin aceptarlo
  omabot accept ID               Acepta una propuesta (ID: el corto de `proposals` o el
                                 completo); se aplica y queda como versión
  omabot reject ID               Rechaza una propuesta; la configuración no cambia
  omabot history [--limit N] [--json] BOT
                                 Versiones de la configuración de BOT con su diff
  omabot revert BOT VERSIÓN      Vuelve a la configuración de esa versión (crea otra)
  omabot permisos BOT [--json]   Reglas de permisos de BOT en orden (allow/ask/deny; gana
                                 deny, luego ask; sin regla, se pregunta)
  omabot permisos BOT añadir [--pos N] EFECTO REGLA
                                 Añade una regla (EFECTO: permitir, preguntar o denegar;
                                 REGLA: Bash(git status*), Edit(src/**),
                                 WebFetch(domain:docs.rs), pr_create…; con «@persona»
                                 detrás, solo en los turnos de ese origen: persona, bot,
                                 rutina, ronda, suceso, reanudacion, sistema). Crea una
                                 versión
  omabot permisos BOT editar N EFECTO REGLA
                                 Cambia la regla N
  omabot permisos BOT quitar N   Quita la regla N
  omabot permisos BOT programador
                               Añade las reglas de serie que le falten al programador
  omabot respaldo BOT [--json]   Motores de respaldo de BOT en orden (#40): si su motor
                                 llega al límite de uso o falla la cuenta, el turno sigue
                                 una vez en el siguiente que sirva, en sesión nueva
  omabot respaldo BOT MOTOR[:MODELO]… [--esperar|--cambiar]
                                 Pone la lista (codex ollama:qwen3, o separada por comas);
                                 --esperar: ante un límite de uso espera al reinicio en vez
                                 de cambiar; --cambiar lo deshace
  omabot respaldo BOT --ninguno  Quita la lista (vuelve a esperar al reinicio)
  omabot inyeccion BOT [avisar|bloquear] [--json]
                                 Modo del escáner de inyección de BOT (#71): avisar (por
                                 defecto) cerca lo sospechoso como dato con un aviso;
                                 bloquear no le pasa lo que tiene confianza alta
  omabot rutinas [--bot BOT] [--json]
                                 Rutinas de los bots: cuándo se disparan, próxima hora y
                                 cómo fue la última
  omabot rutinas crear --bot BOT --nombre NOMBRE CUÁNDO [OPCIONES] INSTRUCCIÓN…
                                 Crea una rutina. CUÁNDO: --cron \"0 9 * * 1-5\" [--tz ZONA],
                                 --suceso TIPO [--repo R] [--rama B] [--tarea ID] [--pr N]
                                 [--estado E] (task_state, pr_merged, pr_closed, ci_failed,
                                 ci_passed, review_received, daemon_started) o
                                 --en-minutos N (una vez; con --suceso, es el plazo).
                                 OPCIONES: --si-issues ETIQUETA[,…] [--repo R] (solo si hay
                                 issues abiertas), --si-orden ORDEN (solo si sale con 0)
                                 [--si-cambia] (y solo si su salida ha cambiado),
                                 --sesion-nueva (cada ejecución en una sesión del motor
                                 aparte), --durante DÍAS (se desactiva sola después),
                                 --veces N (como mucho N ejecuciones), --motor M y
                                 --modelo X (el del bot o uno de sus respaldos),
                                 --herramientas CAP[,…] (solo esas: nunca más que el bot),
                                 --sin-recuperar, --desactivada. Cada ejecución recibe el
                                 informe anterior; si no hay novedades, el bot responde
                                 NO_REPLY y no se publica nada
  omabot rutinas activar ID      Activa una rutina (ID: el corto o el completo)
  omabot rutinas desactivar ID   La desactiva (no se dispara hasta activarla)
  omabot rutinas borrar ID       La borra con su historial
  omabot rutinas ejecutar ID     La dispara ya, sin precomprobación
  omabot rutinas historial [--limit N] [--json] ID
                                 Ejecuciones de una rutina, de la más nueva a la más antigua
  omabot rutinas propuestas [--all] [--json]
                                 Rutinas que proponen los bots (routine_propose); un cambio
                                 de una rutina se ve campo a campo
  omabot rutinas aceptar ID      Acepta una propuesta: crea la rutina (o aplica el cambio)
  omabot rutinas rechazar ID     Rechaza una propuesta
  omabot ronda [--ahora] [--json] BOT
                                 Rondas de BOT: si están encendidas, cada cuánto y en qué
                                 horas, su RONDA.md y cómo fue la última. Con --ahora sale de
                                 ronda ya (solo lectura) y muestra lo que diga o proponga
  omabot ronda config BOT [--on|--off] [--cada MIN] [--horas 09:00-21:00]
                                 [--zona ZONA|--zona-sistema] [--vigila TEXTO |
                                 --vigila-fichero FICHERO | --sin-vigilar]
                                 Cambia sus rondas; --vigila escribe su RONDA.md (qué mirar
                                 además de las señales de omaBOT)
  omabot memoria [--json] BOT    Memoria de BOT (MEMORY.md): cada entrada con su id, fecha,
                                 origen y marcas (fijada, hasta), y 🔒 si el ordenado no
                                 puede tocarla
  omabot memoria ordenar BOT [--ahora] [--on|--off] [--cada DÍAS]
                                 [--motor MOTOR[:MODELO] | --motor-del-bot] [--json]
                                 Ordenado periódico de su memoria (semanal de fábrica): cómo
                                 fue el último y qué se puede deshacer. Con --ahora lo lanza
                                 ya y muestra la propuesta (una tarjeta con el diff que se
                                 acepta en omabot sugerencias); --motor elige uno más barato
  omabot memoria deshacer BOT    Deshace el último cambio automático de su memoria (un
                                 ordenado aceptado o las entradas caducadas)
  omabot memoria fijar BOT ID    Fija una entrada: el ordenado no la toca (soltar, al revés)
  omabot sugerencias [--todas] [--json]
                                 Tarjetas que proponen los bots (tareas, empujones y
                                 seguimientos); nada pasa sin aceptarlas
  omabot sugerencias ver ID      Muestra la propuesta, incluida la skill o sus cambios
  omabot sugerencias aceptar ID  Acepta una: omaBOT hace lo que dice (crea la tarea, avisa…)
  omabot sugerencias descartar ID
                                 La descarta; no se vuelve a ofrecer en unos días
  omabot borradores [--todos] [--json]
                                 Lo que un bot publicaría con tu cuenta sin que lo hayas
                                 pedido en el chat (una rutina que abre una issue…): queda
                                 aquí hasta que lo envíes o lo descartes
  omabot borradores enviar ID [--titulo T] [--texto-stdin]
                                 Lo publica tal cual o con el título y el texto que le pases
  omabot borradores descartar ID
  omabot skills [--bot BOT] [--json]
                                 Biblioteca de skills (SKILL.md): las de omaBOT y las de
                                 solo lectura (~/.agents/skills, OMABOT_SKILLS_DIRS); con
                                 --bot, las activas de BOT marcadas con ●
  omabot skills ensenar tarea TAREA | conversacion ID_RESPUESTA
                                 Redacta un borrador de skill para revisión, sin guardarlo
  omabot skills ver NOMBRE       Una skill con su SKILL.md y sus ficheros de apoyo
  omabot skills nueva NOMBRE --desc DESCRIPCIÓN [--fichero CUERPO.md] [--sustituir]
                                 Crea una skill (el cuerpo, de CUERPO.md o de stdin)
  omabot skills importar RUTA [--nombre NOMBRE] [--sustituir]
                                 Copia a la biblioteca una carpeta con SKILL.md (de Hermes,
                                 de ~/.claude/skills…) con sus ficheros, sin enlaces ni
                                 permisos de ejecución: nada se ejecuta solo
  omabot skills borrar NOMBRE    La borra de la biblioteca y la desactiva en todos los bots
  omabot skills activar BOT NOMBRE…
                                 Activa skills en BOT (su índice va en su prompt; con
                                 Claude Code, se cargan de forma nativa)
  omabot skills desactivar BOT NOMBRE…
  omabot boveda                   Gestiona logins por sitio (listar, guardar, borrar,
                                 conceder, revocar). Los valores se leen sin eco.
  omabot secretos [BOT]          Secretos guardados de los bots (o de BOT): nombre de la
                                 variable de entorno y para qué; nunca el valor
  omabot secretos pendientes     Peticiones de secreto de los bots (secret_request)
  omabot secretos dar ID         Da el valor de una petición: se lee sin mostrarlo (o de
                                 stdin) y va directo al llavero; el bot solo ve su nombre
  omabot secretos forja BOT ID-COMPLEMENTO [--revocar]
                                 Identidad de forja para PR del bot, en el llavero
  omabot secretos motor claude [--revocar]
                                 Guarda o revoca el token de claude setup-token
  omabot secretos revocar BOT NOMBRE
                                 Lo borra del llavero y deja de dárselo al bot
  omabot api [estado|activar [PUERTO]|desactivar|token]
      Configura la API HTTP local compatible con OpenAI.
  omabot webhooks [estado|complementos|activar ID REPO[,REPO…] [DIRECCION:PUERTO]|desactivar]
      Configura el receptor HTTP de eventos de forja.
  omabot pasarela [telegram|slack|discord] [estado] [--json]
                                 Pasarelas de chat (#137): conexión, chats emparejados y
                                 remitentes ignorados. Apagadas por defecto
  omabot pasarela <telegram|slack|discord> configurar [--token] [--on|--off] [--solo-privados|--grupos] [--menciones|--todos]
                                 Lee las credenciales sin eco (o de stdin) y las guarda
                                 en el llavero. Slack pide dos líneas: bot y aplicación.
                                 Sin opciones: guarda las credenciales y la enciende
  omabot pasarela <telegram|slack|discord> emparejar
                                 Da un código (vale una hora): mándalo a tu bot desde
                                 el chat (el código solo o /start CÓDIGO). Solo los chats emparejados
                                 hablan con omaBOT; los demás se ignoran en silencio
  omabot pasarela <telegram|slack|discord> desemparejar CHAT
                                 Deja de atender ese chat
  omabot pasarela <telegram|slack|discord> parte CHAT si|no
                                 Si ese chat recibe el parte diario
  omabot pasarela <telegram|slack|discord> quitar
                                 La apaga, borra el token del llavero y olvida los chats
  omabot parte [--ahora] [--json]
                                 El parte diario: lo que te espera y lo que ha pasado desde
                                 el anterior, hecho por omaBOT sin gastar turnos. Sale cada
                                 día a su hora en el canal del Coordinador y se edita en su
                                 sitio. Con --ahora lo hace ya (o pone al día el de hoy)
  omabot parte config [--on|--off] [--hora HH:MM] [--zona ZONA|--zona-sistema]
                                 [--comentario|--sin-comentario]
                                 Cambia el parte: hora (08:30 por defecto), zona y si el
                                 Coordinador lo comenta (un turno; apagado por defecto)
  omabot uso [--dia|--semana|--mes] [--por bot|motor|dia] [--json]
                                 Uso de los motores de hoy (o de esta semana o este mes, en
                                 hora local): turnos, tokens de entrada, salida y caché,
                                 coste y duración. El coste es el que informa el motor (hoy,
                                 Claude Code); si no lo da, «—»: omaBOT no inventa precios.
                                 Con los límites que hayas puesto, su barra con la marca de
                                 ritmo (cuánto de la ventana ha pasado), y los motores que
                                 esperan al reinicio de su límite de uso
  omabot uso limite MOTOR|@BOT dia|semana|mes [--tokens N] [--dolares X] [--quitar]
                                 Pone (o quita) un límite de uso a un motor o a un bot. Al
                                 80 % queda avisado en su actividad; al 100 % no empieza
                                 turnos nuevos: sigue en su motor de respaldo o espera al
                                 reinicio de la ventana (si no cabe en la espera, falla)
  omabot terminal [--canal CANAL] [--minutos N] BOT
                                 Abre aquí la sesión del motor de BOT (Claude Code, Codex o
                                 Grok) con su contexto; mientras, sus mensajes de ese canal
                                 (su directo por defecto) esperan en cola. Al salir se la
                                 devuelve a omaBOT; si no, caduca (240 min por defecto)
  omabot terminal --devolver [--canal CANAL] BOT
                                 Devuelve una sesión que quedó en la terminal
  omabot rapido [--bot BOT] [TEXTO…]
                                 Abre el chat rápido de la app de escritorio (o lo cierra si
                                 ya está delante) para hablar con el Coordinador. Con TEXTO lo
                                 deja escrito sin enviarlo (Intro lo envía); con --bot, con
                                 ese bot. Si la app no está abierta, la arranca. Para Hyprland:
                                 bind = SUPER, B, exec, omabot rapido
  omabot abrir [ENLACE]          Enfoca la app de escritorio (o la arranca); con ENLACE
                                 (omabot://bot/ID, omabot://chat/CANAL, omabot://tarea/ID, omabot://prompt?text=…),
                                 lo abre en ella
  omabot logs [-f] [-n N] [--file | --journal]
                                 Últimas N líneas (100) del log de omabotd; -f lo sigue.
                                 Lee $XDG_STATE_HOME/omabot/logs o, si no hay archivos,
                                 journalctl --user -u omabotd (no conecta con el daemon)
  omabot service install [--bin RUTA] [--forzar]
                                 Instala la unidad systemd de usuario de omabotd; no activa ni
                                 arranca nada. Si la has cambiado, no la pisa: --forzar la
                                 aparta a una copia
  omabot service renovar [--simular]
                                 Pone al día la unidad instalada, con el mismo programa. Lo hace
                                 ya el instalador al actualizar. Si la has cambiado, la conserva y
                                 dice qué le falta
  omabot service enable [--ahora]
                                 Arranca omabotd al iniciar sesión (--ahora: y también ya)
  omabot service status          Unidad instalada, estado, reinicios, último fallo y qué datos usa
  omabot service uninstall [--parar] [--forzar]
                                 Quita el servicio y conserva los datos. Con omabotd en marcha
                                 pide --parar, porque corta los turnos de los bots
  omabot uninstall [--purge [--simular]]
                                 Sin opciones, retira con seguridad la unidad y conserva los datos.
                                 --purge también retira credenciales seleccionadas y lleva los
                                 datos a la papelera: con omaBOT parado, en una terminal y tras
                                 confirmarlo. --simular solo enseña el plan
  omabot help | --version

Con --help (o -h), cualquier orden muestra su ayuda y no hace nada más. Un TEXTO
que empiece por «-» va detrás de `--`: omabot say -- -texto

Primer uso:
  1. Comprueba el entorno y los motores: omabot doctor
  2. Si omabotd no responde, consulta `omabot service status`. Si la unidad está
     instalada pero inactiva, arráncala con `omabot service enable --ahora`;
     si no está instalada, ejecuta primero `omabot service install` y luego
     `omabot service enable --ahora`.
  3. Configura e inicia sesión en un motor compatible, y crea tu primer bot:
     omabot bots create --name NOMBRE --engine MOTOR
  4. Habla con el Coordinador: omabot say Hola

Perfil: omabot --profile NOMBRE ORDEN
Socket: $OMABOT_SOCKET o $XDG_RUNTIME_DIR/omabot/omabotd.sock sin perfil";

const USAGE_EN: &str = "\
omabot — talk to your bot team

Usage:
  omabot status                  Show daemon status
  omabot web [--puerto N] [--carpeta DIR] [--abrir]
                                 Serve the web interface on this device only
  omabot actualizar              Show the revision and ask for confirmation
  omabot modelos auxiliares      Manage auxiliary models
  omabot config                  View configuration
  omabot doctor [--json]         Diagnose the environment
  omabot bugreport               Save a local diagnostic report
  omabot revisar-contactos       Review or cross local CSV contact lists without showing personal data
  omabot informe-campana         Report campaign metrics from a local CSV
  omabot informe-facturas [--json] --archivo PLATAFORMA PERIODO MONEDA FICHERO [--archivo PLATAFORMA PERIODO MONEDA FICHERO …]
                                 Reconcile local invoice exports from Holded, Quipu or Odoo
  omabot informe-ventas-netas    Report net sales and ad spend from two local CSV files
  omabot informe-busquedas ANTERIOR.csv ACTUAL.csv [--json] [--umbral N] [--volumen N (default 1000; 0 disables)] [--exportar-tareas OUTPUT.csv] [--revision YYYY-MM-DD]
                                 Compare Search Console clicks, impressions and CTR by query,
                                 page, device and country. Mark samples below 100 impressions
                                 (--umbral N; 0 disables) and list possible
                                 Mark high-volume low CTR with --volumen N (minimum 3 matching
                                 device and country rows), and list internal competition separately.
                                 Markdown shows at most 200 rows; --json returns all comparisons.
                                 --exportar-tareas creates one task per mark; --revision sets
                                 the next review date (default: today + 28 days).
  omabot bots                    List or create bots
  omabot bot                     Manage a bot
  omabot permisos                View or change permissions
  omabot run                     Send a message and wait
  omabot team apply              Apply a TOML team
  omabot plantillas              Import or export templates
  omabot say                     Talk to the Coordinator
  omabot cola                    View and manage queued messages
  omabot watch                   Watch events
  omabot buscar                  Search conversations and data
  omabot tasks                   List tasks
  omabot objetivo                View or run an objective
  omabot dispatches              List task attempts
  omabot audit                   View the audit log
  omabot paginas                 Read channel pages
  omabot recibos                 Verify or export receipts
  omabot puntos                  List checkpoints
  omabot notas                   View and manage task notes
  omabot merge                   Review a task pull request
  omabot worktrees               View or clean task worktrees
  omabot disco                   View or free disk space
  omabot procesos                View or stop processes
  omabot bandeja                 View items needing attention
  omabot questions               List pending questions
  omabot answer                  Answer a question
  omabot decidir                 Decide from a desktop widget
  omabot nueva                   Start a new conversation
  omabot cancel                  Stop a bot's current and queued turns
  omabot parar                   Stop a bot and its descendants
  omabot reanudar                Resume routines and rounds
  omabot retomar                 Resume a task
  omabot aparte                  Ask a side question
  omabot front                   Set the primary bot
  omabot proposals               Review configuration proposals
  omabot accept                  Accept a proposal
  omabot reject                  Reject a proposal
  omabot history                 View configuration history
  omabot revert                  Restore a configuration version
  omabot respaldo                Configure backup engines
  omabot inyeccion               Configure injection protection
  omabot rutinas                 View and manage routines
  omabot ronda                   Configure or run a round
  omabot memoria                 View and manage memory
  omabot sugerencias             Review suggestions
  omabot borradores              View and manage drafts
  omabot skills                  View and manage skills
  omabot boveda                  Manage site logins
  omabot secretos                Manage bot secrets
  omabot api                     Manage the local API
  omabot webhooks                Manage forge webhooks
  omabot pasarela                Configure chat gateways
  omabot parte                   Configure or run a brief
  omabot uso                     View usage and limits
  omabot terminal                Open a bot terminal
  omabot rapido                  Send a quick message
  omabot abrir                   Open the desktop app
  omabot logs                    View daemon logs
  omabot service                 Manage the Linux service
  omabot uninstall               Uninstall omaBOT
  omabot help | --version        Show this help or version

First run: omabot doctor, omabot service status, omabot service install,
omabot service enable --ahora, create a bot with `omabot bots create`, then
talk to the Coordinator with `omabot say Hello`.

Profile: omabot --profile NAME COMMAND
Socket: $OMABOT_SOCKET or $XDG_RUNTIME_DIR/omabot/omabotd.sock without a profile
Help for individual commands is still in Spanish.
Full syntax: omabot <command> --help (in Spanish).";

fn help_is_english(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> bool {
    [lc_all, lc_messages, lang]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
        .is_some_and(|value| {
            value.strip_prefix("en").is_some_and(|suffix| {
                suffix.is_empty()
                    || suffix
                        .chars()
                        .next()
                        .is_some_and(|separator| matches!(separator, '_' | '-' | '.' | '@'))
            })
        })
}

fn root_usage() -> &'static str {
    if help_is_english(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_MESSAGES").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    ) {
        USAGE_EN
    } else {
        USAGE
    }
}

fn main() -> ExitCode {
    // Rust ignora SIGPIPE. Recupera la terminación habitual de Unix cuando
    // el lector cierra la tubería, antes de que `println!` pueda entrar en pánico.
    #[cfg(unix)]
    // SAFETY: SIGPIPE y SIG_DFL son constantes válidas y no se instala un callback.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = match omabot_proto::paths::take_profile_arg(&args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    // `--help`/`-h` en cualquier orden: ayuda y fuera, sin conectar al daemon.
    if let Some((cmd, rest)) = args.split_first()
        && cmd == "bots"
        && wants_help(rest)
    {
        return ci::exit(bots::run(rest).map(|()| 0));
    }
    if let Some((cmd, rest)) = args.split_first()
        && wants_help(rest)
        && cmd != "logs"
        && let Some(help) = command_help(cmd)
    {
        println!("{help}");
        return ExitCode::SUCCESS;
    }
    let result = match args.first().map(String::as_str) {
        Some("run") => return ci::exit(ci::run(&args[1..])),
        Some("team") => return ci::exit(ci::team(&args[1..])),
        Some("status") => cmd_status(),
        Some("web") => return ci::exit(web::run(&args[1..]).map(|()| 0)),
        Some("actualizar") => return update::run(&args[1..]),
        Some("config") => cmd_config(&args[1..]),
        Some("doctor") => doctor::run(&args[1..]),
        Some("bugreport") => bugreport::cmd_bugreport(&args[1..]),
        Some("revisar-contactos") => contacts_report::cmd_contacts_report(&args[1..]),
        Some("informe-campana") => campaign_report::cmd_campaign_report(&args[1..]),
        Some("informe-ventas-netas") => campaign_report::cmd_net_sales(&args[1..]),
        Some("informe-facturas") => invoice_report::run(&args[1..]),
        Some("informe-busquedas") => search_report::run(&args[1..]),
        Some("bots") => bots::run(&args[1..]),
        Some("bot") if args.get(1).is_some_and(|a| a == "borrar") => cmd_delete_bot(&args[2..]),
        Some("bot") => permissions::cmd_bot_permissions(&args[1..]),
        Some("plantillas") => sharing::run(&args[1..]),
        Some("say" | "enviar") => return ci::exit(cmd_say(&args[1..])),
        Some("cola" | "queue") => queue::cmd_queue(&args[1..]),
        Some("watch") => cmd_watch(&args[1..]),
        Some("tasks") => cmd_tasks(&args[1..]),
        Some("objetivo" | "goal") => goals::cmd_goal(&args[1..]),
        Some("dispatches") => cmd_dispatches(&args[1..]),
        Some("worktrees") => cmd_worktrees(&args[1..]),
        Some("disco" | "disk") => system::cmd_disk(&args[1..]),
        Some("procesos" | "processes") => system::cmd_processes(&args[1..]),
        Some("questions") => cmd_questions(&args[1..]),
        Some("bandeja" | "inbox") => inbox::cmd_inbox(&args[1..]),
        Some("answer") => cmd_answer(&args[1..]),
        Some("decidir") => return ci::exit(decide::run(&args[1..])),
        Some("cancel") => cmd_cancel(&args[1..]),
        Some("nueva" | "new-chat") => cmd_new_conversation(&args[1..]),
        Some("parar" | "stop") => cmd_stop(&args[1..]),
        Some("retomar" | "resume") => cmd_resume(&args[1..]),
        Some("aparte" | "btw") => cmd_aside(&args[1..]),
        Some("reanudar") => cmd_resume_scheduler(&args[1..]),
        Some("front") => cmd_front(&args[1..]),
        Some("proposals") => cmd_proposals(&args[1..]),
        Some("accept") => cmd_decide(&args[1..], true),
        Some("reject") => cmd_decide(&args[1..], false),
        Some("history") => cmd_history(&args[1..]),
        Some("revert") => cmd_revert(&args[1..]),
        Some("logs") => logs::cmd_logs(&args[1..]),
        #[cfg(target_os = "linux")]
        Some("service") => service::cmd_service(&args[1..]),
        #[cfg(target_os = "linux")]
        Some("uninstall") => service::cmd_uninstall(&args[1..]),
        #[cfg(not(target_os = "linux"))]
        Some("service") => Err("omabot service solo está disponible con systemd en Linux".into()),
        #[cfg(not(target_os = "linux"))]
        Some("uninstall") => {
            Err("omabot uninstall solo está disponible con systemd en Linux".into())
        }
        Some("rutinas") => routines::cmd_routines(&args[1..]),
        Some("ronda") => rounds::cmd_round(&args[1..]),
        Some("sugerencias") => rounds::cmd_suggestions(&args[1..]),
        Some("borradores") => drafts::cmd_drafts(&args[1..]),
        Some("memoria" | "memory") => memory::cmd_memory(&args[1..]),
        Some("skills") => skills::cmd_skills(&args[1..]),
        Some("boveda" | "bóveda") => vault::cmd_vault(&args[1..]),
        Some("secretos") => secrets::cmd_secrets(&args[1..]),
        Some("api") => openai_api::cmd_api(&args[1..]),
        Some("webhooks") => webhooks::cmd_webhooks(&args[1..]),
        Some("pasarela" | "pasarelas") => gateways::cmd_gateway(&args[1..]),
        Some("parte") => brief::cmd_brief(&args[1..]),
        Some("terminal") => terminal::cmd_terminal(&args[1..]),
        Some("puntos") => checkpoints::run(&args[1..]),
        Some("paginas") => pages::run(&args[1..]),
        Some("recibos") => receipts::run(&args[1..]),
        Some("audit") => receipts::audit(&args[1..]),
        Some("notas") => notes::cmd_notes(&args[1..]),
        Some("buscar" | "search") => search::cmd_search(&args[1..]),
        Some("permisos") => permissions::cmd_permissions(&args[1..]),
        Some("modelos") if args.get(1).is_some_and(|s| s == "--help" || s == "-h") => {
            println!("{}", utility::help());
            Ok(())
        }
        Some("modelos") if args.get(1).is_some_and(|s| s == "auxiliares") => {
            utility::cmd_auxiliary(&args[2..])
        }
        Some("respaldo") => fallback::cmd_fallback(&args[1..]),
        Some("inyeccion" | "inyección") => injection::cmd_injection(&args[1..]),
        Some("uso" | "usage") => usage::cmd_usage(&args[1..]),
        Some("merge") => merge::cmd_merge(&args[1..]),
        Some("rapido" | "rápido") => app::cmd_rapido(&args[1..]),
        Some("abrir" | "open") => app::cmd_abrir(&args[1..]),
        Some("--version" | "-V") => {
            println!("omabot {}", update::identity::BuildIdentity::current());
            Ok(())
        }
        Some("help" | "--help" | "-h") | None => {
            println!("{}", root_usage());
            Ok(())
        }
        Some(other) => Err(format!("orden desconocida: {other}\n\n{}", root_usage())),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("omabot: {e}");
            ExitCode::FAILURE
        }
    }
}

type Res<T> = Result<T, String>;

fn cmd_config(args: &[String]) -> Res<()> {
    match args {
        [sub] if sub == "path" => {
            let path =
                omabot_config::path().ok_or("No se encontró el directorio de configuración")?;
            println!("{}", path.display());
        }
        [sub] if sub == "show" => {
            let settings = omabot_config::Settings::load()?;
            fn print_setting(name: &str, setting: omabot_config::Setting<impl std::fmt::Display>) {
                println!("{name} = {} ({})", setting.value, setting.source.label());
            }
            print_setting("fake_delay_ms", settings.fake_delay_ms);
            print_setting("replay_limit", settings.replay_limit);
            print_setting("pr_sync_secs", settings.pr_sync_secs);
            print_setting("history_limit", settings.history_limit);
            print_setting("events_limit", settings.events_limit);
        }
        _ => return Err("Uso: omabot config path|show".into()),
    }
    Ok(())
}

/// ¿Pide ayuda? Solo cuenta lo que va antes de `--`: detrás, todo es texto.
fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h")
}

/// Ayuda de una orden: sus líneas de [`USAGE`] más la nota común. `None` si no existe.
fn command_help(cmd: &str) -> Option<String> {
    if let Some(help) = app::command_help(cmd) {
        return Some(help.into());
    }
    let prefix = format!("  omabot {cmd}");
    let mut lines = USAGE.lines().skip_while(|l| {
        !(l.starts_with(&prefix) && l[prefix.len()..].chars().next().is_none_or(|c| c == ' '))
    });
    let first = lines.next()?;
    let mut out = format!("Uso:\n{first}");
    // Las líneas de continuación van más sangradas que la de la orden; las subórdenes
    // (`omabot worktrees prune`) van detrás.
    let sub = format!("{prefix} ");
    for l in lines.take_while(|l| l.starts_with("    ") || l.starts_with(&sub)) {
        out.push('\n');
        out.push_str(l);
    }
    out.push_str("\n\nUn TEXTO que empiece por «-» va detrás de `--` (omabot say -- -texto).");
    Some(out)
}

/// Palabras de texto libre: lo que empieza por `-` antes de `--` es una opción desconocida.
fn free_word(a: &str, cmd: &str) -> Res<()> {
    if a.len() > 1 && a.starts_with('-') {
        return Err(format!(
            "opción desconocida: {a}\n  para enviar un texto que empiece por «-», ponlo tras `--`: \
             omabot {cmd} -- {a}"
        ));
    }
    Ok(())
}

// ─────────────────────────── Conexión ───────────────────────────

struct Conn {
    reader: BufReader<LocalStream>,
    writer: LocalStream,
    next_id: u64,
    deadline: Option<Instant>,
    line: String,
    /// Eventos que llegaron mientras se esperaba una respuesta.
    backlog: Vec<Event>,
    routine_expected_version: bool,
}

impl Conn {
    fn open() -> Res<Self> {
        Self::open_until(None)
    }

    fn open_until(deadline: Option<Instant>) -> Res<Self> {
        fn connect() -> Res<LocalStream> {
            let path = omabot_proto::paths::socket_path();
            LocalStream::connect(&path).map_err(|e| {
                daemon_connection_error(e.kind(), &program::name(), &program::daemon_name())
            })
        }
        let stream = if let Some(deadline) = deadline {
            // Si el socket tiene llena la cola de conexiones, connect también puede bloquear.
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new()
                .spawn(move || {
                    let _ = tx.send(connect());
                })
                .map_err(|e| format!("no se pudo abrir la conexión: {e}"))?;
            rx.recv_timeout(remaining(deadline)?)
                .map_err(|e| format!("abriendo la conexión: {e}"))??
        } else {
            connect()?
        };
        let mut c = Self::from_stream(stream)?;
        c.deadline = deadline;
        c.hello()?;
        Ok(c)
    }

    fn hello(&mut self) -> Res<()> {
        let hello = self.request(Request::Hello {
            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
            client: "omabot-cli".into(),
            client_version: Some(env!("CARGO_PKG_VERSION").into()),
        })?;
        self.routine_expected_version = match hello {
            Reply::Hello { capabilities, .. } => capabilities
                .iter()
                .any(|cap| cap == omabot_proto::version::CAP_ROUTINE_EXPECTED_VERSION),
            _ => false,
        };
        Ok(())
    }

    fn from_stream(stream: LocalStream) -> Res<Self> {
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            next_id: 0,
            deadline: None,
            line: String::new(),
            backlog: Vec::new(),
            routine_expected_version: false,
        })
    }

    fn read(&mut self) -> Res<ServerMessage> {
        if let Some(deadline) = self.deadline {
            // Un plazo absoluto, incluso si una línea llega en muchos trozos.
            let mut line = Vec::new();
            loop {
                self.reader
                    .get_ref()
                    .set_read_timeout(Some(remaining(deadline)?))
                    .map_err(|e| format!("configurando el plazo de lectura: {e}"))?;
                let buf = self.reader.fill_buf().map_err(|e| match e.kind() {
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                        "omabotd no contesta".to_owned()
                    }
                    _ => format!("leyendo del daemon: {e}"),
                })?;
                if buf.is_empty() {
                    return Err("el daemon cerró la conexión".into());
                }
                let end = buf.iter().position(|&b| b == b'\n');
                let n = end.map_or(buf.len(), |i| i + 1);
                line.extend_from_slice(&buf[..n]);
                self.reader.consume(n);
                if end.is_some() {
                    return serde_json::from_slice(&line)
                        .map_err(|e| format!("respuesta ilegible: {e}"));
                }
            }
        }
        self.line.clear();
        let n = self
            .reader
            .read_line(&mut self.line)
            .map_err(|e| format!("leyendo del daemon: {e}"))?;
        if n == 0 {
            return Err("el daemon cerró la conexión".into());
        }
        serde_json::from_str(&self.line).map_err(|e| format!("respuesta ilegible: {e}"))
    }

    /// Envía una petición y espera su respuesta. Los errores del daemon se devuelven como `Err`.
    fn request(&mut self, req: Request) -> Res<Reply> {
        self.request_with_reader(req, Self::read)
    }

    fn request_with_reader(
        &mut self,
        req: Request,
        mut read: impl FnMut(&mut Self) -> Res<ServerMessage>,
    ) -> Res<Reply> {
        self.next_id += 1;
        let id = self.next_id;
        let line = to_line(&ClientMessage { id, req });
        let mut rest = line.as_bytes();
        if let Some(deadline) = self.deadline {
            while !rest.is_empty() {
                self.writer
                    .set_write_timeout(Some(remaining(deadline)?))
                    .map_err(|e| format!("configurando el plazo de escritura: {e}"))?;
                let n = self
                    .writer
                    .write(rest)
                    .map_err(|e| format!("escribiendo al daemon: {e}"))?;
                if n == 0 {
                    return Err("el daemon cerró la conexión".into());
                }
                rest = &rest[n..];
            }
        } else {
            self.writer
                .write_all(rest)
                .map_err(|e| format!("escribiendo al daemon: {e}"))?;
        }
        loop {
            match read(self)? {
                ServerMessage::Reply {
                    reply: Reply::Error { code, message, .. },
                    ..
                } => return Err(format!("{message} ({code:?})")),
                ServerMessage::Reply { id: rid, reply } if rid == id => return Ok(reply),
                ServerMessage::Reply { .. } => {}
                ServerMessage::Event {
                    event: Event::Unknown,
                    ..
                } => {}
                ServerMessage::Event { event, .. } => self.backlog.push(event),
            }
        }
    }

    /// Siguiente evento: primero los atrasados, luego del socket.
    fn next_event(&mut self) -> Res<Event> {
        if !self.backlog.is_empty() {
            return Ok(self.backlog.remove(0));
        }
        loop {
            if let ServerMessage::Event { event, .. } = self.read()?
                && !matches!(event, Event::Unknown)
            {
                return Ok(event);
            }
        }
    }

    fn bot_names(&mut self) -> Res<HashMap<BotId, String>> {
        match self.request(Request::ListBots)? {
            Reply::Bots { bots } => Ok(bots.into_iter().map(|b| (b.id, b.name)).collect()),
            other => Err(unexpected(&other)),
        }
    }
}

/// `omabot` y `omabotd` son cómo escribir esas órdenes ([`program::name`], [`program::daemon_name`]).
fn daemon_connection_error(kind: std::io::ErrorKind, omabot: &str, omabotd: &str) -> String {
    let (cause, recovery) = match kind {
        std::io::ErrorKind::PermissionDenied => (
            "no tienes permiso para acceder al socket de omabotd",
            "Inicia omaBOT con tu misma cuenta; no uses `sudo`. Revisa los permisos de datos y vuelve a intentarlo.".to_owned(),
        ),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => (
            "omabotd no responde (puede estar parado o el servicio no estar instalado)",
            format!("Prueba `{omabot} service install` y `{omabot} service enable --ahora`; si aún no has instalado el servicio, también puedes ejecutar `{omabotd}`."),
        ),
        _ => (
            "no se pudo conectar con omabotd",
            format!("Comprueba `{omabot} service status`; para ver el diagnóstico ejecuta `{omabot} doctor`."),
        ),
    };
    format!("{cause}.\n  {recovery}")
}

fn remaining(deadline: Instant) -> Res<Duration> {
    let time = deadline.saturating_duration_since(Instant::now());
    if time.is_zero() {
        Err("plazo agotado".into())
    } else {
        Ok(time)
    }
}

fn unexpected(r: &Reply) -> String {
    format!("respuesta inesperada del daemon: {r:?}")
}

// ──────────────────────────── Órdenes ────────────────────────────

fn cmd_status() -> Res<()> {
    let mut c = Conn::open()?;
    match c.request(Request::Status)? {
        Reply::Status {
            daemon_version,
            protocol_version,
            uptime_ms,
            bots,
            channels,
            default_engine,
            keep_awake,
            scheduler_paused_since_ms,
            ..
        } => {
            println!(
                "omabotd {daemon_version} · protocolo v{protocol_version} · activo {} · {bots} bots · {channels} canales · motor por defecto: {default_engine}",
                human_duration(uptime_ms)
            );
            if daemon_version != env!("CARGO_PKG_VERSION") {
                eprintln!(
                    "La CLI es {} y el servicio es {daemon_version}. Tras terminar los turnos, reinicia el servicio de tu usuario para cargar la versión instalada.",
                    env!("CARGO_PKG_VERSION")
                );
            }
            if let Some(k) = keep_awake {
                println!("{}", k.line());
            }
            if let Some(since) = scheduler_paused_since_ms {
                println!(
                    "Rutinas y rondas en pausa desde hace {} («parar todo»): omabot reanudar",
                    human_duration(omabot_proto::now_ms().saturating_sub(since).max(0) as u64)
                );
            }
        }
        other => return Err(unexpected(&other)),
    }
    // Procesos que siguen vivos de los bots (#389); un daemon anterior no lo conoce.
    if let Ok(Reply::Processes { processes }) = c.request(Request::ListProcesses)
        && !processes.is_empty()
    {
        let loose = processes.iter().filter(|p| !p.active).count();
        println!(
            "Procesos de los bots: {} ({loose} sueltos): omabot procesos",
            processes.len()
        );
    }
    // Un daemon anterior no conoce `list_clients`: entonces no se muestran.
    if let Ok(Reply::Clients { clients }) = c.request(Request::ListClients) {
        print!("{}", clients_text(&clients, omabot_proto::now_ms()));
    }
    Ok(())
}

/// Líneas de `omabot status` con los clientes conectados (incluida esta orden).
fn clients_text(clients: &[omabot_proto::ClientInfo], now_ms: i64) -> String {
    let mut out = format!("{} clientes conectados:\n", clients.len());
    for c in clients {
        let name = if c.client.is_empty() {
            "(sin presentarse)"
        } else {
            &c.client
        };
        let version = c
            .client_version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default();
        let pid = c.pid.map(|p| format!(" · pid {p}")).unwrap_or_default();
        let age = (now_ms - c.connected_at_ms).max(0) as u64;
        out.push_str(&format!(
            "  #{} {name}{version}{pid} · hace {}\n",
            c.conn_id,
            human_duration(age)
        ));
    }
    out
}

fn cmd_bots() -> Res<()> {
    let mut c = Conn::open()?;
    let bots: Vec<Bot> = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let w = bots
        .iter()
        .map(|b| b.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = std::io::stdout().lock();
    for b in bots {
        let _ = writeln!(
            out,
            "{:<w$}  {:<11}  {:<8}  {}",
            b.name,
            label(&b),
            b.engine,
            b.id
        );
    }
    Ok(())
}

/// Etiqueta corta de un bot: `principal` o la plantilla de la que salió.
fn label(b: &Bot) -> &str {
    if b.is_front {
        "principal"
    } else {
        b.template.as_deref().unwrap_or("-")
    }
}

fn cmd_tasks(args: &[String]) -> Res<()> {
    let mut state = None;
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "-s" | "--state" => {
                let v = it.next().ok_or("falta el estado tras --state")?;
                state =
                    Some(TaskState::parse(v).ok_or_else(|| format!("estado desconocido: {v}"))?);
            }
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let tasks = match c.request(Request::ListTasks {
        state,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for t in &tasks {
            let _ = out.write_all(to_line(t).as_bytes());
        }
        return Ok(());
    }
    if tasks.is_empty() {
        let _ = writeln!(out, "No hay tareas.");
        return Ok(());
    }
    let names = c.bot_names()?;
    for t in &tasks {
        let _ = writeln!(out, "{}", task_line(t, &names));
    }
    Ok(())
}

fn cmd_worktrees(args: &[String]) -> Res<()> {
    if args.first().map(String::as_str) == Some("prune") {
        return cmd_worktrees_prune(&args[1..]);
    }
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let list = match c.request(Request::ListWorktrees)? {
        Reply::Worktrees { worktrees } => worktrees,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for w in &list {
            let _ = out.write_all(to_line(w).as_bytes());
        }
        return Ok(());
    }
    let _ = write!(out, "{}", worktrees_text(&list, omabot_proto::now_ms()));
    Ok(())
}

/// Tabla de `omabot worktrees`.
fn worktrees_text(list: &[omabot_proto::WorktreeInfo], now_ms: i64) -> String {
    if list.is_empty() {
        return "No hay worktrees de tareas.\n".to_owned();
    }
    let mut out = String::new();
    let mut total = 0;
    for w in list {
        total += w.size_bytes;
        let task = w
            .task_id
            .map(|id| short_id(&id))
            .unwrap_or_else(|| "--------".into());
        let state = w.task_state.map(|s| s.label()).unwrap_or("sin tarea");
        let mut notes = Vec::new();
        if w.dirty > 0 {
            notes.push(format!("{} sin confirmar", w.dirty));
        }
        if w.unpushed > 0 {
            notes.push(format!("{} sin empujar", w.unpushed));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" · {}", notes.join(" · "))
        };
        let age = (now_ms - w.last_activity_ms).max(0) as u64;
        out.push_str(&format!(
            "{task}  {state:<15}  {:>9}  hace {:<8}  {}{notes}\n",
            human_size(w.size_bytes),
            human_duration(age),
            w.branch.as_deref().unwrap_or("(sin rama)"),
        ));
        if let Some(t) = &w.title {
            out.push_str(&format!("          {t}\n"));
        }
        out.push_str(&format!(
            "          limpieza: {} ({})\n",
            w.prune.as_str(),
            w.prune_reason
        ));
    }
    out.push_str(&format!(
        "{} worktrees, {} en total\n",
        list.len(),
        human_size(total)
    ));
    out
}

fn cmd_worktrees_prune(args: &[String]) -> Res<()> {
    let mut dry_run = true;
    let mut json = false;
    let mut keep_days = None;
    let mut failed_days = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut days = |flag: &str| -> Res<Option<u32>> {
            let v = it
                .next()
                .ok_or_else(|| format!("falta el número tras {flag}"))?;
            v.parse()
                .map(Some)
                .map_err(|_| format!("{flag} {v}: tiene que ser un número de días"))
        };
        match a.as_str() {
            "--apply" => dry_run = false,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "--keep-days" => keep_days = days("--keep-days")?,
            "--failed-days" => failed_days = days("--failed-days")?,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let (dry_run, actions) = match c.request(Request::PruneWorktrees {
        dry_run,
        keep_days,
        failed_days,
    })? {
        Reply::WorktreesPruned { dry_run, actions } => (dry_run, actions),
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for a in &actions {
            let _ = out.write_all(to_line(a).as_bytes());
        }
        return Ok(());
    }
    let _ = write!(out, "{}", prune_text(dry_run, &actions));
    if actions.iter().any(|a| a.error.is_some()) {
        return Err("algunos worktrees no se pudieron limpiar".into());
    }
    Ok(())
}

/// Resumen de `omabot worktrees prune`.
fn prune_text(dry_run: bool, actions: &[omabot_proto::PruneAction]) -> String {
    use omabot_proto::PruneKind;
    let mut out = String::new();
    let mut freed = 0;
    let mut acted = 0;
    for a in actions.iter().filter(|a| a.action != PruneKind::Keep) {
        let verb = match (a.action, dry_run) {
            (PruneKind::Archive, true) => "archivaría y borraría",
            (PruneKind::Archive, false) => "archivado y borrado",
            (_, true) => "borraría",
            (_, false) => "borrado",
        };
        let what = a.branch.as_deref().unwrap_or(&a.path);
        out.push_str(&format!(
            "{verb}: {what} ({}) — {}\n",
            human_size(a.size_bytes),
            a.reason
        ));
        if let Some(p) = &a.archive_path {
            out.push_str(&format!("  parche: {p}\n"));
        }
        if let Some(e) = &a.error {
            out.push_str(&format!("  ERROR: {e}\n"));
        } else {
            freed += a.size_bytes;
            acted += 1;
        }
    }
    let kept = actions
        .iter()
        .filter(|a| a.action == PruneKind::Keep)
        .count();
    if dry_run {
        out.push_str(&format!(
            "Simulacro: {acted} worktrees se limpiarían ({}); {kept} se conservan. Usa --apply \
             para hacerlo.\n",
            human_size(freed)
        ));
    } else {
        out.push_str(&format!(
            "{acted} worktrees limpiados ({}); {kept} se conservan.\n",
            human_size(freed)
        ));
    }
    out
}

/// Tamaño legible: B, KB, MB, GB (base 1024, un decimal).
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// Una línea por tarea: id corto, estado, título y enlaces (issue, PR, bot).
fn task_line(t: &Task, names: &HashMap<BotId, String>) -> String {
    let mut extra = Vec::new();
    if let Some(repo) = &t.repo {
        extra.push(repo.clone());
    }
    if let Some(n) = t.issue_number {
        extra.push(format!("issue #{n}"));
    }
    if let Some(n) = t.pr_number {
        extra.push(format!("PR #{n}"));
    }
    if let Some(b) = t.assigned_bot_id {
        extra.push(format!(
            "→ {}",
            names.get(&b).cloned().unwrap_or_else(|| b.to_string())
        ));
    }
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!("  ({})", extra.join(" · "))
    };
    format!(
        "{}  {:<15}  {}{extra}",
        short_id(&t.id),
        t.state.label(),
        t.title
    )
}

/// Los 8 últimos caracteres del UUID (la parte aleatoria de un v7).
fn short_id(id: &omabot_proto::TaskId) -> String {
    let s = id.simple().to_string();
    s[s.len() - 8..].to_owned()
}

/// Busca una tarea por id completo o por el id corto que muestra `tasks`.
fn find_task<'a>(tasks: &'a [Task], reference: &str) -> Res<&'a Task> {
    let r = reference.trim().to_ascii_lowercase();
    let matches: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.id.to_string() == r || t.id.simple().to_string().ends_with(&r))
        .collect();
    match matches.as_slice() {
        [t] => Ok(t),
        [] => Err(format!("no hay ninguna tarea «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

fn cmd_dispatches(args: &[String]) -> Res<()> {
    let mut json = false;
    let mut reference = None;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            other if other.starts_with('-') => {
                return Err(format!("argumento desconocido: {other}"));
            }
            other if reference.is_none() => reference = Some(other.to_owned()),
            other => return Err(format!("sobra «{other}»: uso: omabot dispatches TAREA")),
        }
    }
    let reference = reference.ok_or("falta la tarea. Uso: omabot dispatches [--json] TAREA")?;
    let mut c = Conn::open()?;
    let tasks = match c.request(Request::ListTasks {
        state: None,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let task = find_task(&tasks, &reference)?;
    let dispatches = match c.request(Request::ListDispatches { task_id: task.id })? {
        Reply::Dispatches { dispatches } => dispatches,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for d in &dispatches {
            let _ = out.write_all(to_line(d).as_bytes());
        }
        return Ok(());
    }
    let names = c.bot_names()?;
    let _ = writeln!(out, "{}", task_line(task, &names));
    if dispatches.is_empty() {
        let _ = writeln!(out, "Sin intentos todavía.");
        return Ok(());
    }
    for d in &dispatches {
        let _ = writeln!(out, "{}", dispatch_text(d, &names));
    }
    Ok(())
}

/// Un intento legible: número, bot, estado y su informe.
fn dispatch_text(d: &Dispatch, names: &HashMap<BotId, String>) -> String {
    let who = names
        .get(&d.bot_id)
        .cloned()
        .unwrap_or_else(|| d.bot_id.to_string());
    let mut s = format!("  #{}  {:<12} {who}", d.attempt, d.state.label());
    if d.kind == omabot_proto::DispatchKind::Review {
        s.push_str(" · revisión");
    }
    if d.reminded && d.state.is_open() {
        s.push_str(" · recordado");
    }
    if let Some(summary) = &d.summary {
        for line in summary.lines() {
            s.push_str(&format!("\n        {line}"));
        }
    }
    if let Some(next) = &d.next {
        s.push_str(&format!("\n        → {next}"));
    }
    s
}

fn list_questions(c: &mut Conn, all: bool) -> Res<Vec<Question>> {
    match c.request(Request::ListQuestions { all })? {
        Reply::Questions { questions } => Ok(questions),
        other => Err(unexpected(&other)),
    }
}

fn cmd_questions(args: &[String]) -> Res<()> {
    let mut all = false;
    let mut json = false;
    let mut exact = false;
    for a in args {
        match a.as_str() {
            "--all" | "-a" => all = true,
            "--json" => json = true,
            "--orden-exacta" => exact = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let questions = list_questions(&mut c, all)?;
    let mut out = std::io::stdout().lock();
    if json {
        for q in &questions {
            let _ = out.write_all(to_line(q).as_bytes());
        }
        return Ok(());
    }
    if questions.is_empty() {
        let _ = writeln!(out, "No hay preguntas pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    for q in &questions {
        let _ = writeln!(out, "{}", question_text(q, &names, exact));
    }
    Ok(())
}

/// Pregunta legible: id corto, quién pregunta, urgencia, la pregunta y sus opciones.
fn question_text(q: &Question, names: &HashMap<BotId, String>, exact: bool) -> String {
    let who = names
        .get(&q.bot_id)
        .cloned()
        .unwrap_or_else(|| q.bot_id.to_string());
    let urgency = match q.urgency {
        _ if q.approval.is_some()
            && q.state == omabot_proto::QuestionState::Pending
            && omabot_proto::questions::approval_expiring_soon(
                q.expires_at_ms,
                omabot_proto::now_ms(),
            ) =>
        {
            " · ¡urgente!"
        }
        Urgency::High if q.approval.is_some() => " · prioridad alta",
        Urgency::High => " · ¡urgente!",
        Urgency::Low => " · sin prisa",
        Urgency::Normal => "",
    };
    let lead = q
        .explain
        .as_ref()
        .map_or(q.question.as_str(), |e| e.lead().0);
    let mut s = format!("{}  {who}{urgency}: {lead}", short_id(&q.id));
    if let Some(ask) = &q.secret {
        s.push_str(&format!(
            "\n          🔑 dalo con: omabot secretos dar {} (${})",
            short_id(&q.id),
            ask.name
        ));
    }
    if let Some(e) = &q.explain {
        if let Some(caption) = e.lead().1 {
            s.push_str(&format!("\n          {caption}"));
        }
        let effect = e.effect.map_or("No se sabe", |effect| effect.label());
        s.push_str(&format!("\n          {effect} · {}", e.risk_label()));
        if let Some(task) = &e.task_title {
            s.push_str(&format!("\n          Para qué · {task}"));
        }
        if let Some(description) = &e.description
            && description != e.lead().0
        {
            s.push_str(&format!("\n          Según el bot · {description}"));
        }
        for w in &e.warnings {
            s.push_str(&format!("\n          ⚠ {w}"));
        }
        if exact || e.unclassified || e.risk != omabot_proto::ApprovalRisk::Low {
            s.push_str("\n          Ver la orden exacta");
            for line in e.request.lines() {
                s.push_str(&format!("\n          │ {line}"));
            }
            if e.parts.len() > 1 || e.parts.first().is_some_and(|p| *p != e.request) {
                s.push_str("\n          Lo que se ejecuta de verdad");
                for part in &e.parts {
                    s.push_str(&format!("\n          ▸ {part}"));
                }
            }
            if !e.touches.is_empty() {
                s.push_str(&format!("\n          Toca · {}", e.touches.join(", ")));
            }
            if !e.why.is_empty() {
                s.push_str(&format!("\n          Por qué pregunta · {}", e.why));
            }
        } else {
            s.push_str("\n          Ver la orden exacta con omabot questions --orden-exacta");
        }
        if let Some(r) = &e.suggested_rule {
            s.push_str(&format!(
                "\n          regla sugerida: {r} (omabot answer --siempre-regla {} 1)",
                short_id(&q.id)
            ));
        }
    }
    for (i, o) in q.options.iter().enumerate() {
        s.push_str(&format!("\n          {}. {o}", i + 1));
    }
    // Formulario (#380): los campos ya van en el texto; aquí, cómo responderlos.
    if let Some(form) = &q.form
        && q.state == QuestionState::Pending
    {
        let ids: Vec<&str> = form.fields.iter().map(|f| f.id.as_str()).collect();
        s.push_str(&format!(
            "\n          campos: {} (omabot answer {} CAMPO=VALOR… o --por-defecto)",
            ids.join(", "),
            short_id(&q.id)
        ));
    }
    if let Some(a) = &q.answer {
        match q.state {
            QuestionState::Answered => s.push_str(&format!("\n          → {a}")),
            QuestionState::Expired => s.push_str(&format!("\n          → caducada: {a}")),
            QuestionState::Pending => {}
        }
    }
    s
}

/// Busca una pregunta por id completo o por el id corto que muestra `questions`.
fn find_question<'a>(questions: &'a [Question], reference: &str) -> Res<&'a Question> {
    let r = reference.trim().to_ascii_lowercase();
    let matches: Vec<&Question> = questions
        .iter()
        .filter(|q| q.id.to_string() == r || q.id.simple().to_string().ends_with(&r))
        .collect();
    match matches.as_slice() {
        [q] => Ok(q),
        [] => Err(format!("no hay ninguna pregunta pendiente «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

/// Un número dentro de las opciones elige esa opción; cualquier otra cosa va tal cual.
fn resolve_answer(q: &Question, text: &str) -> String {
    match text.trim().parse::<usize>() {
        Ok(n) if n >= 1 && n <= q.options.len() => q.options[n - 1].clone(),
        _ => text.trim().to_owned(),
    }
}

/// Valores de un formulario (#380) escritos como `campo=valor` (en los de varias, `a,b`).
/// `None` si alguna palabra no es así o nombra un campo que no existe: entonces es texto libre.
fn form_values(form: &QuestionForm, words: &[String]) -> Option<FormValues> {
    let mut out = FormValues::new();
    for w in words {
        let (k, v) = w.split_once('=')?;
        let field = form.fields.iter().find(|f| f.id == k.trim())?;
        let vals: Vec<String> = if field.kind == FormFieldKind::Multi {
            v.split(',').map(|x| x.trim().to_owned()).collect()
        } else {
            vec![v.trim().to_owned()]
        };
        out.insert(field.id.clone(), vals);
    }
    (!out.is_empty()).then_some(out)
}

fn cmd_answer(args: &[String]) -> Res<()> {
    let mut grant = None;
    let mut defaults = false;
    let mut args = args;
    while let Some((flag, rest)) = args.split_first() {
        match flag.as_str() {
            // Formulario (#380): lo que no se dé, con sus valores por defecto.
            "--por-defecto" => defaults = true,
            "--sesion" | "--sesión" => grant = Some(GrantRequest::default()),
            "--siempre" => {
                grant = Some(GrantRequest {
                    always: true,
                    ..Default::default()
                })
            }
            // La regla sugerida de la pregunta (#345): se rellena al encontrarla.
            "--siempre-regla" => {
                grant = Some(GrantRequest {
                    always: true,
                    rule: Some(String::new()),
                    ..Default::default()
                })
            }
            _ => break,
        }
        args = rest;
    }
    let (reference, words) = args.split_first().ok_or("uso: omabot answer ID TEXTO…")?;
    let words = match words.iter().position(|w| w == "--") {
        Some(i) => {
            words[..i]
                .iter()
                .try_for_each(|w| free_word(w, "answer ID"))?;
            [&words[..i], &words[i + 1..]].concat()
        }
        None => {
            words.iter().try_for_each(|w| free_word(w, "answer ID"))?;
            words.to_vec()
        }
    };
    let text = words.join(" ");
    if text.trim().is_empty() && !defaults {
        return Err("falta la respuesta. Uso: omabot answer ID TEXTO…".into());
    }
    let mut c = Conn::open()?;
    let questions = list_questions(&mut c, false)?;
    let q = find_question(&questions, reference)?;
    // Formulario (#380): `campo=valor`… o --por-defecto; si no, texto libre.
    if let Some(form) = &q.form {
        let values = form_values(form, &words);
        if values.is_some() || defaults {
            let reply = c.request(Request::AnswerForm {
                id: q.id,
                values: values.unwrap_or_default(),
            })?;
            return match reply {
                Reply::Question { question } => {
                    println!("Respondido:\n{}", question.answer.unwrap_or_default());
                    Ok(())
                }
                other => Err(unexpected(&other)),
            };
        }
    } else if defaults {
        return Err("--por-defecto solo vale en las preguntas con formulario".into());
    }
    let answer = resolve_answer(q, &text);
    // Una petición de secreto (#340) no se responde con texto: el valor quedaría en el
    // historial del shell. Solo se puede rechazar.
    if q.secret.is_some() && !omabot_proto::is_secret_refusal(&answer) {
        return Err(format!(
            "esa pregunta pide un secreto: dalo con `omabot secretos dar {}` (lo lee sin \
             mostrarlo). Con `answer` solo se puede rechazar («No»)",
            short_id(&q.id)
        ));
    }
    if let Some(g) = grant.as_mut()
        && g.rule.is_some()
    {
        g.rule = Some(
            q.explain
                .as_ref()
                .and_then(|e| e.suggested_rule.clone())
                .ok_or("esa pregunta no sugiere ninguna regla: usa --siempre")?,
        );
    }
    let always = grant.as_ref().is_some_and(|g| g.always);
    match c.request(Request::AnswerQuestion {
        id: q.id,
        answer: answer.clone(),
        grant,
    })? {
        Reply::Question { .. } => {
            println!("Respondido: {answer}");
            if always {
                println!("Regla creada: mírala con `omabot permisos BOT`.");
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_delete_bot(args: &[String]) -> Res<()> {
    let usage = "uso: omabot bot borrar BOT [--nuevo-principal BOT] [--si]";
    let mut args = args.iter();
    let reference = args.next().ok_or(usage)?;
    free_word(reference, "bot borrar")?;
    let mut replacement = None;
    let mut yes = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--si" if !yes => yes = true,
            "--nuevo-principal" if replacement.is_none() => {
                let name = args.next().ok_or(usage)?;
                free_word(name, "bot borrar")?;
                replacement = Some(name);
            }
            _ => return Err(usage.into()),
        }
    }

    let mut c = Conn::open()?;
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot = find_bot(&bots, reference)?;
    let new_front = replacement.map(|name| find_bot(&bots, name)).transpose()?;
    match (bot.is_front, new_front) {
        (true, None) => {
            return Err("para retirar al bot principal, indica --nuevo-principal BOT".into());
        }
        (true, Some(other)) if other.id == bot.id => {
            return Err("el nuevo principal tiene que ser otro bot".into());
        }
        (false, Some(_)) => {
            return Err("--nuevo-principal solo se usa al retirar al bot principal".into());
        }
        _ => {}
    }
    if !yes {
        let then = new_front
            .map(|b| format!(" y designar a {} como principal", b.name))
            .unwrap_or_default();
        print!(
            "¿Retirar a {}{then}? Escribe «sí» para confirmar: ",
            bot.name
        );
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if answer.trim().to_lowercase() != "sí" {
            println!("No se ha retirado ningún bot.");
            return Ok(());
        }
    }
    match c.request(Request::DeleteBot {
        id: bot.id,
        new_front: new_front.map(|b| b.id),
    })? {
        Reply::Done => {
            println!("Bot retirado: {}", bot.name);
            if let Some(other) = new_front {
                println!("Nuevo bot principal: {}", other.name);
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// Los nombres explícitos de canal conservan prioridad. «@BOT» fuerza el nombre de bot.
fn resolve_cli_channel(c: &mut Conn, reference: &str) -> Res<String> {
    let name = omabot_proto::normalize_channel_ref(reference);
    if name == DEFAULT_CHANNEL || reference.trim_start().starts_with('#') {
        return Ok(reference.to_owned());
    }
    let channels = match c.request(Request::ListChannels)? {
        Reply::Channels { channels } => channels,
        other => return Err(unexpected(&other)),
    };
    if channels
        .iter()
        .any(|ch| ch.name == name || ch.id.to_string() == name)
    {
        return Ok(reference.to_owned());
    }
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    if let Ok(bot) = find_bot(&bots, reference) {
        return channels
            .iter()
            .find(|ch| ch.bot_id == Some(bot.id))
            .map(|ch| ch.id.to_string())
            .ok_or_else(|| format!("{} no tiene canal directo", bot.name));
    }
    Ok(reference.to_owned())
}

/// Bot por nombre (sin distinguir mayúsculas) o por id.
fn find_bot<'a>(bots: &'a [Bot], reference: &str) -> Res<&'a Bot> {
    let reference = reference.trim().trim_start_matches('@');
    bots.iter()
        .find(|b| b.id.to_string() == reference)
        .or_else(|| {
            bots.iter()
                .find(|b| b.name.to_lowercase() == reference.to_lowercase())
        })
        .ok_or_else(|| {
            if bots.is_empty() {
                "todavía no hay bots en el equipo. Crea el primero con `omabot bots create --name NOMBRE --engine MOTOR`; consulta `omabot doctor` para revisar los motores configurados".to_owned()
            } else {
                format!("no hay ningún bot «{reference}» (mira `omabot bots`)")
            }
        })
}

/// `omabot nueva BOT` (#378): conversación nueva con el bot, en su canal.
fn cmd_new_conversation(args: &[String]) -> Res<()> {
    let reference = args.join(" ");
    if reference.trim().is_empty() {
        return Err("uso: omabot nueva BOT".into());
    }
    let mut c = Conn::open()?;
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot = find_bot(&bots, &reference)?;
    match c.request(Request::NewConversation {
        bot_id: bot.id,
        channel_id: None,
    })? {
        Reply::ConversationReset { .. } => {
            println!(
                "Nueva conversación con {}: el próximo mensaje empieza de cero (conserva su \
                 memoria, sus ficheros y sus rutinas)",
                bot.name
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_cancel(args: &[String]) -> Res<()> {
    let reference = args.join(" ");
    if reference.trim().is_empty() {
        return Err("uso: omabot cancel BOT".into());
    }
    let mut c = Conn::open()?;
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot = find_bot(&bots, &reference)?;
    match c.request(Request::CancelTurn {
        bot_id: Some(bot.id),
        turn_id: None,
    })? {
        Reply::TurnsCancelled { turn_ids } if turn_ids.is_empty() => {
            println!("{} no tenía ningún turno en marcha", bot.name);
            Ok(())
        }
        Reply::TurnsCancelled { turn_ids } => {
            let n = turn_ids.len();
            println!(
                "Parado: {} ({n} turno{} cancelado{})",
                bot.name,
                if n == 1 { "" } else { "s" },
                if n == 1 { "" } else { "s" }
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `omabot parar [BOT|--todo]` (#358).
fn cmd_stop(args: &[String]) -> Res<()> {
    let all = args
        .iter()
        .any(|a| matches!(a.as_str(), "--todo" | "--all" | "todo"));
    let reference = args
        .iter()
        .filter(|a| !matches!(a.as_str(), "--todo" | "--all" | "todo"))
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    if all && !reference.trim().is_empty() {
        return Err("uso: omabot parar BOT, o omabot parar --todo".into());
    }
    let mut c = Conn::open()?;
    let bot = if all {
        None
    } else {
        let bots = match c.request(Request::ListBots)? {
            Reply::Bots { bots } => bots,
            other => return Err(unexpected(&other)),
        };
        // Sin bot, el principal (el que atiende #general).
        Some(if reference.trim().is_empty() {
            bots.into_iter()
                .find(|b| b.is_front)
                .ok_or("no hay bot principal: di a quién parar (omabot parar BOT)")?
        } else {
            find_bot(&bots, &reference)?.clone()
        })
    };
    match c.request(Request::Stop {
        bot_id: bot.as_ref().map(|b| b.id),
        all,
    })? {
        Reply::Stopped { stop } => {
            match &bot {
                Some(b) if stop.bots.is_empty() && !stop.is_empty() => {
                    println!("{} no tenía un turno en marcha.", b.name)
                }
                Some(b) if stop.is_empty() => println!("{} no tenía nada en marcha.", b.name),
                _ => {}
            }
            println!("{}", stop.describe());
            for t in &stop.tasks {
                println!(
                    "  tarea parada {}: omabot retomar {}",
                    short_id(t),
                    short_id(t)
                );
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn resumed_text(was_paused: bool) -> &'static str {
    if was_paused {
        "Rutinas y rondas reanudadas: lo que tocaba durante la pausa no se recupera."
    } else {
        "Las rutinas y las rondas no estaban en pausa."
    }
}

/// `omabot reanudar` (#358).
fn cmd_resume_scheduler(args: &[String]) -> Res<()> {
    if !args.is_empty() {
        return Err("uso: omabot reanudar".into());
    }
    let mut c = Conn::open()?;
    match c.request(Request::ResumeScheduler)? {
        Reply::SchedulerResumed { was_paused } => {
            println!("{}", resumed_text(was_paused));
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `omabot aparte BOT PREGUNTA…` (#362).
fn cmd_aside(args: &[String]) -> Res<()> {
    let (Some(reference), rest) = (args.first(), args.get(1..).unwrap_or_default()) else {
        return Err("uso: omabot aparte BOT PREGUNTA…".into());
    };
    let question = rest.join(" ");
    if question.trim().is_empty() {
        return Err("uso: omabot aparte BOT PREGUNTA…".into());
    }
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, reference)?;
    match c.request(Request::Subscribe { after_seq: None })? {
        Reply::Subscribed { .. } => {}
        other => return Err(unexpected(&other)),
    }
    let id = match c.request(Request::SideQuestion {
        bot_id: bot.id,
        question,
    })? {
        Reply::SideQuestionStarted { id, .. } => id,
        other => return Err(unexpected(&other)),
    };
    loop {
        if let Event::SideAnswer {
            id: got,
            answer,
            error,
            ..
        } = c.next_event()?
            && got == id
        {
            return match (answer, error) {
                (Some(a), _) => {
                    println!("{} (aparte): {a}", bot.name);
                    Ok(())
                }
                (None, e) => Err(format!(
                    "{} no pudo responder: {}",
                    bot.name,
                    e.unwrap_or_else(|| "sin respuesta".into())
                )),
            };
        }
    }
}

/// `omabot retomar TAREA` (#358, #476).
fn cmd_resume(args: &[String]) -> Res<()> {
    let reference = args.join(" ");
    let reference = reference.trim().to_ascii_lowercase();
    if reference.is_empty() {
        return Err("uso: omabot retomar TAREA".into());
    }
    let mut c = Conn::open()?;
    let task_id = if let Ok(id) = reference.parse::<omabot_proto::TaskId>() {
        id
    } else {
        let tasks = match c.request(Request::ListTasks {
            state: None,
            bot_id: None,
        })? {
            Reply::Tasks { tasks } => tasks,
            other => return Err(unexpected(&other)),
        };
        let found: Vec<_> = tasks
            .iter()
            .filter(|t| matches!(t.state, TaskState::Stopped | TaskState::Failed))
            .filter(|t| {
                t.id.to_string().starts_with(&reference)
                    || t.id.simple().to_string().ends_with(&reference)
            })
            .collect();
        match found.as_slice() {
            [t] => t.id,
            [] => {
                return Err(format!(
                    "no hay ninguna tarea parada o fallida «{reference}»"
                ));
            }
            _ => return Err(format!("«{reference}» es ambiguo: usa el id completo")),
        }
    };
    match c.request(Request::ResumeTask { task_id })? {
        Reply::Task { task } => {
            println!("Retomada: «{}» ({})", task.title, task.state.label());
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_front(args: &[String]) -> Res<()> {
    let grant = args.iter().any(|a| a == "--coordination");
    let reference = args
        .iter()
        .filter(|a| *a != "--coordination")
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    if reference.trim().is_empty() {
        return Err("uso: omabot front [--coordination] BOT".into());
    }
    let mut c = Conn::open()?;
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot = find_bot(&bots, &reference)?;
    let was_front = bot.is_front;
    match c.request(Request::SetFront {
        bot_id: bot.id,
        grant_coordination: grant,
    })? {
        Reply::Bot { bot } => {
            if was_front {
                println!("{} ya era el bot principal", bot.name);
            } else {
                println!("{} es ahora el bot principal: atiende #general", bot.name);
            }
            if !bot
                .capabilities
                .iter()
                .any(|c| c == omabot_proto::CAP_COORDINATION)
            {
                println!(
                    "Consejo: no puede coordinar al equipo; dale la capacidad con \
                     `omabot front --coordination {}`",
                    bot.name
                );
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// Sube un fichero por el socket en trozos de [`UPLOAD_CHUNK_SIZE`].
fn upload(c: &mut Conn, path: &str) -> Res<Attachment> {
    use base64::Engine as _;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut upload_id = None;
    let mut offset = 0;
    loop {
        let end = (offset + UPLOAD_CHUNK_SIZE).min(bytes.len());
        let last = end == bytes.len();
        let reply = c.request(Request::UploadAttachment {
            upload_id,
            name: if upload_id.is_none() {
                name.clone()
            } else {
                String::new()
            },
            mime: None,
            size: bytes.len() as u64,
            offset: offset as u64,
            data: base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]),
            last,
        })?;
        match reply {
            Reply::Attachment { attachment } if last => return Ok(attachment),
            Reply::UploadProgress { upload_id: id, .. } if !last => {
                upload_id = Some(id);
                offset = end;
            }
            other => return Err(unexpected(&other)),
        }
    }
}

/// `omabot say`: salió, pero la conexión se perdió antes de saber si el daemon lo aceptó.
const SAY_UNCONFIRMED: u8 = 75;
/// Con `--sin-esperar`, lo que se espera a un daemon que no contesta.
const SAY_NO_WAIT_LIMIT: Duration = Duration::from_secs(5);

fn cmd_say(args: &[String]) -> Res<u8> {
    let mut channel = DEFAULT_CHANNEL.to_owned();
    let mut words = Vec::new();
    let mut files = Vec::new();
    let mut mode = omabot_proto::SendMode::default();
    let mut wait = true;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sin-esperar" | "--no-wait" => wait = false,
            "-m" | "--modo" | "--mode" => {
                let v = it.next().ok_or("falta el modo tras --modo")?;
                mode = omabot_proto::SendMode::parse(v).ok_or_else(|| {
                    format!("modo desconocido: {v} (cola, dirigir o interrumpir)")
                })?;
            }
            "-a" | "--attach" => {
                files.push(it.next().ok_or("falta el fichero tras -a")?.clone());
            }
            "-c" | "--canal" | "--channel" => {
                channel = it
                    .next()
                    .ok_or("falta el nombre del canal tras -c")?
                    .clone();
            }
            "--" => {
                words.extend(it.by_ref().cloned());
            }
            _ => {
                free_word(a, "say")?;
                words.push(a.clone());
            }
        }
    }
    let text = if words.is_empty() && !files.is_empty() {
        String::new()
    } else if words.is_empty() {
        if std::io::stdin().is_terminal() {
            return Err("¿qué le digo? Uso: omabot say TEXTO".into());
        }
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        s
    } else {
        words.join(" ")
    };
    if text.trim().is_empty() && files.is_empty() {
        return Err("mensaje vacío".into());
    }

    let limit = || (!wait).then(|| Instant::now() + SAY_NO_WAIT_LIMIT);
    let prepare = || -> Res<_> {
        let mut c = Conn::open_until(limit())?;
        let channel = resolve_cli_channel(&mut c, &channel)?;
        let mut attachments = Vec::new();
        for f in &files {
            c.deadline = limit();
            attachments.push(upload(&mut c, f)?.id);
        }
        if wait {
            // Suscribirse antes de enviar para no perder el principio de la respuesta.
            c.request(Request::Subscribe { after_seq: None })?;
        }
        Ok((c, channel, attachments))
    };
    // Hasta aquí no ha salido nada: se puede repetir sin miedo a duplicarlo.
    let (mut c, channel, attachments) = prepare().map_err(|e| {
        if wait {
            e
        } else {
            format!("el mensaje no se ha enviado: {e}")
        }
    })?;
    c.deadline = limit();
    let mut lost = false;
    let sent = c.request_with_reader(
        Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel,
            text,
            attachments,
            mode,
            effort: None,
        },
        |c| c.read().inspect_err(|_| lost = true),
    );
    let accepted = match sent {
        // No se reintenta con un `client_id`: el daemon solo los recuerda en memoria, y si la
        // conexión se ha perdido lo normal es que se haya reiniciado.
        Err(e) if lost => {
            eprintln!(
                "omabot: no se sabe si el mensaje ha llegado ({e}). Míralo en omaBOT antes de \
                 repetirlo."
            );
            return Ok(SAY_UNCONFIRMED);
        }
        other => other?,
    };
    let reply_id = match accepted {
        Reply::ContextCompaction { message } => {
            println!(
                "{}",
                message
                    .text
                    .lines()
                    .enumerate()
                    .filter(|(index, _)| *index != 1)
                    .map(|(_, line)| line)
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            return Ok(0);
        }
        Reply::MessageAccepted {
            reply_id,
            delivery: omabot_proto::Delivery::Started,
            ..
        } if wait => reply_id,
        Reply::MessageAccepted {
            delivery: omabot_proto::Delivery::Started,
            ..
        } => {
            println!("Enviado.");
            return Ok(0);
        }
        // Ocupado (#357): la respuesta llegará cuando le toque; no se espera aquí.
        Reply::MessageAccepted {
            delivery: omabot_proto::Delivery::Queued,
            note,
            bot_id,
            reply_id,
            ..
        } => {
            if let Some(note) = note {
                eprintln!("omabot: {note}");
            }
            // Ya está aceptado: no saber la posición no es un error, o quien llama lo repetiría.
            let queue = wait.then(|| {
                c.request(Request::ListQueue {
                    bot_id: Some(bot_id),
                })
            });
            let pos = match queue {
                Some(Ok(Reply::Queue { items })) => items.iter().position(|q| q.id == reply_id),
                _ => None,
            };
            match pos {
                Some(p) => println!(
                    "En cola (posición {}, id {}): el bot está ocupado. Míralo con `omabot cola`",
                    p + 1,
                    short_id(&reply_id)
                ),
                None => println!("En cola: el bot está ocupado. Míralo con `omabot cola`"),
            }
            return Ok(0);
        }
        // Metido en el turno en curso: su respuesta es la de ese turno.
        Reply::MessageAccepted {
            delivery: omabot_proto::Delivery::Steered,
            ..
        } => {
            println!("Mensaje incorporado al turno en curso.");
            return Ok(0);
        }
        Reply::TurnsCancelled { turn_ids } => {
            println!(
                "Parado ({} cancelado{})",
                turn_ids.len(),
                if turn_ids.len() == 1 { "" } else { "s" }
            );
            return Ok(0);
        }
        // Era una frase de parar (#358): no se envía, se para.
        Reply::Stopped { stop } => {
            println!("{}", stop.describe());
            return Ok(0);
        }
        Reply::SchedulerResumed { was_paused } => {
            println!("{}", resumed_text(was_paused));
            return Ok(0);
        }
        other => return Err(unexpected(&other)),
    };

    let mut out = std::io::stdout().lock();
    let mut wrote_any = false;
    loop {
        match c.next_event()? {
            Event::MessageDelta {
                message_id, delta, ..
            } if message_id == reply_id => {
                let _ = out.write_all(delta.as_bytes());
                let _ = out.flush();
                wrote_any = true;
            }
            Event::MessageDone {
                message_id,
                text,
                attachments,
                ..
            } if message_id == reply_id => {
                if !wrote_any {
                    let _ = out.write_all(text.as_bytes());
                }
                let _ = out.write_all(b"\n");
                for a in attachments {
                    let _ = writeln!(out, "[adjunto: {} ({}, {} bytes)]", a.name, a.mime, a.size);
                }
                let _ = out.flush();
                return Ok(0);
            }
            Event::Error {
                message,
                message_id: Some(id),
                ..
            } if id == reply_id => {
                if wrote_any {
                    let _ = out.write_all(b"\n");
                }
                return Err(message);
            }
            Event::TurnCancelled { message_id, .. } if message_id == reply_id => {
                if wrote_any {
                    let _ = out.write_all(b"\n");
                }
                return Err("turno cancelado".into());
            }
            _ => {}
        }
    }
}

fn cmd_watch(args: &[String]) -> Res<()> {
    if args.iter().any(|a| a == "--json") {
        return watch_json::run(args.iter().any(|a| a == "--detalle"));
    }
    let exact = args.iter().any(|a| a == "--orden-exacta");
    let mut c = Conn::open()?;
    let mut names = c.bot_names()?;
    c.request(Request::Subscribe { after_seq: None })?;
    let mut out = std::io::stdout().lock();
    loop {
        let ev = c.next_event()?;
        let name = |id: &BotId| names.get(id).cloned().unwrap_or_else(|| id.to_string());
        let line = match &ev {
            Event::BotStateChanged { bot_id, state } => {
                format!("◆ {} → {}", name(bot_id), state.as_str())
            }
            Event::MessageCreated { message } => match &message.author {
                omabot_proto::Author::Human => format!("» tú: {}", message.text),
                omabot_proto::Author::Bot { bot_id } => {
                    format!("« {}: {}", name(bot_id), message.text)
                }
                omabot_proto::Author::System => format!("· sistema: {}", message.text),
            },
            Event::MessageDone { bot_id, text, .. } => format!("« {}: {text}", name(bot_id)),
            // El parte diario se edita en su sitio (#356): aquí basta con decirlo.
            Event::MessageUpdated { .. } => continue,
            Event::UsageRecorded { usage } => format!(
                "  · {} gastó {} tokens ({})",
                name(&usage.bot_id),
                omabot_proto::fmt_tokens(usage.input_tokens + usage.output_tokens),
                usage
                    .cost_micros
                    .map_or_else(|| "coste —".to_owned(), omabot_proto::fmt_usd)
            ),
            Event::BriefChanged { brief } => format!(
                "▤ parte del {} puesto al día (omabot parte para verlo)",
                brief.day
            ),
            Event::ToolActivity {
                bot_id,
                tool,
                detail,
                ..
            } => format!("  · {} usa {tool} {detail}", name(bot_id)),
            Event::TurnPlan { bot_id, steps, .. } => {
                let mut l = format!("  ☰ plan de {}:", name(bot_id));
                for s in steps {
                    let mark = match s.status {
                        omabot_proto::PlanStepStatus::Completed => "✓",
                        omabot_proto::PlanStepStatus::InProgress => "▸",
                        omabot_proto::PlanStepStatus::Pending => "·",
                    };
                    l.push_str(&format!("\n      {mark} {}", s.text));
                }
                l
            }
            Event::SideAnswer {
                bot_id,
                answer,
                error,
                ..
            } => match (answer, error) {
                (Some(a), _) => format!("  ↪ {} (aparte): {a}", name(bot_id)),
                (None, e) => format!(
                    "  ↪ {} (aparte) no pudo responder: {}",
                    name(bot_id),
                    e.as_deref().unwrap_or("?")
                ),
            },
            Event::BotCreated { bot } => {
                let l = format!("+ nuevo bot: {} ({})", bot.name, label(bot));
                names.insert(bot.id, bot.name.clone());
                l
            }
            Event::BotUpdated { bot } => {
                names.insert(bot.id, bot.name.clone());
                format!("~ bot actualizado: {} ({})", bot.name, label(bot))
            }
            Event::BotDeleted { bot_id } => format!("- bot retirado: {}", name(bot_id)),
            Event::ChannelCreated { .. }
            | Event::ChannelUpdated { .. }
            | Event::WorkInboxUpdated { .. } => continue,
            Event::TaskCreated { task } => format!("+ tarea: {}", task_line(task, &names)),
            Event::TaskUpdated { task } => format!("~ tarea: {}", task_line(task, &names)),
            Event::DispatchUpdated { dispatch } => format!(
                "» intento {} de la tarea {}: {} ({})",
                dispatch.attempt,
                short_id(&dispatch.task_id),
                dispatch.state.label(),
                name(&dispatch.bot_id)
            ),
            Event::QuestionAsked { question } => {
                format!("? pregunta: {}", question_text(question, &names, exact))
            }
            Event::QuestionExplanation {
                question_id,
                summary,
            } => format!(
                "· {} · Explicación de IA, orientativa · {summary}",
                short_id(question_id)
            ),
            Event::QuestionAnswered { question } => format!(
                "✓ respondida {}: {}",
                short_id(&question.id),
                question.answer.as_deref().unwrap_or("")
            ),
            Event::QuestionExpired { question } => format!(
                "⌛ caducada {}: {}",
                short_id(&question.id),
                question.answer.as_deref().unwrap_or("")
            ),
            Event::GrantsChanged { grants } => {
                format!("✓ concesiones de sesión vigentes: {}", grants.len())
            }
            Event::TurnCancelled { bot_id, .. } => {
                format!("■ turno de {} cancelado", name(bot_id))
            }
            Event::QueueChanged { bot_id, items } => {
                format!("⋯ cola de {}: {}", name(bot_id), items.len())
            }
            Event::SchedulerChanged { paused_since_ms } => match paused_since_ms {
                Some(_) => "⏸ rutinas y rondas en pausa (omabot reanudar)".to_owned(),
                None => "▶ rutinas y rondas reanudadas".to_owned(),
            },
            Event::KeepAwakeChanged { keep_awake } => format!("☕ {}", keep_awake.line()),
            Event::Error { message, .. } => format!("! error: {message}"),
            // Los deltas solo se ven con --json; aquí sale el mensaje entero al terminar.
            Event::MessageDelta { .. } => continue,
            // La actividad ya sale con `tool_activity`; la línea de tiempo, con --json.
            Event::TimelineEntry { .. } => continue,
            Event::MemoryChanged { bot_id } => format!("✎ memoria de {} cambiada", name(bot_id)),
            Event::ProfileProposalChanged { proposal } => format!(
                "✎ propuesta de {} para USER.md ({}): {}",
                name(&proposal.bot_id),
                proposal.state.as_str(),
                proposal.text
            ),
            Event::RoutineChanged { .. }
            | Event::DiffNotesChanged { .. }
            | Event::MergeChanged { .. }
            | Event::GatewayChanged { .. } => continue,
            Event::RoutineDeleted { id } => format!("- rutina borrada: {}", short_id(id)),
            Event::RoundChanged { round } => match round.last_outcome {
                Some(o) if o != omabot_proto::RoundOutcome::Running => {
                    format!("◎ ronda de {}: {}", name(&round.bot_id), o.label())
                }
                _ => continue,
            },
            Event::BotSecretsChanged { bot_id } => {
                format!("🔑 secretos de {} cambiados", name(bot_id))
            }
            Event::MemoryTidyChanged { tidy } => match tidy.last_outcome {
                Some(o) if o != omabot_proto::MemoryTidyOutcome::Running => {
                    format!(
                        "✎ ordenado de la memoria de {}: {}",
                        name(&tidy.bot_id),
                        o.label()
                    )
                }
                _ => continue,
            },
            Event::SkillsChanged { bot_id } => match bot_id {
                Some(b) => format!("✦ skills activas de {} cambiadas", name(b)),
                None => "✦ biblioteca de skills cambiada".to_owned(),
            },
            Event::DraftChanged { draft } => format!(
                "✉ borrador de {} ({} en {}): {}",
                name(&draft.bot_id),
                draft.kind.label(),
                draft.target,
                draft.state.as_str()
            ),
            Event::SuggestionChanged { suggestion } => format!(
                "✦ sugerencia de {} ({}, {}): {}",
                name(&suggestion.bot_id),
                suggestion.kind.label(),
                suggestion.state.as_str(),
                suggestion.title
            ),
            Event::RoutineRun { run } if run.status.is_finished() => format!(
                "⏲ rutina {} de {}: {} ({})",
                short_id(&run.routine_id),
                name(&run.bot_id),
                run.status.label(),
                run.reason.as_str()
            ),
            Event::RoutineRun { run } => {
                if run.turn_id.is_some() {
                    continue;
                }
                format!(
                    "⏲ rutina {} de {} disparada ({})",
                    short_id(&run.routine_id),
                    name(&run.bot_id),
                    run.reason.as_str()
                )
            }
            Event::RoutineProposalChanged { proposal } => format!(
                "✎ {} propone la rutina «{}» ({})",
                name(&proposal.proposed_by),
                proposal.spec.name,
                proposal.state.as_str()
            ),
            Event::BotProposalChanged { proposal } => format!(
                "✎ propuesta de {} para la configuración de {} ({}){}",
                if proposal.from_phrase() {
                    "tu frase".into()
                } else {
                    name(&proposal.proposed_by)
                },
                name(&proposal.bot_id),
                proposal.state.as_str(),
                if proposal.sensitive() {
                    " · ¡cambio sensible de capacidades o permisos!"
                } else {
                    ""
                }
            ),
            Event::PermissionRulesChanged { bot_id, rules } => format!(
                "⚖ reglas de permisos de {}: {}",
                name(bot_id),
                if rules.is_empty() {
                    "ninguna".to_owned()
                } else {
                    rules
                        .iter()
                        .map(PermissionRule::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
            Event::AttentionChanged { count, unread } => format!(
                "◆ bandeja: {count} te {} · {unread} sin leer",
                if *count == 1 { "necesita" } else { "necesitan" }
            ),
            Event::ReactionsChanged { reactions, .. } => {
                let list: Vec<&str> = reactions.iter().map(|r| r.emoji.as_str()).collect();
                if list.is_empty() {
                    "· reacciones quitadas".to_owned()
                } else {
                    format!("· reacciones: {}", list.join(" "))
                }
            }
            Event::Unknown => continue,
        };
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

// ─────────────── Propuestas de configuración y versiones (#201) ───────────────

fn list_bot_proposals(c: &mut Conn, all: bool) -> Res<Vec<BotProposal>> {
    match c.request(Request::ListBotProposals { all, bot_id: None })? {
        Reply::BotProposals { proposals } => Ok(proposals),
        other => Err(unexpected(&other)),
    }
}

/// Los cambios de una propuesta o versión, campo a campo, con su diff sangrado.
fn changes_text(changes: &[ConfigChange]) -> String {
    let mut s = String::new();
    for ch in changes {
        s.push_str(&format!(
            "\n    {}{}",
            ch.field.label(),
            if ch.sensitive { "  ¡SENSIBLE!" } else { "" }
        ));
        for line in &ch.diff {
            s.push_str(&format!("\n      {}", line.render()));
        }
    }
    s
}

fn proposal_text(p: &BotProposal, names: &HashMap<BotId, String>) -> String {
    let name = |id: &BotId| names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let state = match p.state {
        BotProposalState::Pending => String::new(),
        BotProposalState::Accepted => match p.applied_version {
            Some(v) => format!(" · aceptada (versión {v})"),
            None => " · aceptada".into(),
        },
        BotProposalState::Rejected => " · rechazada".into(),
    };
    format!(
        "{}  {} → {}{}{state}\n    Motivo: {}{}",
        short_id(&p.id),
        if p.from_phrase() {
            "tu frase".into()
        } else {
            name(&p.proposed_by)
        },
        name(&p.bot_id),
        if p.sensitive() {
            " · ¡cambio sensible de capacidades o permisos!"
        } else {
            ""
        },
        p.reason,
        changes_text(&p.changes)
    )
}

fn cmd_proposals(args: &[String]) -> Res<()> {
    let mut all = false;
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--all" | "-a" => all = true,
            "--json" => json = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let proposals = list_bot_proposals(&mut c, all)?;
    let mut out = std::io::stdout().lock();
    if json {
        for p in &proposals {
            let _ = out.write_all(to_line(p).as_bytes());
        }
        return Ok(());
    }
    if proposals.is_empty() {
        let _ = writeln!(out, "No hay propuestas de configuración pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    for p in &proposals {
        let _ = writeln!(out, "{}", proposal_text(p, &names));
    }
    Ok(())
}

/// Busca una propuesta por id completo o por el id corto que muestra `proposals`.
fn find_proposal<'a>(proposals: &'a [BotProposal], reference: &str) -> Res<&'a BotProposal> {
    let r = reference.trim().to_ascii_lowercase();
    let matches: Vec<&BotProposal> = proposals
        .iter()
        .filter(|p| p.id.to_string() == r || p.id.simple().to_string().ends_with(&r))
        .collect();
    match matches.as_slice() {
        [p] => Ok(p),
        [] => Err(format!("no hay ninguna propuesta pendiente «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

fn cmd_decide(args: &[String], accept: bool) -> Res<()> {
    let verb = if accept { "accept" } else { "reject" };
    let [reference] = args else {
        return Err(format!("uso: omabot {verb} ID"));
    };
    let mut c = Conn::open()?;
    let proposals = list_bot_proposals(&mut c, false)?;
    let id = find_proposal(&proposals, reference)?.id;
    let req = if accept {
        Request::AcceptBotProposal { id }
    } else {
        Request::RejectBotProposal { id }
    };
    match c.request(req)? {
        Reply::BotProposalAccepted { proposal, bot } => {
            println!(
                "Aceptada: {} queda en la versión {}",
                bot.name,
                proposal.applied_version.unwrap_or_default()
            );
            Ok(())
        }
        Reply::BotProposal { .. } => {
            println!("Rechazada: la configuración no cambia");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn version_text(v: &BotVersion) -> String {
    let source = match v.source {
        BotVersionSource::Initial => "inicial".to_owned(),
        BotVersionSource::Manual => "cambio a mano".to_owned(),
        BotVersionSource::Proposal => match v.proposal_id {
            Some(id) => format!("propuesta {} aceptada", short_id(&id)),
            None => "propuesta aceptada".to_owned(),
        },
        BotVersionSource::Revert => match v.reverted_to {
            Some(n) => format!("vuelta a la versión {n}"),
            None => "vuelta atrás".to_owned(),
        },
        BotVersionSource::Approval => "regla de «siempre»".to_owned(),
    };
    format!("v{}  {source}{}", v.version, changes_text(&v.changes))
}

fn bot_by_ref(c: &mut Conn, reference: &str) -> Res<Bot> {
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    find_bot(&bots, reference).cloned()
}

fn cmd_history(args: &[String]) -> Res<()> {
    let mut json = false;
    let mut limit = None;
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "-n" | "--limit" => {
                let n = it.next().ok_or("falta el número tras --limit")?;
                limit = Some(
                    n.parse::<u32>()
                        .map_err(|_| format!("número inválido: {n}"))?,
                );
            }
            other => words.push(other),
        }
    }
    let reference = words.join(" ");
    if reference.trim().is_empty() {
        return Err("uso: omabot history [--limit N] [--json] BOT".into());
    }
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &reference)?;
    let versions = match c.request(Request::ListBotVersions {
        bot_id: bot.id,
        limit,
    })? {
        Reply::BotVersions { versions, .. } => versions,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    for v in &versions {
        let line = if json {
            to_line(v)
        } else {
            format!("{}\n", version_text(v))
        };
        let _ = out.write_all(line.as_bytes());
    }
    Ok(())
}

fn cmd_revert(args: &[String]) -> Res<()> {
    let Some((version, words)) = args.split_last().filter(|(_, w)| !w.is_empty()) else {
        return Err("uso: omabot revert BOT VERSIÓN".into());
    };
    let version: u32 = version
        .trim_start_matches('v')
        .parse()
        .map_err(|_| format!("versión inválida: {version}"))?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &words.join(" "))?;
    match c.request(Request::RevertBot {
        bot_id: bot.id,
        version,
    })? {
        Reply::BotReverted { bot, version: v } => {
            println!(
                "{} vuelve a la versión {version}: queda como versión {}",
                bot.name, v.version
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn human_duration(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_help_has_concrete_first_use_steps() {
        for step in [
            "Primer uso:",
            "omabot doctor",
            "omabot service status",
            "omabot service install",
            "omabot service enable --ahora",
            "instalada pero inactiva",
            "si no está instalada",
            "omabot bots create --name NOMBRE --engine MOTOR",
            "omabot say Hola",
        ] {
            assert!(USAGE.contains(step), "falta el paso de primer uso: {step}");
        }
    }

    #[test]
    fn help_language_uses_first_nonempty_locale_in_priority_order() {
        assert!(help_is_english(Some("en"), None, None));
        assert!(help_is_english(Some("en-US"), None, None));
        assert!(help_is_english(Some("en.UTF-8"), None, None));
        assert!(!help_is_english(Some("C.UTF-8"), None, None));
        assert!(help_is_english(Some("en_US.UTF-8"), Some("es"), Some("es")));
        assert!(!help_is_english(Some(""), Some("fr"), Some("en")));
        assert!(help_is_english(None, Some("en_GB"), Some("es")));
        assert!(help_is_english(Some(""), None, Some("en")));
        assert!(!help_is_english(None, Some(""), Some("")));
        assert!(!help_is_english(None, None, None));
        assert!(!help_is_english(Some("english"), None, None));
    }

    #[test]
    fn english_and_spanish_help_list_the_same_commands() {
        fn commands(help: &str) -> Vec<&str> {
            let mut commands: Vec<_> = help
                .lines()
                .filter_map(|line| {
                    let line = line.trim_start();
                    line.strip_prefix("omabot ")
                        .map(|rest| rest.split_whitespace().next().unwrap())
                })
                .collect();
            commands.sort_unstable();
            commands.dedup();
            commands
        }
        assert_eq!(commands(USAGE), commands(USAGE_EN));
    }

    #[test]
    fn daemon_connection_errors_give_first_use_steps_without_paths() {
        let error = |kind| daemon_connection_error(kind, "omabot", "omabotd");
        let stopped = error(std::io::ErrorKind::ConnectionRefused);
        assert!(stopped.contains("también puedes ejecutar `omabotd`."));
        assert!(stopped.contains("omabot service install"));
        assert!(stopped.contains("omabot service enable --ahora"));
        assert!(!stopped.contains('/'));

        let denied = error(std::io::ErrorKind::PermissionDenied);
        assert!(denied.contains("no uses `sudo`"));
        assert!(denied.contains("permisos"));

        let other = error(std::io::ErrorKind::Other);
        assert!(other.contains("omabot service status"));
        assert!(other.contains("omabot doctor"));
    }

    #[test]
    fn daemon_connection_errors_use_the_full_path_outside_the_path() {
        let error =
            |kind| daemon_connection_error(kind, "'/opt/mi app/omabot'", "'/opt/mi app/omabotd'");
        let stopped = error(std::io::ErrorKind::NotFound);
        assert!(stopped.contains("también puedes ejecutar `'/opt/mi app/omabotd'`."));
        assert!(stopped.contains("`'/opt/mi app/omabot' service install`"));
        assert!(stopped.contains("`'/opt/mi app/omabot' service enable --ahora`"));
        let other = error(std::io::ErrorKind::Other);
        assert!(other.contains("`'/opt/mi app/omabot' service status`"));
        assert!(other.contains("`'/opt/mi app/omabot' doctor`"));
    }

    #[test]
    fn missing_bot_in_empty_team_suggests_creating_the_first_bot() {
        let error = find_bot(&[], "alba").unwrap_err();
        assert!(error.contains("todavía no hay bots"));
        assert!(error.contains("omabot bots create --name NOMBRE --engine MOTOR"));
        assert!(error.contains("omabot doctor"));
    }

    #[test]
    fn unknown_events_do_not_interrupt_requests_or_the_event_stream() {
        let (client, mut server) = LocalStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(server.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let ClientMessage { id, .. } = serde_json::from_str(&request).unwrap();
            let unknown =
                "{\"kind\":\"event\",\"event\":{\"type\":\"futuro\",\"nuevo\":true},\"seq\":9}\n";
            let known = "{\"kind\":\"event\",\"event\":{\"type\":\"attention_changed\",\"count\":2,\"unread\":3},\"seq\":10}\n";
            write!(
                server,
                "{unknown}{}{unknown}{known}",
                to_line(&ServerMessage::Reply {
                    id,
                    reply: Reply::Hello {
                        protocol_version: 1,
                        daemon_version: "prueba".into(),
                        min_supported: None,
                        capabilities: vec![]
                    },
                })
            )
            .unwrap();
        });
        let mut conn = Conn::from_stream(client).unwrap();
        assert!(matches!(
            conn.request(Request::Hello {
                protocol_version: 1,
                client: "prueba".into(),
                client_version: None,
            })
            .unwrap(),
            Reply::Hello { .. }
        ));
        assert!(conn.backlog.is_empty());
        assert!(matches!(
            conn.next_event().unwrap(),
            Event::AttentionChanged {
                count: 2,
                unread: 3
            }
        ));
        peer.join().unwrap();
    }

    #[test]
    fn worktrees_and_prune_text() {
        use omabot_proto::{PruneAction, PruneKind, TaskState, WorktreeInfo};
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(worktrees_text(&[], 0), "No hay worktrees de tareas.\n");
        let w = WorktreeInfo {
            path: "/datos/worktrees/x".into(),
            task_id: Some(omabot_proto::TaskId::nil()),
            task_state: Some(TaskState::Failed),
            title: Some("Arreglar el login".into()),
            bot_id: None,
            branch: Some("bot/x-arreglar".into()),
            size_bytes: 2048,
            dirty: 2,
            unpushed: 1,
            last_activity_ms: 0,
            prune: PruneKind::Keep,
            prune_reason: "tarea fallida: se conserva 14 días y lleva 0".into(),
        };
        let text = worktrees_text(&[w], 3_600_000);
        assert!(text.contains("00000000  fallida"), "{text}");
        assert!(
            text.contains("2.0 KB") && text.contains("bot/x-arreglar"),
            "{text}"
        );
        assert!(text.contains("2 sin confirmar · 1 sin empujar"), "{text}");
        assert!(
            text.contains("Arreglar el login") && text.contains("limpieza: keep"),
            "{text}"
        );
        assert!(text.ends_with("1 worktrees, 2.0 KB en total\n"), "{text}");

        let a = PruneAction {
            path: "/datos/worktrees/x".into(),
            task_id: None,
            branch: Some("bot/x".into()),
            action: PruneKind::Archive,
            reason: "sin tarea hace 20 días".into(),
            size_bytes: 1024,
            archive_path: None,
            branch_kept: false,
            error: None,
        };
        let keep = PruneAction {
            action: PruneKind::Keep,
            ..a.clone()
        };
        let text = prune_text(true, &[a.clone(), keep]);
        assert!(
            text.contains("archivaría y borraría: bot/x (1.0 KB)"),
            "{text}"
        );
        assert!(
            text.contains("Simulacro: 1 worktrees") && text.contains("1 se conservan"),
            "{text}"
        );
        let text = prune_text(
            false,
            &[PruneAction {
                archive_path: Some("/datos/worktree-archive/x-1.patch".into()),
                ..a
            }],
        );
        assert!(
            text.contains("archivado y borrado") && text.contains("parche: /datos"),
            "{text}"
        );
    }

    #[test]
    fn status_lists_connected_clients() {
        let clients = [
            omabot_proto::ClientInfo {
                conn_id: 1,
                client: "omabot-desktop".into(),
                client_version: Some("0.0.1".into()),
                pid: Some(42),
                process_start_ticks: None,
                process_executable: None,
                connected_at_ms: 0,
            },
            omabot_proto::ClientInfo {
                conn_id: 3,
                client: String::new(),
                client_version: None,
                pid: None,
                process_start_ticks: None,
                process_executable: None,
                connected_at_ms: 90_000,
            },
        ];
        assert_eq!(
            clients_text(&clients, 125_000),
            "2 clientes conectados:\n  #1 omabot-desktop 0.0.1 · pid 42 · hace 2m 5s\n  \
             #3 (sin presentarse) · hace 35s\n"
        );
    }

    fn question(options: &[&str]) -> Question {
        Question {
            id: omabot_proto::QuestionId::now_v7(),
            bot_id: BotId::nil(),
            channel_id: None,
            question: "¿Sí?".into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            urgency: Urgency::High,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 0,
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: None,
            approval: None,
            grantable: false,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        }
    }

    #[test]
    fn answers_by_option_number_or_text() {
        let q = question(&["Sí", "No"]);
        assert_eq!(resolve_answer(&q, "2"), "No");
        assert_eq!(resolve_answer(&q, " 3 "), "3");
        assert_eq!(resolve_answer(&q, "Mejor mañana"), "Mejor mañana");
        assert_eq!(resolve_answer(&question(&[]), "1"), "1");
    }

    #[test]
    fn form_fields_are_answered_as_campo_valor() {
        let form = QuestionForm {
            skippable: false,
            prompt: "Viaje".into(),
            fields: vec![
                omabot_proto::FormField {
                    id: "destino".into(),
                    label: "Destino".into(),
                    kind: FormFieldKind::Text,
                    options: vec![],
                    default: vec!["Lugo".into()],
                    optional: false,
                    other: false,
                },
                omabot_proto::FormField {
                    id: "extras".into(),
                    label: "Extras".into(),
                    kind: FormFieldKind::Multi,
                    options: vec!["hotel".into(), "coche".into()],
                    default: vec![],
                    optional: true,
                    other: false,
                },
            ],
            steps: false,
            values: None,
        };
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let v = form_values(&form, &w(&["extras=hotel, coche", "destino=Ourense"])).unwrap();
        assert_eq!(v["extras"], ["hotel", "coche"]);
        assert_eq!(v["destino"], ["Ourense"]);
        // Texto libre: no son campos.
        assert!(form_values(&form, &w(&["solo", "texto"])).is_none());
        assert!(form_values(&form, &w(&["otro=1"])).is_none());
        let mut q = question(&[]);
        q.form = Some(form);
        let text = question_text(&q, &HashMap::new(), false);
        assert!(text.contains("campos: destino, extras"), "{text}");
    }

    #[test]
    fn finds_questions_by_short_or_full_id() {
        let qs = vec![question(&[]), question(&["a"])];
        let short = short_id(&qs[1].id);
        assert_eq!(find_question(&qs, &short).unwrap().id, qs[1].id);
        assert_eq!(
            find_question(&qs, &qs[0].id.to_string()).unwrap().id,
            qs[0].id
        );
        assert!(find_question(&qs, "zzzz").is_err());
        let text = question_text(&qs[1], &HashMap::new(), false);
        assert!(
            text.contains("¡urgente!") && text.contains("1. a"),
            "{text}"
        );
    }

    #[test]
    fn finds_bots_by_name_or_id() {
        let bot = |name: &str| Bot {
            id: BotId::now_v7(),
            name: name.into(),
            template: None,
            is_front: false,
            engine: "fake".into(),
            mascot_seed: 0,
            created_at_ms: 0,
            model: None,
            soul: None,
            instructions: None,
            workdir: None,
            mascot: None,
            capabilities: vec![],
            channel_id: None,
            effort: None,
            personal_config: false,
        };
        let bots = vec![bot("Coordi"), bot("Pixel Dev")];
        assert_eq!(find_bot(&bots, "pixel dev").unwrap().id, bots[1].id);
        assert_eq!(find_bot(&bots, "@Coordi").unwrap().id, bots[0].id);
        assert_eq!(
            find_bot(&bots, &bots[1].id.to_string()).unwrap().id,
            bots[1].id
        );
        assert!(find_bot(&bots, "nadie").is_err());
    }

    #[test]
    fn help_for_every_command() {
        for cmd in [
            "status",
            "bots",
            "say",
            "watch",
            "tasks",
            "dispatches",
            "questions",
            "answer",
            "cancel",
            "parar",
            "reanudar",
            "retomar",
            "aparte",
            "nueva",
            "front",
            "proposals",
            "accept",
            "reject",
            "history",
            "revert",
            "rutinas",
            "ronda",
            "sugerencias",
            "borradores",
            "memoria",
            "skills",
            "secretos",
            "pasarela",
            "notas",
            "merge",
            "worktrees",
            "disco",
            "procesos",
            "permisos",
        ] {
            let help = command_help(cmd).unwrap_or_else(|| panic!("sin ayuda para {cmd}"));
            assert!(help.contains(&format!("omabot {cmd}")), "{help}");
        }
        let say = command_help("say").unwrap();
        assert!(say.contains("lee de stdin"), "{say}");
        assert!(!say.contains("omabot watch"), "{say}");
        assert!(command_help("nada").is_none());
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_help(&a(&["-c", "x", "--help"])));
        assert!(wants_help(&a(&["-h"])));
        assert!(!wants_help(&a(&["--", "--help"])));
        assert!(free_word("-texto", "say").is_err());
        assert!(free_word("-", "say").is_ok());
        assert!(free_word("hola", "say").is_ok());
    }

    #[test]
    fn proposals_and_versions_render_their_diff() {
        use omabot_proto::{BotConfig, CAP_DEV, diff_configs};
        let (coordi, pixel) = (BotId::now_v7(), BotId::now_v7());
        let names = HashMap::from([(coordi, "Coordi".to_owned()), (pixel, "Pixel".to_owned())]);
        let after = BotConfig {
            instructions: "Prueba antes.".into(),
            capabilities: vec![CAP_DEV.into()],
            ..BotConfig::default()
        };
        let p = BotProposal {
            id: BotId::now_v7(),
            bot_id: pixel,
            proposed_by: coordi,
            reason: "Va a programar.".into(),
            state: BotProposalState::Pending,
            base_version: Some(1),
            applied_version: None,
            created_at_ms: 1,
            decided_at_ms: None,
            changes: diff_configs(&BotConfig::default(), &after),
        };
        let text = proposal_text(&p, &names);
        assert!(text.contains("Coordi → Pixel · ¡cambio sensible"), "{text}");
        assert!(
            text.contains("+ Prueba antes.") && text.contains("+ dev"),
            "{text}"
        );
        assert!(text.contains("Capacidades  ¡SENSIBLE!"), "{text}");
        let mut vault = p.clone();
        vault.changes = diff_configs(
            &BotConfig::default(),
            &BotConfig {
                capabilities: vec![omabot_proto::CAP_VAULT.into()],
                ..BotConfig::default()
            },
        );
        let text = proposal_text(&vault, &names);
        assert!(
            text.contains("+ vault") && text.contains("cambio sensible"),
            "{text}"
        );
        assert!(!text.contains("dev o coordination"), "{text}");
        let list = [p.clone()];
        assert_eq!(find_proposal(&list, &short_id(&p.id)).unwrap().id, p.id);
        assert!(find_proposal(&list, "zzzz").is_err());
        let v = BotVersion {
            bot_id: pixel,
            version: 3,
            source: BotVersionSource::Revert,
            proposal_id: None,
            reverted_to: Some(1),
            created_at_ms: 1,
            changes: p.changes.clone(),
        };
        let text = version_text(&v);
        assert!(text.starts_with("v3  vuelta a la versión 1"), "{text}");
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(999), "0s");
        assert_eq!(human_duration(61_000), "1m 1s");
        assert_eq!(human_duration(3_723_000), "1h 2m");
    }

    #[test]
    fn approval_question_hides_low_risk_detail_and_labels_late_text() {
        let mut q = question(&["Permitir", "Denegar"]);
        q.explain = Some(omabot_proto::ApprovalExplain {
            summary: "Muestra el contenido de un fichero.".into(),
            request: "cat notas.txt".into(),
            effect: Some(omabot_proto::ApprovalEffect::Read),
            ..Default::default()
        });
        let names = HashMap::new();
        let short = question_text(&q, &names, false);
        assert!(short.contains("Solo lee · Riesgo bajo") && !short.contains("cat notas.txt"));
        assert!(question_text(&q, &names, true).contains("cat notas.txt"));
        let e = q.explain.as_mut().unwrap();
        e.unclassified = true;
        e.risk = omabot_proto::ApprovalRisk::Medium;
        e.effect = Some(omabot_proto::ApprovalEffect::Unknown);
        e.ai_summary = Some("Parece consultar un fichero.".into());
        let open = question_text(&q, &names, false);
        assert!(open.contains("Explicación de IA, orientativa"));
        assert!(open.contains("No se sabe · Sin clasificar"));
        assert!(open.contains("cat notas.txt"));
    }
}
