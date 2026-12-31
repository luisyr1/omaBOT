# App de escritorio (`apps/desktop`)

Primera UI de omaBOT: hablas con tu bot principal (Coordi, si no le pones otro nombre), creas y editas agentes, hablas con cada
uno en su chat directo, configuras motores y complementos, y las mascotas reaccionan en directo a
lo que hace cada bot. Es **Tauri 2 + Svelte 5 + Vite + TypeScript**,
sin kit de UI ni dependencias pesadas (el JS de producción pesa ~30 KB comprimido).

La app no tiene lógica propia: todo vive en `omabotd`. La app es un cliente más del socket,
igual que `omabot` (la CLI).

## Probar la revisión de Markdown

Prueba reproducible con el motor falso: desde la raíz del proyecto arranca el daemon de desarrollo
con `OMABOT_ENGINE=fake scripts/dev.sh start`; abre la app de escritorio y entra en el chat de un
canal con una página. En **Páginas del canal**, abre esa página o pulsa **Crear borrador Markdown**.
En el editor, añade una línea, usa Inicio y Mayús+Fin para seleccionar texto, pulsa Tab hasta la
nota, escríbela y activa **Comentar selección** con Intro. Comprueba que se ven la cita y la nota,
y que editar/comentar no añadió mensajes al chat. Recarga la vista: el texto y los comentarios se
recuperan del almacenamiento local del mismo perfil, canal, documento y revisión. Pulsa Tab hasta **Enviar cambios al chat** y
actívalo una vez: el chat del canal de origen debe mostrar un único JSON `omabot.document-review`
versión 2 con `document_id`, `base_text`, `edited_text`, `unified_diff` y `comments`. La versión 2
identifica el JSON plano con la instrucción de respuesta; el extractor también reconoce respuestas
JSON cercadas de la versión 1.

Cuando termine la respuesta eco de `fake`, pulsa **Traer la respuesta del bot a esta revisión**.
El texto editado aparece como propuesta separada; al ser un eco no tiene cambios pendientes.
Para probar la revisión por cambios, pega una versión Markdown completa con dos líneas modificadas
en **Revisar propuesta**. Comprueba que cada cambio muestra su texto anterior y el texto propuesto;
acepta uno con su botón **Aceptar**, rechaza otro con **Rechazar** y verifica que solo se incorpora
el aceptado al borrador. **Aceptar todos los pendientes** y **Rechazar todos los pendientes**
permiten decidir el resto de una vez. Estas decisiones solo cambian el borrador local: el chat y la
página publicada siguen iguales.

Para ver un conflicto, carga una propuesta, edita en el borrador una zona que coincida con uno de
sus cambios y comprueba que ese cambio aparece **En conflicto**, explica por qué no se aplica y no
se puede aceptar; sí se puede rechazar. Para probar el historial, guarda una versión, acepta o
rechaza un cambio y pulsa **Volver a esta versión**: se restaura el borrador, la propuesta y sus
comentarios. El historial conserva tanto el estado anterior como una entrada nueva para la
restauración, que también se puede volver a seleccionar.

Si una edición cambia el texto de una cita comentada, el comentario queda marcado como
desfasado y no se mueve por su cuenta. Selecciona un fragmento vigente en el campo Markdown
y pulsa **Reanclar a la selección del borrador** junto a ese comentario: la cita visible se
actualiza y deja de estar desfasada. Una selección vacía no cambia el comentario.

En escritorio y web se puede hacer el recorrido entero con teclado: Tab y Mayús+Tab recorren
campos y botones, Inicio/Mayús+Fin selecciona texto para comentar, y Intro o Espacio activa el
control enfocado. En cada superficie, verifica que una edición directa que solape un cambio
propuesto lo deja en conflicto, que aceptar o rechazar actualiza el borrador y que el historial
permite volver atrás. Para web, deja el daemon falso en marcha y abre el cliente con
`cd apps/desktop && npm run dev`; usa el mismo canal y repite los pasos.

La pantalla **Revisar «título de la página»** contiene el campo Markdown, la nota sobre la selección,
**Comentar selección** y las acciones de revisión. A 480 px se espera que estos controles se apilen
sin desplazamiento horizontal y sigan accesibles con Tab, Mayús+Tab e Intro. La prueba de navegador
`cd apps/desktop && node tests/document-draft.browser.ts` usa el fixture `document-draft.html` con
contenido ficticio y verifica comentario por teclado a 480 px, recuperación tras recargar, envío único
al canal de origen y ausencia de desbordamiento. No valida `SpreadsheetDraft` ni usa datos personales.
Si se adjunta una captura manual al PR de Markdown, usa ese mismo fixture o contenido ficticio y
comprueba antes que no muestra rutas, nombres ni mensajes reales.

La pantalla usa `textarea`, `input` y botones nativos con etiquetas asociadas. El recorrido se
puede hacer con Tab, Mayús+Tab, flechas de selección y Intro/Espacio; no abre rutas del equipo ni
permite redirigir el mensaje a otro canal.

## Revisión local de hojas de cálculo

En **Páginas del canal**, abre una página cuyo Markdown tenga un bloque `csv` o `tsv` con una
tabla, por ejemplo `Concepto,Coste,Total\nServicio,10,=B2*2`, y pulsa **Revisar hoja**. La pantalla
esperada es una tabla con campos editables, controles para anclar una nota a `C2` o a un rango como
`A1:B2`, y los botones **Descargar XLSX** y **Enviar cambios al chat**. Cambiar una celda y añadir
comentarios no envía mensajes ni modifica la página. **Enviar cambios al chat** manda una sola
revisión al canal abierto; no hay selector de destino ni envío a servicios externos.

El editor consume y devuelve los datos tabulares CSV/TSV del bloque de la página, en línea con el
flujo de libros CSV/XLSX de #924. Descarga una copia nueva: nunca sobrescribe el origen. Como el
formato CSV/TSV no distingue una fórmula de texto que empieza por `=`, **Guardar fórmulas** viene marcada
solo si todas las fórmulas de la hoja son cálculos normales: operaciones, referencias a celdas de esa
misma hoja y SUM, AVERAGE, MIN, MAX, COUNT, COUNTA, ROUND, ABS, IF, IFERROR, AND, OR, NOT, SUMIF,
COUNTIF o PRODUCT. Si alguna no lo es (por ejemplo HYPERLINK, WEBSERVICE, referencias a otra hoja o a
otro fichero, `|`, una función fuera de esa lista o una fórmula mal escrita, con paréntesis u operadores
sin cerrar o sin operando), viene desmarcada y el recuento visible indica
cuál y por qué. Los argumentos de las funciones se separan con comas dentro del archivo, no con punto
y coma. Un `=` solo es texto. Si cambias la casilla, manda tu elección. Con la casilla desmarcada, el XLSX guarda
esos valores como texto; marcada, los emite como fórmulas. Tras descargar, el aviso indica el nombre
del fichero, que suele quedar en la carpeta de descargas, y cuántas fórmulas se han guardado o escrito
como texto. El navegador no comunica la ruta de destino. Esta opción solo afecta a la
copia descargada, no al envío al chat.

Para crear un gráfico local, marca **Incluir gráfico local** e indica un rectángulo con encabezados,
categorías en la primera columna y al menos una serie adicional, por ejemplo `A1:B4`. El gráfico
vincula sus encabezados, categorías y valores únicamente a esas celdas del XLSX; un rango inválido
se rechaza antes de descargar. No usa servicios externos. La prueba focalizada abre el paquete OOXML
y comprueba las referencias, las series y que el gráfico no añade fórmulas a la hoja.
Las series admiten decimales con punto o coma; los valores mixtos o ambiguos, hexadecimales y con
separador de miles quedan como texto en la hoja y se omiten del gráfico.

La prueba browser `tests/spreadsheet-draft.browser.ts` cubre edición, comentarios, restauración, exportación y la vista a 480 px; no hay captura visual de esta pantalla.
Comprueba manualmente el recorrido descrito arriba en escritorio o web. La prueba
`cd apps/desktop && node tests/document-draft.browser.ts` cubre únicamente el borrador Markdown;
necesita Chromium, ChromeDriver y permiso para abrir un puerto local. Si el entorno bloquea el
puerto, esa prueba se marca omitida.

## Revisar y corregir contactos CSV

En **Páginas del canal → Herramientas → Revisar contactos CSV**, elige un archivo o pega su contenido y
pulsa **Revisar contactos**. El daemon lo analiza sin guardarlo; lo que corrijas encima se calcula en la
app (`contacts-corrections.ts`) y no vuelve a salir de ella.

- **¿Son la misma persona?** enseña las dudas de una en una, con las dos filas juntas y lo distinto
  marcado: **Es la misma persona** o **Son distintas**. Con el mismo correo cuentan como un contacto hasta
  que decidas; con correos distintos, como dos.
- **Corregir**, en cada fila, abre ahí mismo el nombre, el interés, la etapa, la fecha y la próxima acción.
  Vale al salir del campo y se ve cómo estaba. Si el archivo no tenía esa columna, la exportación la añade.
- **Bajas y permisos.** Una baja o un permiso que no se conoce excluye hasta que lo aclares en ese contacto
  y escribas cómo lo sabes. No se puede hacer en bloque. Unir dos filas nunca lo levanta: si una es baja, la
  unión también. Dos personas con el mismo correo comparten la baja. Si separas filas que habías aclarado
  juntas, lo que las hacía aptas queda en pausa; lo que excluye («es baja», «no lo ha dado») sigue valiendo en
  todas hasta que lo deshagas. **Marcar como baja** no pide motivo.
- **Orden.** Ordena la lista por puesto y usa las flechas, o escribe el puesto al corregir.
- **Deshacer.** **Deshacer lo último**, o cada cambio por separado en **Tus correcciones**. Se conservan al
  buscar, filtrar, ordenar y volver a revisar el mismo archivo; con otro se pregunta antes de perderlas.

**Exportar solo los aptos** da una fila por contacto, con `id_contacto`, `filas_origen` y
`corregido_a_mano`. **Exportar la revisión completa** da todas las filas, también las excluidas, con la causa
y la fila donde consta. El identificador sale del correo: es el mismo en cada exportación, pero no es
anónimo ni coincide con el de `omabot revisar-contactos --exportar-revision`, que usa una clave del equipo.
`corregido_a_mano` dice también qué ponía el archivo sobre la baja o el permiso. Lo que parece una fórmula
lleva un apóstrofo delante, también en medio de una celda tras `;`, un tabulador o un salto de línea.

Son datos personales: solo están en memoria, cada revisión con su canal. Si cambias de canal con
correcciones, siguen ahí al volver; si el chat se quita, un aviso deja exportarlas o descartarlas. Al cerrar la revisión o la aplicación sin haber exportado la revisión
completa, se avisa. **Descartar la importación** borra todo lo de esa revisión, con confirmación; tu archivo
no se toca.

## Arrancarla

Requisitos (Arch/Omarchy): `webkit2gtk-4.1`, `gtk3`, `librsvg`, Node con npm y Rust. La CLI de
Tauri viene como dependencia de desarrollo de npm (`@tauri-apps/cli`); no hay que instalar nada
global.

### Bucle de desarrollo (lo normal)

```sh
scripts/dev.sh            # arranca omabotd de desarrollo + `tauri dev` en segundo plano
scripts/dev.sh status     # qué está en marcha, en qué workspace está la ventana, dónde están los logs
scripts/dev.sh stop       # para todo (app, Vite, colocador de ventana y daemon)
scripts/dev.sh restart
eval "$(scripts/dev.sh env)"; omabot say "hola"   # la CLI contra el daemon de desarrollo
```

Qué hace `scripts/dev.sh`:

- Todo vive en `./data/dev` (ignorado por git): `state/` (SQLite), `run/` (socket, pids) y
  `logs/` (`omabotd.log`, `tauri.log`, `placer.log`). Usa `OMABOT_DATA_DIR` y `OMABOT_SOCKET`,
  así que **nunca toca una instalación real** de omabotd.
- Compila y arranca `omabotd` si no está ya en marcha, con `OMABOT_ENGINE=claude` por defecto
  (`OMABOT_ENGINE=fake scripts/dev.sh` para el motor falso).
- Lanza `npm run tauri dev` desacoplado (`setsid nohup`): **Vite recarga en caliente** los
  cambios de `apps/desktop/src` al instante y **los cambios de Rust** (`src-tauri` o los crates
  del workspace de los que depende) recompilan y relanzan la app solos.
- En Hyprland, un proceso «colocador» manda cada ventana nueva de clase `omabot` al workspace de
  la ventana `herdr-app` (donde corre la sesión de Claude Code), también tras cada recompilación
  de Rust. Se cambia con `OMABOT_DEV_WORKSPACE=<n>` o `OMABOT_DEV_ANCHOR=<clase>`. Si luego
  mueves la ventana a mano, se respeta. No toca la configuración de Hyprland. Fuera de
  Hyprland se salta este paso.
- Puerto de Vite: 1420 (`OMABOT_VITE_PORT` para cambiarlo).

### Compilación de producción

```sh
cd apps/desktop && npm install && npm run tauri build   # .deb, .rpm y AppImage en target/release/bundle
```

Sin `scripts/dev.sh`, la app usa el socket por defecto (`$XDG_RUNTIME_DIR/omabot/omabotd.sock`)
o `OMABOT_SOCKET`, igual que la CLI.

## Arquitectura

```
apps/desktop/
├── src/                      UI (Svelte 5, runas)
│   ├── App.svelte            rejilla de tres columnas; los ajustes ocupan chat + panel derecho
│   ├── lib/Sidebar.svelte    principal, equipo (abre su chat; lápiz para editar), canales (lápiz: ajustes; «+ Nuevo canal»), ajustes
│   ├── lib/Chat.svelte       cabecera del bot, hilo (streaming, markdown ligero), sugerencias, compositor con adjuntos
│   ├── lib/Attachments.svelte adjuntos de un mensaje: miniaturas ampliables y fichas de fichero
│   ├── lib/BriefCard.svelte  parte diario (#356): secciones con su recuento y enlaces a la bandeja, la tarea o el bot
│   ├── lib/QuestionCard.svelte pregunta de un bot (`ask_human`): opciones, respuesta libre, caducidad y «permitir para esta sesión»
│   ├── lib/ApprovalExplain.svelte explicación de una petición del motor (#341): riesgo, la orden entera, lo de dentro, lo que toca, avisos y por qué pregunta
│   ├── lib/QuickChat.svelte  chat rápido (#94): ventana aparte con la mascota, la respuesta en directo y «Abrir en la app»
│   ├── lib/quick.ts          chat rápido y enlaces: con quién se habla, su canal y buscar bots y tareas por id o nombre
│   ├── lib/RightPanel.svelte panel plegable del bot activo, «Te necesita» y actividad reciente
│   ├── lib/AgentEditor.svelte «Nuevo agente» (una frase, plantilla o en blanco) / «Editar»: todo editable
│   ├── lib/DesignerInvite.svelte «Diséñalo con …» (#1771): añadir al que diseña agentes y abrir su chat
│   ├── lib/BotDesignCard.svelte la propuesta de agente que queda en el chat (#1771)
│   ├── lib/BotFromPhrase.svelte «¿Qué quieres que haga?» (#1605): pedir, leer, retocar y crear la propuesta
│   ├── lib/bot-draft.ts      su parte sin interfaz: gasto, fallos, permisos en llano, plantillas parecidas y cambios
│   ├── lib/bot-draft-session.svelte.ts lo que se está pidiendo; sobrevive a salir de la vista, solo en memoria
│   ├── lib/MemoryTab.svelte  pestaña «Memoria» del editor: entradas de MEMORY.md, buscar, editar, borrar y apuntar
│   ├── lib/SkillsTab.svelte  pestaña «Skills» del editor: biblioteca de skills, activas del agente, crear, importar, borrar y propuestas
│   ├── lib/SkillView.svelte  una skill de la biblioteca (#412), a la que se llega desde la búsqueda: descripción, origen y SKILL.md
│   ├── lib/roundwatch.ts     RONDA.md en el editor (#412): cambios sin guardar, cambios de fuera y el conflicto del daemon
│   ├── lib/reviewrules.ts    reglas de revisión listas (#412): meterlas, quitarlas o actualizarlas en el AGENTS.md del revisor
│   ├── lib/awake.ts          taza de café (#412): si omaBOT mantiene despierto el equipo y el aviso con el porqué
│   ├── lib/ChannelEditor.svelte «Nuevo canal» / ajustes del canal: nombre, descripción, miembros, modo de respuesta, carpeta y CHANNEL.md
│   ├── lib/ModelsView.svelte Ajustes → Modelos (catálogo, URL, clave, «Probar conexión»)
│   ├── lib/AuxModelsView.svelte Ajustes → Modelos auxiliares (motor general y por uso)
│   ├── lib/UsageView.svelte  Ajustes → Uso (tokens y coste por motor y bot, límites, ritmo)
│   ├── lib/SystemView.svelte Ajustes → Sistema (disco, «Liberar espacio», procesos de los bots; #388, #389)
│   ├── lib/PluginsView.svelte Ajustes → Complementos (GitHub, Gitea/Forgejo)
│   ├── lib/ComplementFinder.svelte Buscador local de complementos (#933)
│   ├── lib/GatewaysView.svelte Ajustes → Pasarelas (Telegram, #138)
│   ├── lib/UserView.svelte   Ajustes → Sobre ti (USER.md, común a todos los agentes)
│   ├── lib/templates.svelte.ts catálogo de plantillas (`list_templates` de omabotd, de prompts/templates/)
│   ├── lib/status.ts         textos de estado de motores
│   ├── lib/Mascot.svelte     la mascota (#544): SVG con una sola animación CSS
│   ├── lib/mascot.ts         valores del sistema de mascotas y traducción de los de #117
│   ├── lib/mascotArt.ts      formas, ojos, estilos y expresión por estado
│   ├── lib/mascotPalette.ts  los 16 colores y su contraste
│   ├── lib/MascotEditor.svelte  editor de mascota: forma, color, estilo, ojos, mirada y «Sorpréndeme»
│   ├── lib/mascotEdit.ts     aspecto al azar, su descripción y qué se guarda
│   ├── lib/gaze.ts           los ojos miran al puntero
│   ├── lib/mascotLife.ts     reloj, mirada y reacción al pulsarla; movimiento reducido
│   ├── lib/visible.ts        qué está a la vista (un solo IntersectionObserver)
│   ├── lib/anim.ts           reloj común de las animaciones de las mascotas (24 fps, pausa)
│   ├── lib/store.svelte.ts   estado de la UI, alimentado por los eventos del daemon
│   ├── lib/api.ts            comandos y eventos de Tauri
│   ├── lib/markdown.ts       markdown ligero y seguro (todo el HTML se escapa)
│   └── lib/look.ts           aspecto de cada bot a partir de `mascot_seed`
└── src-tauri/                lado Rust (miembro del workspace de cargo)
    ├── src/bridge.rs         conexión con omabotd, reconexión y reenvío de eventos
    ├── src/files.rs          adjuntos: subida en trozos, bytes para miniaturas y pegado con wl-paste
    ├── src/hypr.rs           visibilidad de la ventana en Hyprland y foco del chat rápido
    ├── src/quick.rs          ventana del chat rápido y qué hace cada enlace omabot://
    ├── src/applink.rs        socket de la app: instancia única y enlaces de `omabot rapido` y `xdg-open`
    └── src/lib.rs            comandos Tauri
```

### Lado Rust

- **Una conexión** al socket de omabotd (tipos de `omabot-proto`, misma resolución de ruta que la
  CLI) sirve para las peticiones y para la suscripción. Un escritor por conexión; las respuestas
  se emparejan por `id` con un `oneshot`.
- Al conectar: `hello` → `subscribe`. Cada `Event` del daemon se reenvía a la webview como
  evento Tauri `omabot:event`. El puente guarda el `seq` del último evento y, al reconectar, se
  suscribe con `after_seq`: el daemon reenvía lo perdido (ver «Reanudación» en `docs/nucleo.md`).
- **Reconexión** con espera exponencial (250 ms → 5 s). El estado (`connecting`, `connected`,
  `disconnected` + error y próximo reintento) se publica como `omabot:connection`. La interfaz
  conserva los mensajes completos y los borradores mientras vuelve el daemon. Al desconectarse
  descarta los fragmentos de respuesta que aún no estaban guardados. Al reconectar, el historial
  del chat abierto se combina por id con los eventos recibidos durante la recarga, sin duplicados.
  Si el turno sobrevivió al corte del socket, su respuesta completa llega por `message_done` o
  por el historial. Si el daemon murió antes de guardarla, los fragmentos no se pueden recuperar.
- Comandos: `connection`, `visibility`, `status`, `list_bots`, `list_channels`,
  `list_messages`, `bot_states`, `send_message` (con `attachments` opcional), los de adjuntos
  (ver [Adjuntos](#adjuntos)) y `request` (genérico: recibe una `Request` del
  protocolo y devuelve la `Reply`; un `Reply::Error` llega como error con su mensaje). Las claves y
  tokens pasan por `request` hacia omabotd y no se registran.
- La clase de la ventana en Wayland es `omabot` (`g_set_prgname` antes de arrancar GTK); el
  identificador de Tauri es `dev.omabot.desktop` para no compartir directorio de datos con
  el daemon (`~/.local/share/omabot`).

### Protocolo: lo que se añadió para la app

- `list_messages {channel, limit?}` → `messages {channel_id, messages}`: historial del canal
  (100 por defecto, máximo 1000).
- `bot_states` → `bot_states {states: [{bot_id, state}]}`: último estado de cada mascota, para
  pintar al conectar sin esperar eventos. El daemon lo guarda en memoria (al arrancar, `idle`).

### Hablar con un bot ocupado (#357)

Mientras el bot de la conversación está pensando o trabajando (en un canal directo o del equipo
en modo `single`; en los chats de grupo, no), lo que envíes **se encola** (Enter): espera a que
acabe el turno, por delante de los avisos de otros bots y de las rutinas. Junto a «Enviar» está
«Parar». Para no esperar, cada mensaje tuyo de la cola tiene **Enviar ahora**: para el turno en
curso y lo atiende el primero, en la misma sesión (los demás que tengas en cola en esa
conversación salen con él). Solo aparece si el daemon anuncia `send_queued_now`.

Con **Ctrl+Enter** el mensaje entra en el turno en curso sin pararlo, si el motor sabe. Si no, va
a la cola y un aviso dice por qué.

Lo que espera turno en la conversación se ve sobre el compositor (lista «En cola», de
`list_queue` y `queue_changed`): tus mensajes, con borde continuo, se pueden **editar** (Enter
guarda, Esc cancela) o **quitar** (×); lo de otros bots y los avisos, con borde discontinuo,
solo se quitan. «Vaciar» deja la cola vacía sin tocar el turno en curso. Tus mensajes
seguidos salen juntos en un solo turno y no entran en el historial hasta entonces.

**Esc dos veces** en el compositor (el primero avisa «Pulsa Esc otra vez para parar») o el
botón «Parar» (junto a «Enviar», solo mientras el bot está ocupado)
para al bot al momento, sin pasar por la cola y **en cascada**: también lo que encargó a otros
bots (#358). Es lo mismo que escribirle «para», «stop» o `/parar`; «/parar todo», o «Parar
todo» en la paleta (Ctrl+K), para a todos y deja las rutinas y las rondas en pausa: arriba de
la barra lateral sale «Rutinas en pausa · reanudar» hasta que pulsas «reanudar» (o escribes
`/reanudar`, o «Reanudar las rutinas» en Ctrl+K); lo que tocaba mientras no se recupera. Tus
mensajes en cola se quedan; un aviso dice qué se
paró, qué se descartó y qué sigue. Las tareas paradas se ven «parada» en el tablero, con el
botón «Parada · retomar». En el chat rápido, «Parar» en la cabecera o Esc dos veces (un solo
Esc lo esconde, al pasar el plazo). `send_message` del lado Rust admite `mode` (`queue`,
`steer`, `interrupt`) y devuelve `delivery` (`started`, `queued`, `steered` o `stopped`) y
`note`.

### Citar, reaccionar, borradores y posponer (#379, #381, #382, #384)

- **Citar y responder (#382).** Al seleccionar texto de un mensaje sale «Citar»: añade el pasaje
  al compositor como cita Markdown (`> …`, con `> — Autor` al final) y la respuesta queda dirigida
  a ese mensaje. «Responder», bajo cada mensaje al pasar el ratón, hace lo mismo sin cita. Sobre el
  compositor se ve «Respondiendo a…» con × (o Esc) para quitarlo. En el hilo, tus mensajes pintan
  las citas aparte y llevan «↪ Autor: …», que salta al original. Lo que recibe el bot está en
  `docs/nucleo.md`.
- **Borradores (#384).** Cada chat guarda lo que estabas escribiendo y a qué respondías
  (`localStorage`, clave `omabot.borradores`): sobrevive a cambiar de chat y a cerrar la app;
  caducan a los 30 días y se guardan como mucho 100.
- **Envíos que no llegan (#384).** Cada envío lleva un `client_id`. Si omabotd no lo confirma
  (sin conexión, un corte, un error), el mensaje se queda en el chat en rojo con «Reintentar»
  (el mismo id: el daemon no lo duplica si ya lo tenía), «Editar» (vuelve al compositor si está
  vacío) y «Descartar». Sin conexión se puede escribir y «enviar»: queda como fallido hasta que
  vuelvas a conectar y reintentes. Los fallidos se guardan (`omabot.pendientes`). El chat rápido
  reintenta el mismo texto con el mismo id.
- **Reacciones (#379).** «☺+» bajo un mensaje abre 👍 👎 ❤️ 🎉 😂 👀 ✅; las tuyas salen bajo el
  mensaje y se quitan pulsándolas. Al bot le llegan con tu siguiente mensaje, sin gastar un turno
  (salvo `OMABOT_REACTION_TURNS=1`). En una tarjeta de pregunta de sí o no salen además 👍/👎,
  que la responden; en las aprobaciones, los secretos y lo que admite «permitir para esta
  sesión», nunca.
- **Posponer y archivar (#381).** «Posponer» en la cabecera del chat: 1 hora, 3 horas, mañana a
  las 9:00, hasta que me necesite o archivar. El chat sale de la barra lateral (el principal se
  queda) a «Pospuestos y archivados», plegable, con «↩» para devolverlo; dentro del chat, una
  franja dice hasta cuándo y «Devolver a la lista». Vuelve solo a su hora o en cuanto un bot
  necesita algo de ti en ese chat (la bandeja trae algo nuevo suyo). Sus no leídos no cuentan
  mientras tanto.
- Código: `chat.ts` (citas, borradores, envíos pendientes, reacciones y posponer, sin interfaz;
  pruebas en `tests/chat.test.ts`), `Chat.svelte`, `QuestionCard.svelte` y `Sidebar.svelte`.

### Adjuntos

Se pueden mandar capturas e imágenes y ficheros de cualquier tipo (50 MB por fichero, el
límite de omabotd).

- **Pegar** (Ctrl+V en el campo de texto): si el evento `paste` trae ficheros, se adjuntan.
  Si no trae ni texto ni ficheros (WebKitGTK puede no entregar la imagen del portapapeles de
  Wayland), la app pide al lado Rust `paste_clipboard_image`, que lee la imagen con
  `wl-paste --type image/png` (o JPEG, WebP, GIF) y la sube. Así funciona una captura de
  grim o hyprshot copiada al portapapeles.
- **Arrastrar y soltar** ficheros sobre el chat (se ve un recuadro «Suelta aquí para
  adjuntar»). La ventana tiene `dragDropEnabled: false` para que WebKitGTK entregue los
  `File` a la webview en lugar de a Tauri.
- **Clip**: botón a la izquierda del campo de texto con el selector de ficheros de GTK
  (`<input type=file multiple>`).
- Cada fichero se sube en cuanto se añade y aparece como **chip** bajo el campo de texto:
  miniatura (imágenes) o tipo, nombre, tamaño o «subiendo…», y una × para quitarlo. Enviar
  espera a que terminen las subidas; se puede enviar solo con adjuntos.
- En el **historial**, la ficha de un archivo, tuyo o de un bot, abre una copia en el sistema (no se
  abren programas, scripts, lanzadores, páginas web ni más de 50 MiB, y lo dice); las imágenes son miniaturas que se amplían al pulsarlas (Esc o clic
  para cerrar) y los demás ficheros, fichas con nombre y tamaño. Las respuestas de los bots
  que adjuntan ficheros (`attach_file`) se ven igual.
- **omabotd es la única fuente**: la app no lee el directorio de datos del daemon. Los
  comandos Rust son:
  - `upload_attachment`: recibe los bytes en crudo por IPC (`invoke(…, Uint8Array, {headers:
    {'x-name', 'x-mime'}})`, nombre con `encodeURIComponent`) y los sube en trozos de 256 KiB
    con `upload_attachment`.
  - `attachment_bytes {id}`: el fichero entero (hasta 20 MB) con `get_attachment`, para una
    miniatura `blob:` (permitida en la CSP: `img-src 'self' data: blob:`).
  - `paste_clipboard_image`: el plan B del pegado descrito arriba.
- En el editor de agentes, la capacidad «Adjuntar ficheros» (`attach_file`). Viene incluida
  al coordinar.

### Panel lateral de tareas (#229)

En **Tareas**, selecciona una tarjeta con worktree. El lateral conserva **Actividad**
y **PR** cuando corresponda y añade estas vistas:

- **Ficheros** muestra el árbol del worktree, con carpetas desplegables. Incluye
  las rutas versionadas presentes y las nuevas que Git no ignora. No abre ni
  edita los originales. Para previsualizar adjuntos y ficheros del agente sigue
  disponible su **Biblioteca de ficheros**, que no es el árbol de la tarea.
- **Cambios** compara con el ancestro común de la rama base de la tarea (normalmente
  `main`). Incluye commits, cambios locales y ficheros nuevos no ignorados.
  Selecciona un fichero para ver solo su parche. **Notas** activa por separado
  los comentarios por línea que puedes enviar al bot (#311). **Recargar** actualiza
  el árbol o el diff en su pestaña.
- **Terminal** muestra en solo lectura las órdenes y resultados que el motor
  comunica a la línea de tiempo, si los hay. No es un terminal en directo y no
  envía teclas. **Tomar el control** abre la sesión interactiva en una terminal
  externa mediante el traspaso de #313, usando el canal directo del bot. Desde
  una tarea solo se admite si sigue siendo el worktree activo del bot. Al cerrar la terminal, la sesión vuelve a
  omaBOT. La vista por bot, dentro de **Tareas**, también tiene **Terminal**.

### Biblioteca de ficheros (#383)

Abre **Ficheros** en la cabecera del chat del agente o en su editor. La pestaña reúne
los adjuntos que el agente publicó en sus conversaciones, los ficheros de sus datos
y su carpeta de trabajo, y los enlaces HTTP(S) de sus mensajes recientes. Puedes
buscar por nombre, ruta o enlace y filtrar por origen o formato. Pulsa **Actualizar**
si el agente acaba de generar algo. La ventana indica si el catálogo alcanzó sus topes.

- Al seleccionar un fichero se muestran imágenes rasterizadas, Markdown, texto o código
  con resaltado básico. Los diagramas Mermaid de tipo `flowchart` o `graph` acíclico
  (`TD`, `TB` o `LR`, flechas `-->`) aparecen en Markdown y en ficheros
  `.mmd` o `.mermaid`. Para otras sintaxis se conserva el código.
- **HTML** muestra una versión estática dentro de un marco aislado. Conserva texto, títulos,
  listas y tablas, pero no carga recursos, no ejecuta scripts y no permite navegar ni enviar
  formularios. **Ver fuente** muestra el original como texto.
- **Abrir en el sistema** entrega una copia temporal no ejecutable a la aplicación asociada.
  Los PDF se abren de esta forma. No se abren programas, scripts (`.sh`, `.jar`…), lanzadores ni
  páginas web, ni SVG o XML: el navegador ejecutaría el código que lleven dentro. Para verlas, usa la vista previa. La vista previa sin red solo se aplica dentro de omaBOT.
  Los cambios en la copia no se guardan en el original.
- En un mensaje del agente, pulsa una ruta para abrir el fichero. Las rutas con espacios
  pueden escribirse entre acentos graves. Una ruta relativa se busca en el directorio
  de trabajo configurado y luego en el de datos del agente. Si el mismo mensaje tiene un
  adjunto con ese nombre, se usa su copia. Para conservar un fichero de un worktree
  temporal o de una carpeta de canal, adjúntalo al mensaje. Si no está y hay un solo adjunto
  con ese nombre entre los mensajes cargados de la conversación, abre ese.
- No se incluyen rutas ocultas, ficheros de identidad del workspace, enlaces del sistema
  de ficheros ni rutas fuera de las carpetas autorizadas. La vista previa admite hasta
  20 MiB para imágenes y 512 KiB para texto. La apertura externa admite hasta 50 MiB.

### Agentes, modelos y complementos

- **Equipo**: cada bot en la barra lateral con su mascota; al pulsarlo se abre su chat directo y la
  cabecera, el panel derecho (mascota grande en directo) y el compositor pasan a ser suyos.
- **Panel derecho (#545)**: ábrelo desde la cabecera del chat. «El bot» muestra la mascota quieta,
  el estado, el último uso del bot en ese canal, las rutinas y las sugerencias. Con un daemon
  compatible, puedes activar o desactivar las rutinas aquí. La mascota responde
  a clic, Intro o Espacio sin llamar al daemon. «Te necesita» usa
  la misma bandeja del equipo que el carril y añade un registro breve del bot en ese canal.
  Las flechas, Inicio y Fin cambian de pestaña. En ventanas estrechas el panel se superpone
  al chat. Al plegarlo se desmonta y el borrador sigue en el compositor.
- **Color (#385, #544)**: en la ficha del bot, abre «Mascota» → «Color» y guarda. Se elige
  entre los 16 de la paleta de mascotas; se usa en la mascota y en el borde decorativo de sus
  respuestas. El texto conserva los colores del tema.
- **Editor de mascota (#544)**: en la misma sección se eligen forma, color, estilo, ojos y
  mirada, con vista previa en directo, y «Sorpréndeme» propone un aspecto al azar (siempre con
  otra forma y otro color). Con el teclado, Tab va de grupo en grupo y las flechas cambian la
  opción. Nada se guarda hasta «Guardar cambios». Si no se toca la mascota, la guardada se
  queda como estaba, también una de #117; al cambiarla se conserva su accesorio, que aún
  pintan los clientes antiguos.
- **Nuevo agente con una frase** (#1605): en Ajustes → Bots y permisos → «Nuevo agente», lo primero es
  «¿Qué quieres que haga?», con ejemplos que se pueden pulsar (solo rellenan el campo). Antes de pedirlo
  dice qué IA lo propone, qué se le envía y qué gasta: usa el **motor general** de Modelos auxiliares, una
  llamada por propuesta, y se puede cancelar. La propuesta (nombre, aspecto, cómo es, qué hará, IA y
  habilidades ya instaladas) se retoca allí mismo, se ajusta con otra frase viendo qué cambia, se vuelve a
  la anterior o se pide otra. «Ajustar en detalle» la pasa al formulario completo.
  Los permisos salen aparte («Para esto necesitará…»), con el motivo que da la IA y lo que permiten de
  verdad según la app. **Nunca vienen marcados**: al crear se concede solo lo que está marcado y a la vista, y
  las habilidades se activan solo si marca «Usar habilidades». Al ajustar, lo que ya marcó sigue marcado si se
  sigue pidiendo; lo nuevo llega sin marcar, y si aparece otra habilidad hay que volver a marcar «Usar
  habilidades». «Proponme otro», «Empezar de nuevo» y elegir una plantilla no heredan nada.
  Sin IA elegida, con la cuota agotada, sin respuesta a tiempo, con una respuesta que no se entiende, con un
  corte o al cancelar, lo dice, conserva la frase y ofrece las plantillas más parecidas. La frase y la
  propuesta sobreviven a cambiar de vista, no a cerrar la app. Con un omabotd que no anuncia `bot_draft`
  solo hay plantillas.
- **Diseñarlo conversando** (#1771): debajo de la frase, «Diséñalo con …» lleva al chat del agente de la
  plantilla `dr-cascaron` (su nombre sale de ahí, o del equipo si se le cambió). Si no está en el equipo, o no
  puede proponer, se explica qué podrá hacer y se confirma antes. El chat se abre con la primera frase
  escrita, sin enviarla ni pisar un borrador. Cuando propone un agente, su tarjeta queda en el chat
  (`BotDesignCard.svelte`) y «Revisar y crear» abre la misma ficha, con los permisos sin marcar, tres pruebas
  y un aviso si había leído algo de fuera. Se puede cerrar y volver a abrir, también tras reiniciar; lo
  retocado en la ficha dura mientras la app esté abierta. Con un omabotd que no anuncia `bot_designs` la
  opción no aparece.
- **Nuevo agente desde plantilla**: en Ajustes → Bots y permisos, abre «Nuevo agente».
  Debajo de la frase se elige en una galería una plantilla, con su
  mascota y una línea de descripción, o «En blanco» (siempre disponible). El catálogo lo sirve
  omabotd (`list_templates`, ver «Plantillas» en `docs/nucleo.md`): oficina (Asistente personal,
  Asistente de agenda y correo, Redactor, Investigador, Analista de datos), personal (Compañero
  personal, Organizador del hogar, Tutor), desarrollo (Programador, Revisor, Planificador) y
  equipo (Coordinador). Solo rellenan el formulario: alma, instrucciones, capacidades sugeridas y
  mascota. Con un omabotd sin catálogo, solo queda «En blanco».
- **Reglas de revisión listas** (#412): en la pestaña AGENTS.md de un agente con «Revisar PR»
  (`review`), casillas con los conjuntos que sirve omabotd (`list_templates` → `review_rules`:
  «Rust estricto», «Seguridad», «Docs en español», «Pruebas»). Marcar uno lo añade al final de
  AGENTS.md entre marcas; desmarcarlo lo quita sin tocar lo demás y, si el daemon trae una
  versión nueva, «Actualizar a la vN» lo sustituye en su sitio. Se guarda con «Guardar cambios».
- **Taza de café** (#412): junto a «omaBOT», arriba de la barra lateral, mientras el daemon
  mantiene despierto el equipo (#386). Su aviso dice qué impide y quién trabaja («Lumi (turno),
  Pixel (rutina «Parte diario»)»). Llega con `status.keep_awake` al conectar y en vivo con
  `keep_awake_changed`.
- **Nuevo agente / Editar**: todo es editable: nombre, posición (interlocutor principal), mascota
  (vista previa grande en directo, con estados de prueba), motor y modelo (del catálogo o texto
  libre), directorio y capacidades (coordinar al equipo, programar, adjuntar, recordar cosas y cada
  complemento). El alma y las
  instrucciones tienen su pestaña («Alma · SOUL.md», «Instrucciones · AGENTS.md»): al editar se
  leen de disco (`get_bot_files`), se muestra su ruta y su tamaño frente al límite, y al guardar
  solo se escriben los que cambian (`put_bot_file`). Al marcarlo como principal sin la capacidad
  de coordinar, se sugiere dársela con un clic. Si cierras la ficha con un guardado en marcha,
  al terminar no cambia lo que estás viendo; si falla, sale un aviso en cualquier pantalla con
  el nombre del agente, porque puede haberse guardado solo una parte. Retirar pide confirmación; retirar al principal
  pide elegir antes quién ocupa su puesto (`delete_bot` con `new_front`). Si la retirada falla o se
  corta la conexión, la ficha lo dice y deja reintentar; si el agente ya se había retirado, se cierra
  al reconectar o al reintentar.
- **Memoria** (pestaña del editor, solo al editar; #152): las entradas de su `MEMORY.md`, de la
  más reciente a la más antigua, con fecha y origen («Lo apuntó X», «Lo apuntaste tú», «Escrito
  a mano»), búsqueda, edición en el sitio, borrar con confirmación en la propia fila, «Borrar
  toda la memoria» (también con confirmación en la propia pantalla, sin diálogos del sistema) y
  un cuadro para apuntar a mano (Ctrl+Enter). Usa `list_memory`, `add_memory`,
  `update_memory`, `forget_memory` y `clear_memory`, y se recarga con cada `memory_changed`. Los
  cambios van al momento, sin «Guardar cambios». Marca las entradas que ya no caben en el prompt
  y avisa. Si el agente no tiene la capacidad «Recordar cosas» (`memory`), lo dice y ofrece
  activarla. Cada entrada muestra sus marcas (fijada, «hasta», protegida) y se fija o se suelta
  con un clic (`pin_memory`); al apuntar se puede elegir «Hasta» (caducidad). La tarjeta
  «Ordenado de la memoria» (#374) enciende o apaga el ordenado periódico, cada cuántos días y con
  qué motor (`set_memory_tidy`), dice cómo fue el último, «Ordenar ahora» (`run_memory_tidy`) y
  «Deshacer» el último cambio automático (`undo_memory`); se pone al día con
  `memory_tidy_changed`. La propuesta llega como tarjeta en «Ahora mismo» con el diff (lo que
  sale tachado, lo que entra en verde, las contradicciones en amarillo) y se acepta o se
  descarta como cualquier sugerencia. Al pie, un acceso a «Sobre ti» (`USER.md`, común a todo el
  equipo).
- **Skills** (pestaña del editor, solo al editar; #190): la biblioteca de skills (`SKILL.md`)
  con las activas del agente marcadas (casilla: `set_bot_skills`), «Ver» con su procedimiento y
  sus ficheros de apoyo (`get_skill`), «Borrar» con confirmación en la fila (solo las de la
  biblioteca; las de `~/.agents/skills` salen como «solo lectura»), «Importar» una carpeta por
  su ruta absoluta (`import_skill`) y «Escribir una skill» (`create_skill`); las dos últimas la
  activan además en el agente. Arriba, las skills que propone el agente (`skill_propose`) con
  su contenido entero y «Guardar skill» o «Descartar». Se recarga con cada `skills_changed`.
  Si el agente no tiene «Usar skills» (`skills`), lo dice y ofrece activarla. En el chat, `@`
  sugiere también las skills de la biblioteca: `@nombre` le pasa la skill entera al agente en
  ese mensaje.
- **Enséñale** (#202). Pulsa «Guardar como skill» en las acciones de una respuesta del bot
  o en el panel de una tarea fusionada con bot asignado. El motor propone qué hace el
  procedimiento, cuándo usarlo, los pasos, las herramientas y cómo comprobar el resultado.
  Elige la respuesta que da por terminado el trabajo: se usa el texto reciente hasta ese
  punto, sin adjuntos. Revisa el borrador en «Te necesita» y pulsa «Guardar y activar» o
  «Rechazar». Las mejoras de una skill existente muestran el antes y el después.
  Nada se guarda en la biblioteca, se activa ni aparece en la búsqueda hasta que lo apruebes.
- **Canales**: en Ajustes → General, elige «Nuevo canal» o el nombre de un canal para
  configurar nombre, descripción, miembros (mascotas que se marcan),
  **quién responde** (modo de respuesta: «Uno responde», «El principal decide», «Solo menciones»,
  «Todos» y «Automático», con el nombre del coordinador del canal en los textos) y, en los
  modos de grupo, cuántas **respuestas encadenadas** entre agentes se permiten por mensaje
  (de 0 a 20; 4 por defecto), carpeta de trabajo e instrucciones (`CHANNEL.md`, con su ruta
  y su tamaño). El panel dice quién responderá sin mención (o quién coordina). Archivar pide
  confirmación; `#general` no se renombra ni se archiva. Las reglas: ver «Canales» y «Chats
  de grupo» en `docs/nucleo.md`.
- **Chats de grupo**: en el chat de un canal del equipo (y en `#general` si tiene un modo de
  grupo), la cabecera muestra su descripción, qué hace su modo y las **mascotas de los
  miembros con su estado en directo** (el nombre se ilumina mientras trabajan). Cada
  respuesta de un bot lleva su **mascota pequeña y su nombre**; la mascota solo se anima
  mientras está respondiendo (`Mascot` con `still`, para que un hilo largo no gaste CPU). Al
  enviar, la app pinta un hueco «pensando» por cada bot de `responders` (en su orden) y los
  traspasos entre bots aparecen según llegan. «Parar» para a los miembros que estén
  trabajando.
- **Autocompletado de `@`**: al escribir `@` en el compositor de un canal del equipo sale la
  lista de sus miembros (y `@todos` en los modos de grupo), filtrada por lo escrito (sin
  distinguir mayúsculas ni tildes). Flechas para moverse, Intro o Tab para elegir, Esc para
  cerrar; también con el ratón. En los chats directos no sale: allí siempre responde su bot.
- **Sobre ti** (Ajustes): edita el `USER.md` común (`get_user_file`, `put_user_file`).
- Sin mascota guardada, el aspecto sale de la plantilla del bot (o de su semilla), nunca de su
  posición: no cambia al pasar a ser o dejar de ser principal.
- **Modelos**: tarjetas por motor con estado, versión y modelos; las de API con URL base, clave
  («•••• guardada en el llavero» si ya hay una) y «Probar conexión», que guarda y prueba.
- **Modelos auxiliares** (#600): elige el motor general y el de cada uso sin reiniciar.
  «Ninguno» no hereda. Los jueces de objetivos y de permisos exigen su propia elección y
  conservan sus condiciones de activación. Si el daemon se arrancó con `OMABOT_UTILITY_ENGINE`,
  los selectores quedan bloqueados. La lista usa el catálogo del editor de bots. Codex toma los
  modelos visibles de la última lista guardada por la CLI. Ollama y LM Studio salen si se
  detecta un modelo en su servicio local. Para otras URL, primero usa «Probar conexión» en
  Modelos. La página indica qué texto se envía al proveedor en cada uso. «Probar» solo envía
  texto ficticio y muestra la respuesta y el tiempo. En «Explicar aprobaciones» pide al modelo
  que explique una orden inventada y muestra la frase tal como aparecería en la tarjeta.
  Si el formato impide mostrarla, verás un aviso. La prueba no crea ninguna aprobación.
  Para grupos, avisa si tarda más de 3 s.
- **Uso** (#38): por motor, una barra con lo gastado en la ventana (hoy, esta semana o este
  mes; `usage`) y, si tiene un límite, el porcentaje, la **marca de ritmo** (una raya: lo que ha
  pasado de la ventana; si la barra va por delante, se acabará antes del reinicio) y cuándo se
  reinicia; los motores que esperan al reinicio de su límite de uso (#39), con la hora. Debajo,
  tablas por bot y por día (turnos, entrada, salida, caché, coste, tiempo) y los límites: poner
  y quitar (`set_usage_budgets`). El coste es el que informa el motor; sin él, «—». Se pone al
  día con `usage_recorded`. Bajo «Turnos», cuántos pidió la persona y cuántos salieron solos
  (`origins`); «Quién pidió los turnos» lo dice por bot, con el motivo (#1649). El parte diario enseña la línea «Uso de ayer», que abre esta vista.
- **Sistema** (#388, #389): el disco del directorio de datos y de los worktrees, con una barra
  por sistema de archivos, lo que ocupa omaBOT (worktrees, `target/`, parches archivados, logs,
  resto), cuándo se hizo la última [copia diaria](nucleo.md#copia-diaria-de-la-base) y el umbral
  del aviso (GiB y %). «Ver qué se borraría» pide el simulacro de
  `free_space` (con «Incluir target/», también las compilaciones que nadie usa) y enseña la
  lista y lo que se conserva; solo «Borrar N rutas» borra, y solo esas. Debajo, los procesos
  que lanzaron los bots y siguen vivos, por bot, «en marcha» o «suelto», con «Parar» por
  proceso, por bot o «Parar los sueltos». Ajustes avisa cuando queda poco disco, y el
  elemento `disk_low` de la bandeja abre esta vista («Liberar espacio…»).
- **Medidor de contexto**: en la cabecera del chat de un bot, lo que ocupaba la conversación en
  su último turno (`last_usage` y `usage_recorded`), en porcentaje si el motor dice su ventana
  de contexto (Claude Code) y en tokens si no; ámbar desde el 80 %.
- **Complementos**: tarjetas de GitHub y Gitea/Forgejo con token, URL base, repositorio por defecto
  y «Probar conexión», que muestra la cuenta conectada. Encima, un buscador por tarea (#933) con
  filtros de categoría, disponibilidad y vía de acceso. Usa el catálogo incluido en la app
  (`lib/complements.ts`), sin red. Cada ficha separa los permisos que pide de los efectivos en
  omaBOT y lleva a la configuración existente. Lo que aún no está implementado (Gmail, Outlook,
  calendario y campañas) sale como «Pendiente» y solo ofrece un ejemplo ficticio.
- **Pasarelas** (#137, #138): Telegram, apagada por defecto. El token va al llavero (lo prueba el
  daemon), «Emparejar un chat» da el código para `/start` y salen los chats emparejados (con su
  parte diario y «Desemparejar») y los remitentes ignorados. Se pone al día con `gateway_changed`.
  Ver [Pasarelas de chat](nucleo.md#pasarelas-de-chat-137-138).
- **Avisos del sistema** (autor `system`, p. ej. «El PR #7 … se ha fusionado»): una línea
  discreta centrada, con un icono de campana y sin burbuja ni mascota; no son de la persona ni
  de un bot. En la actividad de un bot figuran como «Sistema».
- **Parte diario** (#356): el mensaje de sistema del parte se pinta como una tarjeta
  (`BriefCard`): «Te necesita», PR listos, cerradas, fallidas, en marcha, rutinas, sugerencias y
  esperas por el límite de uso, cada sección con su número; cada elemento abre la bandeja, la
  tarea o el chat del bot. omabotd la edita en su sitio durante el día (`message_updated` y
  `brief_changed`), así que no se acumulan mensajes. Sin datos del parte (un daemon anterior), se
  ve como un aviso más.
- **Chat vacío**: el bot saluda y ofrece sugerencias que envían el mensaje al pulsarlas.
- **Preguntas** (`ask_human`): la pregunta pendiente de un bot aparece al final de su chat (la del
  principal, en #general), con sus opciones como botones y un campo para responder otra cosa.
  Responde con `answer_question`; desaparece al llegar `question_answered` (también si se responde
  desde la CLI). Se cargan con `list_questions` al conectar. La tarjeta dice cuándo caduca y con
  qué se resolverá («Caduca a las 18:05; si no respondes, «No»»). Al llegar `question_expired` se
  queda a la vista, apagada y con la etiqueta «Caducada» y la respuesta segura, hasta que se cierra.
- **Permitir para esta sesión** (#210): en una aprobación repetible (`grantable`) aparece la casilla
  «Permitir para esta sesión», con la acción en palabras y el alcance exacto («abrir páginas de
  «a.example»»); sin marcar, el botón afirmativo dice «Permitir una vez». Marcada, responder con una de las
  opciones que no sea la segura manda `answer_question` con `grant`. Las concesiones vigentes
  salen en «Ahora mismo» («Permitido en esta sesión»: bot, acción y alcance, respuesta, usos y
  hasta cuándo) con un botón «Revocar» (`revoke_grant`). Se cargan con `list_grants` y se
  actualizan con `grants_changed`.

### Rutinas

Abre **Rutinas** desde el carril o desde **Abrir Rutinas** en el panel de un bot.
El panel abre la misma vista filtrada por ese bot. Ahí puedes ver cuándo se ejecutará
cada rutina y su último resultado, y abrir el historial con acceso a la línea de tiempo
del bot. La paleta también encuentra rutinas por nombre.

Para crear o editar, elige un horario diario, laborable, semanal o cada cierto número de
horas. Los intervalos disponibles dividen el día en tramos iguales. El modo **Cron avanzado**
admite una expresión y una zona IANA. En horarios sencillos, el editor estima la próxima
hora local. La fecha definitiva es la del daemon, visible en la tarjeta después de
guardar. **Ejecutar ahora** y **Borrar** piden confirmación. Las propuestas de bots
se revisan en **Te necesita**, como antes.

Si una rutina cambia o se borra mientras la editas o confirmas una acción, la app lo
dice y no deja seguir con la versión antigua. Si no puede volver a leer las rutinas,
**Reintentar** aparece también con el editor o la confirmación abiertos.

### Tareas y actividad

- **Tareas** (barra lateral, con el número de tareas abiertas): el tablero del equipo separa
  pendientes, en curso, en revisión, cambios pedidos y esperando merge. «Terminadas» se
  puede desplegar para ver las 20 últimas y mostrar más. Si llega un estado nuevo se
  muestra en «Otros estados». En una ventana estrecha las columnas se apilan.
  Cada tarjeta
  lleva su estado, título, issue, PR, repositorio, rama y bot. La issue y el PR enlazan a la
  forja si hay un complemento activo con URL (el del repositorio por defecto de la tarea o, si
  no, el primero; GitHub sin URL es github.com). Los enlaces se abren en el navegador con el
  comando `open_url` del lado Rust (solo `http` y `https`, con `xdg-open`).
  La CI se consulta al mostrar la tarjeta o cambiar su PR, cabecera o estado de merge,
  sin sondeo nuevo. Solo se muestra el resultado de la cabecera de la tarea, o «Sin datos».
  El título de la tarjeta y sus enlaces tienen focos separados. Para aprobar una fusión,
  el tablero remite a la tarjeta «PR listo» en «Te necesita».
- **Panel de actividad** (a la derecha del tablero): al pulsar una tarea, su línea de tiempo
  (`task_timeline`); al pulsar un bot (la fila de bots de arriba, el bot de una tarjeta o una
  fila de «Ahora mismo» en el chat), la suya (`bot_timeline`). Mensajes, herramientas plegables
  (argumentos y resultado, ya redactados por omabotd, con su duración), cambios de estado,
  cancelaciones, errores y cambios de la tarea, con una raya entre turnos. «Ver anteriores»
  pagina con `before`.
  Bajo el título de la tarea se dice dónde está su bot y desde cuándo (`list_task_bots`): en ella,
  en otra, en cola, esperando una respuesta o parado, con la carpeta en la que está. Un bot que
  se para sin preguntar sale además en «Te necesita» a los 5 minutos, como «Parado».
- **En vivo**: `task_created`/`task_updated` actualizan el tablero y `timeline_entry` el panel
  (una entrada con el mismo `id` sustituye a la anterior: así llega el resultado de una
  herramienta). Las tareas se cargan con `list_tasks` al conectar y al reconectar, sin
  perder eventos que llegan mientras se carga la lista.
- Código: `TasksView.svelte`, `ActivityPanel.svelte` y `tasks.ts` (columnas, colores y enlaces).
- **Rondas y sugerencias** (#219): en el editor del agente (pestaña General), «Salir de ronda»
  con el intervalo y las horas (`get_round`/`set_round`, se guarda con el resto), cómo fue la
  última (llega en vivo con `round_changed`) y «Ronda ahora» (`run_round`). Debajo, **«Qué
  vigilar además (RONDA.md)»** (#412): un área de texto con «Guardar RONDA.md» (también se
  guarda con «Guardar cambios»). Va con la versión leída (`watch_base`): si el fichero cambió
  fuera (a mano, con la CLI u otra ventana), el daemon no lo pisa y la app ofrece «Cargar el de
  ahora» o «Guardar el mío igualmente»; sin cambios propios, lo nuevo se muestra solo. Es la
  vía de la persona: un bot no puede escribir su RONDA.md desde un turno (ruta protegida, #343). Las tarjetas que
  proponen los bots salen en «Ahora mismo» con Aceptar y Descartar (`list_suggestions` al
  conectar, `suggestion_changed` en vivo) y también en «Te necesita».
- **Motores de respaldo** (#40): en el editor del agente (pestaña General), la lista en orden
  separada por comas y «Esperar al reinicio en vez de cambiar» (`get_fallback`/`set_fallback`,
  se guarda con el resto). Las actividades `engine_fallback`, `engine_quiet` («Sin novedades
  del modelo en 20 s») y `engine_stalled` (#359) se muestran con su texto bajo el mensaje; el
  aviso de turno atascado sale en «Te necesita» como «· sin respuesta», con «Seguir esperando»
  y «Cancelar el turno»; si nadie contesta a dos avisos, el turno se corta y sale «Tarea parada»
  con «Retomar» (#1649). La mascota en ronda está «de ronda» (`patrolling`).
- **Escáner de inyección** (#71): en el editor del agente (pestaña General), «Bloquear
  inyecciones claras» (`get_injection_mode`/`set_injection_mode`, se guarda con el resto). Las
  entradas `injection_scan` de la línea de tiempo salen en rojo. En las tarjetas de aprobación,
  los caracteres ocultos que el daemon marca como `⟦U+…⟧` se resaltan.

### Bandeja «Te necesita» y avisos

- **Te necesita** (barra lateral, con el número de pendientes; también Alt+N): la bandeja del
  daemon (`attention`, ver `docs/nucleo.md`) en su orden. Al elegir un elemento se despliega su
  detalle (redactado) y sus acciones: las opciones de la pregunta, «Aprobar»/«Denegar»,
  «Permitir para esta sesión» si se puede, «Aceptar»/«Rechazar» en las propuestas y en las sugerencias de los bots (#219) y «Abrir chat»
  o «Ver tarea». Un PR listo abre la tarea en su pestaña «PR» (`MergePanel`), donde se aprueba
  el merge. Atajos en la lista: ↑/↓ o j/k, `a` aprobar (la primera opción afirmativa que no
  es la segura), `d` denegar (la respuesta segura de la pregunta), `s` permitir para la sesión,
  `1`–`9` elegir opción, `r` escribir otra respuesta (Esc vuelve), Intro u `o` abrir. Con el
  foco en un botón de una tarjeta, Intro y espacio pulsan ese botón.
- **Descartar y limpiar (#1193)**: cada aviso informativo (error de bot, tarea fallida, poco disco,
  rutina fallando, turno bloqueado, sesión del motor perdida, pasarela) tiene «Descartar»
  (`dismiss_attention`), con el nombre accesible «Descartar: <título>». «Limpiar avisos (N)»
  (`clear_attention`) aparece solo si hay informativos, y N cuenta solo esos: no entran PR listos,
  preguntas, aprobaciones, propuestas, sugerencias ni borradores. «Deshacer» (`restore_attention`)
  devuelve solo lo que quitó esa limpieza; lo descartado a mano sigue fuera. Preguntas y
  aprobaciones no tienen descarte. Las propuestas, sugerencias y borradores conservan «Rechazar» o
  «Descartar» en su tarjeta. Nada desaparece antes de que el daemon lo confirme: con un omabotd
  anterior que no conoce estas peticiones, el aviso se queda y la bandeja dice que hay que
  actualizar omaBOT. Tras quitar un aviso, el foco pasa al siguiente; si no queda ninguno, al
  título «Te necesita».
- **Peticiones de permiso (#760)**: la aprobación elegida dice qué bot pide permiso y para qué
  encargo, y qué hace cada opción ofrecida: «Permitir una vez», «Permitir para esta sesión» (hasta
  reiniciar omaBOT; se revoca en el panel del bot) y «Denegar»; si no admite «para esta sesión»,
  lo dice, y con plazo, cuándo y con qué se resuelve. Tras decidir, un aviso dice el resultado
  («Permitido una vez a…», «Permitido para esta sesión a…», «Denegado a…»). «Ahora mismo» dice
  «espera tu permiso» cuando el encargo espera una aprobación, y sus turnos van en una línea por
  estado: en curso, terminados juntos y cada error aparte.
- **PR listo (#537)** (`PrReadyCard`, lógica en `pr-card.ts`): el seleccionado sale como
  tarjeta destacada, con la mascota del bot, el título de la tarea, `#N`, `rama → base`, el SHA
  corto y «+A −B en N ficheros» (del diff de la tarea, solo si es el de esa cabecera y esa base y
  no hay nada sin confirmar; si no, «sin datos»). Va marcado como «diff local»: de la base se
  comprueba el nombre, no el commit, que `merge_readiness` no da. Debajo van siempre cuatro casillas: CI, revisión,
  conflictos y limitaciones.
  Verde es bien, ámbar atención y rojo bloquea, con un icono de forma distinta y texto para lector. Los
  datos salen de `merge_readiness` (tabla de campos en `docs/nucleo.md`):
  - CI: cuántos trabajos hay («3 de 3 en verde»), cuántos van en rojo o en curso y los omitidos. La tarjeta enseña tres nombres y permite abrir los siguientes; si el daemon tuvo que limitar la lista a 50, lo indica como parcial. Si la forja no da el detalle, muestra «omitidos: sin datos»;
  - revisión: quién, qué dijo y sobre qué SHA. Verde («Revisión ✓») solo con una aprobación de la
    cabecera que se ve. En ámbar, si solo hay comentarios, si es de una versión anterior
    («Versión sin revisar») o si no lo ha revisado nadie; sin saber la versión, «sin datos»;
  - conflictos: verde solo si la forja sabe que no los hay (`conflicts_known`); si no, «sin
    datos». Debajo, si la rama va por detrás de la base y, en GitHub, por cuántos commits: eso
    solo informa, no cambia el color;
  - limitaciones: cuántas declara el apartado «Limitaciones» de la descripción del PR.

  Lo que la forja no da, o no manda un daemon anterior, dice «sin datos», y también todo mientras
  `merge_readiness` sea de otra cabecera que la del aviso (`forHead`). El primer párrafo del resumen del Coordinador queda a la
  vista; el resto y la lista de ficheros, plegados («Ver qué cambia y ficheros» / «Ver menos»).
  Acciones:
  - «Fusionar <sha>» (`approve_merge` con esa cabecera, tras confirmar);
  - «Ver cambios» (pestaña «PR» de la tarea);
  - «Pedir cambios a <bot>» (su chat con el texto empezado);
  - «Abrir en la forja»;
  - «Posponer», que lo deja al final de la bandeja mientras la ventana siga abierta;
  - «Hecho, quitar» (`dismiss_attention`), que lo quita hasta que llegue un commit nuevo
    (desactivado mientras no se conozca la cabecera).

  Los demás PR listos van en una fila compacta con sus chapas de estado y «Revisar». Al abrir una,
  el foco pasa a su tarjeta; al quitar un elemento, al siguiente.
  `merge_readiness` se pide al aparecer cada PR, con cada cabecera nueva y con `merge_changed`;
  nunca en bucle.
- **Aprobaciones explicadas (#341, #554)**: la tarjeta y la bandeja empiezan por lo que quiere
  hacer el bot, seguido del efecto («Solo lee», por ejemplo) y el riesgo. Debajo aparece la tarea
  y, si el motor adjunta una descripción, «Según el bot». Los avisos se ven siempre. «Ver la orden
  exacta» recoge la petición completa redactada, lo que de verdad se ejecuta, lo que toca y por
  qué se pregunta. Empieza cerrado en riesgo bajo y abierto en el resto. «Sin clasificar» exige
  decidir de una en una y no ofrece una regla ni una concesión.
- Si omaBOT no reconoce la orden, la tarjeta sale igualmente. En **Ajustes → Modelos auxiliares** se puede
  apagar la explicación orientativa. Si está encendida, envía al motor utilitario indicado solo
  el texto redactado de la orden. La frase puede llegar hasta 30 s después, marcada como «Explicación de IA,
  orientativa». No altera la decisión. Si se responde antes, se cancela. Si no hay explicación, la tarjeta lo dice.
  Si el bot adjuntó su propia descripción, esa frase abre la tarjeta, marcada «Lo dice el bot;
  omaBOT no lo ha comprobado», y no se llama al modelo auxiliar. Si
  la escribió en inglés, el modelo auxiliar la explica en español.
- En terminal, `omabot questions --orden-exacta` también muestra el detalle de riesgo bajo.
  Telegram lo pliega para las tarjetas que ya podían responderse allí. Las demás conservan
  el aviso de abrir la app, sin revelar el detalle fuera de ella.
- **Aprobar las N (#345)**: las aprobaciones pendientes iguales (misma acción y alcance, de uno
  o varios bots) salen en un solo elemento con «×N» y los botones «Aprobar las N» y «Denegar
  las N» (también `a` y `d`). Si alguna es protegida, con caracteres ocultos, de un turno
  contaminado, envuelta u opaca o de riesgo alto, solo se deniegan juntas: se aprueban de una en
  una («Aprobar esta»), y el daemon lo impide aunque se pida. En el chat, una petición con regla sugerida ofrece además
  «Permitir siempre `Bash(cargo test:*)` en este bot» junto a «Siempre, solo esta petición
  exacta».
- **Borradores (#346)**: lo que un bot publicaría con tu cuenta sin que lo pidieras (una issue
  o una revisión de un PR ajeno, desde una rutina o un suceso) sale como «Borrador» con su
  título y su texto editables; «Enviar» publica exactamente lo que hay en el editor y
  «Descartar» lo tira. Si la forja falla, se queda con el error para reintentar.
- **No leídos**: un globo azul en cada canal y en cada bot (su directo; el principal, `#general`)
  con los mensajes de bots sin leer. La marca vive en el daemon y es la misma en todos los
  clientes: al mirar un canal con la ventana enfocada, la app lo marca como leído
  (`mark_read`).
- **En vivo**: `attention_changed` hace que la app vuelva a pedir la bandeja (agrupando ráfagas).
- **Avisos de escritorio (#93)**: cuando aparece algo nuevo en la bandeja y la ventana no está
  enfocada o está en un workspace oculto, la app manda un aviso con `notify-send` (comando
  `notify` de `notify.rs`; en Omarchy lo pinta mako, que decide el «no molestar» con sus modos).
  Como mucho uno cada 15 s: lo que llega entre medias sale agrupado («3 cosas te necesitan»).
  El texto viene redactado del daemon y el lado Rust lo deja en una línea, escapa el marcado y
  lo recorta (80 caracteres el título, 240 el cuerpo). Pulsar el aviso o su botón «Abrir»
  enfoca la ventana y abre el chat si hay un solo canal de destino; si no, abre la bandeja.
  Se apagan del todo o por tipo
  (aprobaciones, preguntas, PR listos, errores de bots, tareas fallidas, borradores, propuestas, sugerencias) en «Avisos»
  de la bandeja; los ajustes son de este equipo (`localStorage`). Por defecto, todo salvo
  propuestas y sugerencias.
  Una rutina con horario que publica un mensaje también avisa («Mensajes programados»), con lo
  que ha escrito el bot, aunque la ventana esté enfocada en otro sitio; no avisa si ya se está
  mirando ese chat, si responde sin novedades o si la lanzó un suceso o «Ejecutar ahora». Se
  vuelve a mirar al salir de la cola de 15 s. La app de escritorio tiene que estar abierta: la
  versión web no manda avisos.
- Código: `InboxView.svelte`, `inbox.ts` (avisos, limitador y respuestas de los atajos; sus
  pruebas en `tests/inbox.test.ts`, `npm run test:unit`) y `src-tauri/src/notify.rs`.
- **Peticiones de secreto (#340)**: la pregunta de `secret_request` sale en el chat
  (`QuestionCard`) y en la bandeja (origen `secret_request`, «· secreto») con un campo
  enmascarado (`SecretField.svelte`, `type=password`, sin autocompletar) en vez de opciones y
  respuesta libre: «Guardar en el llavero» manda `provide_secret` y «No dárselo» responde «No».
  El chat rápido no la responde: solo avisa («te pide el secreto `$NOMBRE`») con «Abrir en la
  app», para que nunca haya dos campos que puedan enviar el mismo secreto.
  El valor no se guarda en el store ni en ningún otro sitio de la app. Los secretos de cada bot
  se ven y se revocan en la pestaña «Secretos» de su editor (`SecretsTab.svelte`), que también
  ofrece darle la capacidad «Pedir secretos».
- **Turnos sin respuesta (#360)**: el aviso de sistema «El turno de X terminó sin respuesta: …»
  ocupa el sitio de la respuesta (mismo id) y lleva «Reintentar» (`retry_turn`), igual que la
  burbuja que falla en vivo.

### Ajustes (#449)

Abre el engranaje del pie de la barra lateral, pulsa Ctrl+, o elige «Abrir Ajustes» en la paleta.

En **General → Retomar la guía** puedes revisar el motor y la mascota del bot
principal y volver a su conversación. La guía no vuelve a pedir credenciales
ni modifica la configuración existente. Si quieres cambiar algo, utiliza los
enlaces a los ajustes de modelos o del bot.

En una instalación nueva, la guía explica que omaBOT es un equipo de asistentes
y empieza por el motor de tu bot principal. El catálogo muestra cada motor y su estado tal
como lo informa el daemon. Si detecta el instalador de Omarchy, ofrece
`omarchy-install-ai-cli claude`, `omarchy-install-ai-cli codex` o
`omarchy-install-ai-cli grok`, según el motor. Si no, sugiere npm para Claude Code y
Codex cuando puede instalar sin permisos de administrador, o el instalador oficial del
proveedor cuando hay `curl`. Sin ninguna de esas herramientas explica qué instalar antes
y enlaza los pasos del proveedor. omaBOT copia la orden, pero no la ejecuta.

Si falta iniciar sesión, pulsa **Copiar orden de inicio de sesión** en la ficha
del motor. Abre la aplicación **Terminal**, pega la orden y pulsa **Intro**.
Por ejemplo, Claude Code usa `claude auth login` y Codex usa `codex login`.
En Hermes, pulsa **Copiar orden de configuración** y ejecuta `hermes setup`
en la terminal para elegir y configurar tu proveedor.
Sigue los pasos que aparezcan en la terminal o el navegador. Cuando termines,
vuelve a omaBOT y pulsa **Volver a comprobar**. El resultado aparece junto al
botón. Si el motor ya se puede elegir, selecciónalo para seguir. Para algunos
motores la guía solo puede confirmar que están instalados, no que la sesión esté
iniciada. Grok (`grok login`) y Hermes pueden elegirse con ese aviso tras
verificar la CLI. Si la sonda no acaba a tiempo, el motor sigue «Sin probar»
y hay que volver a comprobarlo. Para un motor que pide clave, la guía la guarda en el llavero y no
continúa si la respuesta del daemon informa un error.
Si se pierde la respuesta, el campo queda bloqueado. **Comprobar guardado**
consulta el recibo del intento sin reenviar la clave. Sin recibo, **Cambiar la
clave** descarta el intento y permite editar el campo y guardar de nuevo.
También puedes salir en esta ventana sin confirmar el guardado. Ni la clave ni
el intento forman parte del progreso de la guía.

En el último paso le pones nombre a tu bot principal y eliges su forma. El campo empieza
vacío, con cuatro ideas que puedes renovar y «Sorpréndeme»; hasta entonces la guía habla de
«tu asistente». Vale una línea de hasta 40 caracteres, con tildes, espacios o emoji, que no
sea la de otro bot ni `@todos`. Se guarda junto con el motor al pulsar «Abrir el chat», sin
tocar nada más de su ficha. Si saltas la guía, conserva el nombre con el que se siembra,
Coordi, y quien ya tenía su bot no nota nada.
Si cierras la guía en el paso del equipo y vuelves atrás, «Abrir el chat» guarda solo lo que
cambies entonces; si no se puede, lo dice junto al campo y no sigue.

Después de guardar el motor y elegir la mascota, puedes añadir una propuesta de
Asistente personal, Redactor o Investigador con un clic. Programador queda como
alternativa explícita para quien quiera trabajar en código. La propuesta usa la
plantilla del daemon, el motor elegido para el principal y sus capacidades; puedes
cambiar nombre, motor y permisos en el editor después. Antes de crear se vuelve
a consultar el equipo y se muestran las plantillas o nombres que ya existan. La
app no puede hacer atómica la comprobación por plantilla entre varias ventanas;
el daemon necesita una operación idempotente para cubrir esa carrera. El equipo
se guarda en el daemon y sigue ahí al cerrar la app.

**Conecta una forja** es opcional, antes o después de añadir compañeros. Puedes
omitirlo con **Continuar al chat**. El formulario es el mismo de Complementos:
guarda el token en el llavero y lo retira del campo al enviarlo. Conectar una
forja no concede permisos a ningún bot.

En el chat de tu bot principal hay tres encargos de ejemplo que no requieren repositorio:
pedir una explicación con ejemplo, investigar una forma de organizar la semana
y redactar un mensaje para el equipo. Al elegir uno se envía como mensaje;
mientras trabaja se muestra el estado del turno y la respuesta aparece en esa
conversación.

Si falta el daemon, el chat explica que omaBOT aún no puede responder y ofrece
copiar `"$HOME/.local/bin/omabot" service install` y
`"$HOME/.local/bin/omabot" service enable --ahora`. Llevan la ruta completa para
que funcionen aunque la terminal aún no tenga `~/.local/bin` en `PATH`. La conexión
se recupera automáticamente al arrancar el servicio. **Comprobar conexión**
vuelve a consultar su estado; no sustituye al reintento automático del puente.

#### Comprobación manual de pantallas del primer arranque

La captura de ventanas Tauri no está disponible en este entorno. Para comprobar
visualmente cada paso, abre la app en estas situaciones y verifica lo siguiente:

1. **Primera apertura:** sin cambios previos, debe verse qué es omaBOT y el
   siguiente paso, elegir un motor.
2. **Motor:** en un Omarchy limpio, la orden de instalación de Claude Code
   debe ser `omarchy-install-ai-cli claude`. Tras instalar, vuelve a omaBOT y
   pulsa **Volver a comprobar**. El foco debe seguir en el botón y el resultado
   debe indicar que Claude Code está instalado y falta iniciar sesión. Copia
   `claude auth login` desde su ficha, inicia sesión y repite la comprobación.
   Ahora debe aparecer que Claude Code ya se puede elegir. La sesión personal
   detectada no confirma la del bot. Un diagnóstico inconcluso muestra «Sin probar».
   Si el llavero rechaza el guardado, el campo conserva la clave y permite
   reintentar. Si se pierde la respuesta, el campo queda bloqueado y **Comprobar
   guardado** consulta el recibo sin reenviar. Sin recibo, comprueba que puedes
   editar y guardar de nuevo o salir sin declarar éxito. Si el daemon confirma
   que guardó la clave, el campo se limpia aunque el motor siga sin probar.
3. **Equipo:** añade Asistente personal, Redactor o Investigador con un clic.
   Debe aparecer una sola vez, con «Ya está en tu equipo». Se debe poder
   continuar al chat o volver atrás. Reabre la guía y comprueba que el bot
   sigue ahí sin crear otra copia.
4. **Forja:** abre **Conecta una forja**, vuelve al equipo o continúa al chat sin
   conectarla.
5. **Primer encargo:** elige uno de los tres ejemplos; debe verse el turno en
   curso y luego la respuesta en el chat.
6. **Daemon detenido:** abre el chat sin el servicio; deben verse las órdenes y
   **Comprobar conexión**. Arranca el servicio y comprueba que el chat se
   recupera automáticamente.

**Configurar equipo** también es opcional. Muestra propuestas generales y una
alternativa de Programador, con el motor sugerido, las capacidades del catálogo
y el modo global de permisos.
Si el nombre o la plantilla ya están en uso, muestra el bot existente y su
configuración actual. Para un miembro que falte, abre el editor habitual con
su plantilla seleccionada. Desde el primer arranque, **Añadir al equipo** crea
la propuesta directamente; **Cambiar la propuesta** abre el editor. No se asignan
permisos adicionales a los que declara la plantilla.

**Pie de la barra lateral (#522).** Junto al engranaje, una línea de estado de una sola
línea con lo más importante ahora mismo. Si aplican varias cosas, manda la primera de esta
lista (color y destino al pulsar), se nombra también la segunda con su cantidad («2 preguntas
pendientes · 1 bot trabajando») y el resto se cuenta como «N más» (todas, en el tooltip):

1. Conexión: «Conectando con omabotd…» o «Sin conexión · reintento en N s» (no es pulsable).
2. Lo que impide trabajar: motor sin sesión (→ «Te necesita»), pasarela desconectada
   (→ Pasarelas) y poco espacio en disco (→ Sistema).
3. Errores de bots o tareas por revisar (→ «Te necesita»).
4. Preguntas y aprobaciones pendientes, y el resto de «Te necesita» (→ «Te necesita»).
5. Bots trabajando (→ Tareas).
6. En calma: «Conectado · N tareas abiertas» (→ Tareas) o «Conectado · todo en calma»
   (→ Ajustes). Hasta que llega la foto de las pasarelas (`gateway_status`, al conectar y
   al reconectar) dice solo «Conectado»: sin ella, no haber visto errores no es calma. Al
   perder la conexión se olvida el estado de las pasarelas; tras reconectar solo cuentan
   la foto nueva y los `gateway_changed` de la conexión nueva.

La versión del daemon y el motor por defecto van en el tooltip de la línea.
El índice agrupa los ajustes en General, Bots y permisos, Pasarelas, Motores, Privacidad y
seguridad y Avanzado. La búsqueda filtra las entradas por nombre, sección y palabras clave.

| Acceso anterior | Destino en Ajustes |
| --- | --- |
| Nuevo · [Traer un agente](traer-agentes.md) | Bots y permisos → Traer un agente |
| Menú · Plantillas compartidas | Bots y permisos → Plantillas compartidas |
| Menú · Sobre ti | General → Sobre ti |
| Menú · Modelos | Motores → Modelos |
| Menú · Uso | Motores → Uso |
| Menú · Sistema | Avanzado → Sistema |
| Menú · Complementos | Avanzado → Complementos |
| Menú · Bóveda | Privacidad y seguridad → Bóveda |
| Menú · Pasarelas | Pasarelas |
| Barra lateral · Nuevo agente y lápiz del bot. Cabecera del chat · Editar | Bots y permisos → Nuevo agente o nombre del bot |
| Barra lateral · Nuevo canal y lápiz del canal. Cabecera del canal · Ajustes | General → Nuevo canal o nombre del canal |
| Cabecera del chat · Compactación · Umbral automático | Avanzado → Compactación de contexto, por agente |

La cabecera del chat es una fila de iconos: «Nueva conversación» (pide confirmar), «Ficheros»,
«Páginas», «Posponer» y «Abrir en la terminal». Cada uno dice qué hace al pasar el ratón o al
llegar con el teclado. El medidor de contexto abre el detalle, la caché y «Compactar ahora».
«Deshacer» sigue en el aviso de
compactación del chat. Las propuestas pendientes de bots mantienen el acceso directo
desde la barra lateral.

### Carril, equipo y canales (#545)

El carril lateral abre Conversaciones, Te necesita, Tareas, Rutinas, las
páginas del canal actual y Ajustes. Se recorre con Tab y se activa con Intro
o Espacio. Rutinas abre la paleta filtrada y conserva la navegación a la
conversación de su bot. Ctrl+K sigue abriendo la paleta completa, Ctrl+1–9
los bots, Alt+N la bandeja y Ctrl+, Ajustes.

El equipo reúne al bot principal y al resto, con su papel y estado real.
El anillo indica los pasos completados solo si el motor ha publicado un
plan para el turno. Si no hay plan, distingue el estado sin estimar un
porcentaje. Todas las mascotas pequeñas del carril lateral quedan quietas.
Los canales muestran un racimo de participantes y los mensajes sin leer.
En la cabecera del canal, el racimo se despliega con Tab e Intro o Espacio
para consultar los nombres y los estados de todos sus miembros.
La vista previa se alimenta del historial reciente y los mensajes recibidos,
sin sondeo. Si falla la lectura inicial, abrir el canal vuelve a pedir el
historial. Pospuestos y archivados y la línea de estado siguen en la columna.

### Chat centrado (#545)

El hilo y el compositor comparten una columna de unos 640 px. Las líneas
grises informativas se despliegan para ver el aviso entero, seguir enlaces o
abrir la tarea. Los errores y avisos que requieren actuar quedan visibles.
Las delegaciones se muestran en General y en los chats directos
de sus participantes a partir de los eventos recibidos por la app. El
protocolo no indica el canal de una delegación y no se atribuye a un grupo.

«Esperando respuestas» cuenta las respuestas pendientes de este chat y su
cola para los bots que siguen en el canal. «Orientar» se ofrece si el daemon
lo anuncia y hay un único turno esperado en un chat sin respuesta de grupo.
Enfoca la entrada si falta texto. Si hay una indicación escrita, la envía
solo a ese bot y turno. Si el turno acaba, cambia o el motor no admite la
indicación, muestra el error y conserva el borrador sin encolar nada.

### Paleta Ctrl+K, búsqueda y atajos (#129, #130)

- **Paleta (Ctrl+K, o «Buscar o ir a…» en la barra)**: un cuadro que filtra mientras escribes,
  sin tildes ni mayúsculas y con coincidencias aproximadas (las iniciales valen: «nt» →
  «Nueva tarea»), y agrupa por **Bots** (con su Ctrl+N, primero los que tienen mensajes sin
  leer), **Canales**, **Acciones** (Te necesita, Tareas, nuevo agente o canal, parar al bot
  ocupado, abrir su terminal, atajos), **Ajustes** (Abrir Ajustes, accesos directos a sus pantallas, ajustes y
  memoria de cada bot, ajustes de cada canal) y **Rutinas** (`list_routines`; abre el chat de
  su bot). Con dos letras o más busca además **en las conversaciones, la memoria y las
  tareas** (`search`, FTS5 en el daemon, ver `docs/nucleo.md`): cada resultado con dónde,
  quién, cuándo y el fragmento con las coincidencias resaltadas. Al elegir un mensaje se abre
  su canal, se carga el tramo donde está si es más antiguo que el historial
  (`list_messages_around`) y se centra y resalta un momento. Una entrada de memoria abre la
  pestaña «Memoria» del bot; una tarea, el tablero en ella; una **skill** de la biblioteca
  (#412; busca en su nombre, su descripción y su SKILL.md), su ficha con el procedimiento
  (`get_skill`). ↑/↓ o Ctrl+P/Ctrl+N para moverse,
  Intro para abrir, Esc para cerrar. Las letras sueltas solo valen en el nombre, y no salen si hay
  resultados que contienen lo buscado. «Parar todo» y «Parar a…» preguntan antes (#1668). `"frase exacta"` y `-palabra` también valen.
- **Atajos globales**: Ctrl+K paleta; Ctrl+1 … Ctrl+9 el bot N en el orden de la barra (el
  principal y luego el equipo; el número sale en el aviso de cada bot); Ctrl+/ (o `?` fuera
  de un campo de texto) la hoja de atajos; Alt+N «Te necesita». Ninguno usa Super, que es de
  Hyprland. En la distribución española «/» va con Mayús, así que Ctrl+Mayús+7 también abre
  la hoja.
- Código: `CommandPalette.svelte`, `ShortcutsHelp.svelte`, `palette.ts` (orden aproximado,
  atajos y la hoja; sus pruebas en `tests/palette.test.ts`) y `store.jumpToMessage`.

### Chat rápido, atajo de Hyprland y enlaces `omabot://` (#94, #387)

- **Chat rápido**: una ventana pequeña (600×440), sin bordes y por encima de las demás para
  hablar con el Coordinador sin cambiar de workspace. Enseña su mascota con el estado en
  directo, los últimos mensajes del canal y la respuesta según llega. Intro envía (si el bot
  está ocupado, a la cola); Mayús+Intro, salto de línea; el botón con el nombre del otro bot (el último
  con el que hablaste en la app, si es otro) cambia de destinatario, también con el teclado
  (Tab hasta él e Intro o Espacio); Tab y Mayús+Tab solo mueven el foco; **Ctrl+O** o «Abrir en la app» esconde el chat rápido
  y abre esa conversación en la ventana principal; **Esc**, perder el foco o Super+W lo
  esconden. Esconderlo no corta nada: la respuesta sigue y queda en el canal.
- **Abrirlo**: `omabot rapido` lo abre o, si ya está delante, lo cierra. Si la app no está
  abierta, la arranca (`omabot-desktop`, o el programa de `$OMABOT_DESKTOP`). Con texto,
  `omabot rapido [--bot BOT] TEXTO…` muestra una vista previa sin enviarla.
- **Una sola app**: la app escucha en un socket propio (`omabot-app.sock`, junto al del
  daemon, 0600; `OMABOT_APP_SOCKET` lo cambia). `omabot rapido`, `omabot abrir` y un segundo
  arranque de la app le pasan por ahí el enlace y no abren otra: lanzar la app otra vez
  enfoca la que hay. Cerrar la ventana principal cierra la app entera.
- **Navegación**: `omabot://rapido`, `omabot://abrir`, `omabot://bot/<id o nombre>`,
  `omabot://chat/<id o nombre>` y `omabot://tarea/<id o id corto>` (también `task`) solo abren
  la vista indicada. Al pulsar «Abrir» en un aviso de escritorio, se usa el mismo destino de
  chat si el aviso apunta a un solo canal. Los avisos sin canal o de varios canales llevan
  a la bandeja «Te necesita».
- **Confirmación**: `omabot://prompt?text=…&bot=…` muestra el texto y su destinatario sin tocar
  el borrador. Solo el botón «Confirmar y enviar» ejecuta el envío. Intro en el compositor no
  confirma el enlace. «Descartar enlace» o Esc vuelven al borrador. Si el destinatario
  solicitado no existe, el envío queda deshabilitado. `AppLink::parse` rechaza destinos
  desconocidos, ids con algo que no sea letras, números, `-`, `_` o `.` (64 como mucho),
  textos de más de 2000 caracteres y caracteres invisibles o de control de dirección.
- **Instalar el lanzador**: con Python 3.11 o posterior y `omabot-desktop` en el PATH,
  ejecuta `bash packaging/desktop/install-links.sh`. Instala el lanzador y los iconos en
  `applications/` e `icons/hicolor/` bajo `XDG_DATA_HOME` (por defecto, `~/.local/share`).
  Puedes repetirlo. Si encuentra un archivo ajeno o modificado en un destino, avisa y no
  lo sobrescribe. Si ya tenías una copia del guion anterior, no la adopta automáticamente.
  Los destinos y el registro deben estar en el mismo sistema de archivos. El guion resuelve
  una vez la raíz `XDG_DATA_HOME`, aunque esté enlazada, y no sigue enlaces por debajo.
  Si se interrumpe la publicación, repite el comando. Si un cambio concurrente impide devolver un archivo
  ajeno a su ruta, el guion avisa y lo conserva como `capturado` en el subdirectorio
  correspondiente de `omabot/desktop-install-v2/` bajo `XDG_DATA_HOME`.
  Si se detiene por una operación interrumpida, no reintentes la retirada sin más: ejecuta
  `bash packaging/desktop/install-links.sh --recover` desde la raíz del repositorio. El
  ayudante muestra qué puede restaurar y pide confirmación; si deja una ruta para revisión
  manual, resuélvela y vuelve a iniciar la retirada para crear un plan nuevo.
- **Comprobarlo en Omarchy**: abre el lanzador, busca «omaBOT», comprueba el icono e
  inicia la app. La ventana principal debe titularse «omaBOT». Esta comprobación requiere
  una sesión gráfica.
- **Registrar el esquema**: tanto el lanzador manual como los paquetes `.deb` y `.rpm`
  anuncian `x-scheme-handler/omabot`. El guion no cambia tu aplicación predeterminada.
  Consulta la que usa tu sesión con `xdg-mime query default x-scheme-handler/omabot`.
  Si quieres elegir omaBOT, ejecuta `xdg-mime default omabot.desktop x-scheme-handler/omabot`.
  `omabot doctor` comprueba la asociación predeterminada desde una sesión gráfica y avisa
  sin marcar un fallo crítico si no está registrada.
- **Retirar el lanzador**: ejecuta `bash packaging/desktop/install-links.sh --uninstall`.
  Solo retira los archivos que instaló y que no han cambiado. No cambia las preferencias
  del escritorio. Si elegiste manualmente una aplicación predeterminada, revísala aparte.

#### Tapar y descartar una imagen en el chat rápido

1. Abre «omaBOT rápido» con tu atajo habitual para `omabot rapido` (Super+B si
   usas el ejemplo de abajo). El atajo solo abre el chat. La captura directa
   de una ventana o región sigue pendiente.
2. Escribe tu pregunta y pulsa «Añadir captura». En «Elegir imagen de una región
   o ventana», selecciona un archivo que ya tengas. Desde que abres el panel,
   «Enviar» queda desactivado e Intro en el campo de texto tampoco envía.
3. Arrastra sobre la vista previa y suelta para cubrir la zona con un rectángulo
   negro opaco. Puedes tapar más zonas. Para empezar de nuevo, vuelve a elegir
   el archivo, porque los trazos no se pueden deshacer.
4. Pulsa «Descartar captura». La vista previa desaparece y puedes enviar solo
   el texto. Si ocultas el chat con Esc mientras la imagen sigue pendiente,
   también se descarta. Al volver a abrirlo con el atajo, se conserva el borrador
   de texto sin la imagen.

El chat rápido procesa la imagen en memoria. No modifica el archivo original,
no guarda una copia ni permite enviar la imagen, incluso después de taparla.

**Comprobación sin capturar la pantalla.** Usa un PNG sintético con dos figuras
de colores y escribe «Borrador». Tapa una figura y comprueba que la otra sigue
visible y que Intro en el campo de texto no envía nada. Descarta la imagen y
comprueba que sigue «Borrador». Pulsa de nuevo «Añadir captura», elige el mismo
PNG y comprueba que aparecen ambas figuras. Pulsa **Esc una sola vez** y espera
a que se oculte la ventana. Si el bot está ocupado, tarda 1,5 segundos en ocultarse.
Pulsar Esc otra vez durante ese intervalo solicita parar al bot y sus encargos.
Reabre el chat con el atajo. Debe quedar «Borrador» sin vista previa.

#### Atajo de Hyprland

omaBOT no toca tu configuración: añade tú el atajo. Comprueba con `hyprctl binds` que
Super+B esté libre. Los ejemplos Lua de esta sección requieren Hyprland 0.55 o posterior
con configuración Lua y una instalación de Omarchy que cargue los helpers `o.bind` y
`o.window`. No son parte de Hyprland. Como referencia, consulta los
[helpers de Omarchy en la rama `quattro`](https://github.com/omacom/omarchy/blob/quattro/default/hypr/helpers.lua).
Si tu configuración carga `~/.config/hypr/bindings.lua`, añade allí:

```lua
o.bind("SUPER + B", "omaBOT rápido", "omabot rapido")
```

Con la configuración clásica (`hyprland.conf`):

```ini
bind = SUPER, B, exec, omabot rapido
```

La ventana pide un tamaño fijo, pero otra regla puede imponerle el tamaño y el sitio.
Para fijarlos (y, con `pin`, que se vea en todos los workspaces), usa la clase `omabot` y
el título exacto `omaBOT rápido`. En Omarchy con Lua, el ejemplo para el fichero local
de reglas (`~/.config/hypr/windows.lua` si tu configuración lo carga) es:

```lua
o.window({ class = "^omabot$", title = "^omaBOT rápido$" }, { float = true, center = true, size = "600 440", pin = true })
```

Si usas Hyprlang con reglas `match:` (Hyprland 0.53–0.54), el equivalente es:

```ini
windowrule {
    name = omabot-quick
    match:class = ^omabot$
    match:title = ^omaBOT rápido$
    float = on
    center = on
    size = 600 440
    pin = on
}
```

La sintaxis siguiente es **solo para versiones antiguas** con reglas `class:` y `title:`
(hasta Hyprland 0.52). No la copies a una configuración Lua ni la mezcles con `match:`:

```ini
windowrule = float, class:^(omabot)$, title:^(omaBOT rápido)$
windowrule = center, class:^(omabot)$, title:^(omaBOT rápido)$
windowrule = size 600 440, class:^(omabot)$, title:^(omaBOT rápido)$
windowrule = pin, class:^(omabot)$, title:^(omaBOT rápido)$
```

Al abrirse, la app pide el foco con GTK y, en Hyprland, se lo pide también al compositor por
su socket, y antes trae la ventana al workspace activo (Hyprland puede abrirla en el
workspace donde se lanzó la app): `hl.dsp.window.move` y `hl.dsp.focus` en Hyprland con
configuración Lua, `movetoworkspacesilent` y `focuswindow` en los anteriores.

#### Ventana principal como flotante o scratchpad

En Wayland, el arranque Linux fija el nombre GTK a `omabot` antes de iniciar Tauri, tanto
en desarrollo como en el binario empaquetado. El lanzador también declara
`StartupWMClass=omabot`, pero ese campo no configura la clase del compositor. La principal
tiene título `omaBOT` y el chat rápido, `omaBOT rápido`. Combina clase y título exactos
para que la regla de la principal no capture el chat rápido.

En **Omarchy con Hyprland 0.55+ y el helper Lua `o.window` cargado**, prueba esta
regla en el fichero local de ventanas:

```lua
o.window({ class = "^omabot$", title = "^omaBOT$" }, {
    float = true,
    size = "1100 720",
    workspace = "special:omabot silent",
})
```

Para mostrar u ocultar el workspace especial, añade a tu fichero local de atajos
(`~/.config/hypr/bindings.lua` si está cargado) un atajo libre, por ejemplo:

```lua
hl.bind("SUPER + SHIFT + O", hl.dsp.workspace.toggle_special("omabot"))
```

Son ejemplos para contrastar con tu versión de Omarchy y Hyprland, en particular
el dispatcher Lua. Si usas **Hyprlang con `match:`**, añade al fichero de reglas y
atajos que cargue tu `hyprland.conf`:

```ini
windowrule {
    name = omabot-main
    match:class = ^omabot$
    match:title = ^omaBOT$
    float = on
    size = 1100 720
    workspace = special:omabot silent
}
bind = SUPER SHIFT, O, togglespecialworkspace, omabot
```

En **Hyprlang antiguo**, sustituye el bloque de reglas anterior por estas líneas y
mantén el mismo `bind`:

```ini
windowrule = float, class:^omabot$, title:^omaBOT$
windowrule = size 1100 720, class:^omabot$, title:^omaBOT$
windowrule = workspace special:omabot silent, class:^omabot$, title:^omaBOT$
```

Para activar las reglas, elige un solo formato según tu configuración y comprueba
primero `hyprctl version` y que el atajo esté libre con `hyprctl binds`. Guarda los
cambios, ejecuta `hyprctl reload` y revisa `hyprctl configerrors`. Cierra y vuelve a
abrir omaBOT para aplicar las reglas de apertura. Pulsa el atajo para mostrar y
ocultar el scratchpad. Si solo quieres la ventana flotante, omite la línea de
`workspace` y el atajo. Para quitar la personalización, elimina las reglas y el
atajo añadidos, recarga y vuelve a abrir la app en un workspace normal.

**Verificación de las reglas de ventana (#95, pendiente).** Por lectura del código,
ambos modos de arranque fijan el nombre GTK a `omabot` y las ventanas tienen títulos
distintos. La clase que observa el compositor y el comportamiento de las reglas
y los atajos quedan por confirmar en una sesión real.

1. Repite los pasos con la app empaquetada (desde su lanzador) y en desarrollo
   (con `scripts/dev.sh` y `eval "$(scripts/dev.sh env)"`). Usa una sola instancia
   a la vez. Sin las reglas añadidas, abre la principal y después `omabot rapido`.
   Ejecuta `hyprctl clients` con ambas abiertas. Para cada ventana comprueba
   `initialClass: omabot` y el `initialTitle` correspondiente (`omaBOT` o
   `omaBOT rápido`).
2. Activa las reglas, recarga y vuelve a abrir la app. Muestra el scratchpad con
   el atajo. Con `hyprctl clients` comprueba en la principal `floating: 1`,
   tamaño aproximado de 1100 × 720 y workspace `special:omabot`. Pulsa otra vez
   el atajo para ocultarlo.
3. Desde un workspace normal, abre la rápida. Comprueba que `hyprctl clients`
   la muestra flotante, con tamaño aproximado de 600 × 440 y en el workspace
   activo, no en `special:omabot`. Si al lanzar la consulta pierde el foco y se
   oculta, ejecuta `omabot rapido; sleep 1; hyprctl clients` desde el terminal.
4. Quita las reglas y el atajo añadidos, recarga y relanza la principal desde un
   workspace normal. Con `hyprctl clients` comprueba que no vuelve a
   `special:omabot`.

**Prueba funcional del chat rápido** (con `scripts/dev.sh` y `eval "$(scripts/dev.sh env)"`, que apunta la CLI
al daemon y a la app de desarrollo):

1. `omabot rapido`: sale el chat rápido centrado con la mascota del Coordinador. Escribe y
   pulsa Intro: la respuesta llega en directo y la mascota cambia de estado.
2. `omabot rapido` otra vez con el chat delante: se esconde. Otra vez: vuelve con la
   conversación. Esc y hacer clic en otra ventana también lo esconden.
3. Abre en la app el chat de otro bot, vuelve al chat rápido, escribe un borrador y pulsa Tab:
   el foco avanza sin cambiar de bot ni borrar el texto. Activa el botón con el nombre de
   ese bot (Intro o Espacio): habla con él.
   Ctrl+O lo abre en la ventana principal.
4. Escribe un borrador y abre `omabot abrir 'omabot://prompt?text=hola%20Coordi'`. Comprueba
   que se ve la vista previa y que Intro sin enfocar el botón no envía. Descarta y verifica
   que el borrador sigue. Repite con «Confirmar y enviar» y verifica que llega un solo mensaje.
5. `omabot abrir 'omabot://prompt?text=a%E2%80%AEb'` y `omabot abrir omabot://borrar`:
   error, no se abre nada.
6. `omabot abrir omabot://bot/<nombre>` y `omabot abrir omabot://tarea/<id corto>`: la
   ventana principal se enfoca en ese chat o en esa tarea.
7. `omabot abrir omabot://chat/general` abre #general. Con dos canales y la app sin foco,
   provoca un aviso de uno de ellos y pulsa «Abrir»: debe abrir ese canal, no el otro.
   Con el esquema registrado, prueba también `xdg-open 'omabot://chat/general'`.
8. Con la app abierta, lanza `omabot-desktop` otra vez: no sale otra ventana, se enfoca la
   que había.

Código: `QuickChat.svelte`, `quick.ts` (pruebas en `tests/quick.test.ts`), `src-tauri/src/quick.rs`,
`src-tauri/src/applink.rs`, `crates/omabot-proto/src/links.rs` (enlaces y paso al socket, con
sus pruebas) y `crates/omabot-cli/src/app.rs`.

### Mascotas

Sistema de mascotas (#544): forma × color × estilo × ojos, en SVG plano y sin dependencias.
16 formas (`mascotArt.ts`, viewBox 100×100, cada una con el centro de sus ojos), 16 colores
(`mascotPalette.ts`, un solo sitio, con test de contraste sobre las tres pieles), 3 estilos
(trazo: contorno y ojos en el color, relleno al 10 %; mixto: igual, con relleno al 35 %;
sólido: relleno pleno y ojos oscuros), 5 ojos y mirada al frente o de lado. Los ojos pasan
3:1 sobre su relleno en las tres pieles (hay test). Sin boca ni mofletes: la
expresión está en los ojos y el movimiento. Los valores de #117 se traducen al leer (ver
`docs/nucleo.md`, «Mascota»). Cada bot puede guardar su mascota (`Bot.mascot`); si no tiene,
sale de su plantilla o de `mascot_seed`. El estado sigue a `bot_state_changed`:

- **Reposo**: respira y parpadea; cada bot con su desfase (`mascot_seed`).
- **Trabajando**: un destello recorre el contorno. **Pensando**: mira arriba y a los lados.
- **Espera tu ok**: late despacio, ojos redondos. **Error** y **bloqueado**: ceño.
- **Durmiendo**: ojos cerrados, respira más lento. **Celebrando**: ojos contentos y un salto.
- **Puntero**: desde 32 px, los ojos miran hacia él (hasta ~400 px; `gaze.ts`, un único
  `pointermove` por fotograma, y solo con mascotas visibles y la ventana activa). Al pulsarla se aplasta y cambia
  de expresión un momento.
- A 16–24 px los ojos se agrandan para que se sigan leyendo.

Rendimiento:

- **Una sola animación CSS por mascota** (en `.m`): mueve propiedades registradas (`--by`,
  `--blink`, `--ex`…) que heredan el cuerpo y los ojos. Va en pausa.
- **Reloj propio a 24 fps** (`anim.ts`): un único temporizador avanza esas animaciones con
  `currentTime`. En GTK3, cada fotograma de WebKit cuesta bastante CPU en el proceso de la app.
- **Movimiento reducido** (`mascotLife.ts`): sin animación, sin mirada y sin reacción al
  pulsarla. Vale en caliente, sin volver a montar la mascota.
- **Solo a la vista** (`visible.ts`): una mascota fuera de la vista, por desplazamiento o en
  algo plegado, sale del reloj y deja de mirar al puntero. Sin ninguna visible no queda
  temporizador, fotograma ni escucha, tampoco el de la reacción al pulsarla (hay test en `tests/mascotLife.test.ts`).
- **Pausa con la ventana oculta**: WebKitGTK sigue animando aunque la ventana esté en otro
  workspace. `hypr.rs` escucha los eventos de Hyprland y la UI para el reloj y las animaciones
  CSS cuando la ventana no está en ningún workspace visible.

Medir la CPU (#110): anota durante un minuto el uso de `omabot-desktop` y de
`WebKitWebProcess` (`top -d 5`) en cada caso. Las mascotas de la barra lateral están quietas
(`still`); las que se mueven se ven, por ejemplo, en la galería de «Nuevo agente».

1. Galería a la vista, con cinco mascotas o más, sin tocar el ratón.
2. Lo mismo, moviendo el puntero sobre ellas: no debe notarse frente al caso 1.
3. Ficha de un agente en una ventana de menos de 1250 px de ancho, desplazada hasta el final
   (vistas previas fuera de la vista) y sin otra mascota animada delante: cerca de 0 %.
4. Galería abierta y la ventana en otro workspace: cerca de 0 %.

Para el «antes», lo mismo con la versión anterior.

## Pendiente / problemas conocidos

- Con la ventana a la vista y mascotas animándose, la app gasta ~30 % de un núcleo (medido en
  dev con una ventana de 2000×1100 a escala 1,25). Oculta, ~0 %. La causa es el coste por
  fotograma de WebKitGTK sobre GTK3; mejorará con el puerto GTK4 de WebKit.
- Chats de grupo: falta una captura de un grupo con tres mascotas (no se ha arrancado la app
  desde la rama) y ofrecer la capacidad `channel_post` en el editor de agentes.
- Tareas: de momento solo se ven; crearlas o cambiarlas es cosa de los bots (o de la CLI).
