# omabotd como servicio de usuario

Ejecuta `./install.sh` dentro del paquete descomprimido, o `scripts/install.sh --build`
desde el código fuente. Una confirmación instala el daemon, la CLI, la aplicación, su
lanzador y el servicio de usuario. El instalador lo arranca, comprueba que responde y te
indica cómo abrir omaBOT. Usa `--yes` para aceptar el plan sin una terminal interactiva o
`--sin-servicio` para preparar los binarios en un directorio separado, sin publicar
binarios ni lanzador y sin cambiar ni arrancar el servicio. No uses sudo. Si falta
algo, el instalador se detiene sin cambiar nada y enseña la orden de tu distribución. Consulta
[los requisitos en Linux](requisitos-linux.md).

La opción `--build`
requiere las [herramientas y bibliotecas de compilación](requisitos-linux.md#qué-necesita---build) ya disponibles.
Prepara el frontend con npm y compila con `cargo build --release --locked` antes de modificar
la instalación. Puede descargar dependencias y usa las cachés habituales de npm y Cargo,
pero no instala herramientas. El frontend se genera en el checkout y los artefactos de Cargo
se guardan en un directorio temporal que se elimina al salir. Ejecuta `--build` sin sudo,
ya que el instalador lo rechaza como root antes de invocar las herramientas.
Si falla la compilación, la versión instalada se conserva.

### Actualizar omaBOT

Descomprime el paquete nuevo y ejecuta `./install.sh`. Verás la versión instalada y la
nueva, con una sola confirmación. Si hay bots trabajando, el instalador espera a que
terminen. Pulsa Ctrl+C para cancelar la espera. Si ya tienes esa versión instalada con
su servicio y los tres programas son idénticos, te dice que está al día y no lo para. Si el
número de versión coincide pero algún programa cambia, avisa de que es otra compilación de la
misma versión y te ofrece actualizar con la misma confirmación. Si ejecutaste `omabot uninstall` y conservaste
los programas y los datos, el instalador también puede actualizarlos y volver a
activar el arranque en tu sesión. Cierra y abre de nuevo la aplicación si la tenías
abierta y quieres usar la interfaz nueva.

El instalador solo sustituye programas registrados por omaBOT y solo para su
servicio si reconoce la configuración y el proceso. El perfil debe conservar su
marca válida, pertenecer a tu cuenta y quedar libre antes de cambiar los programas.
Si el paquete no es compatible porque la base es más nueva, no lo instala. Si hace
falta migrar, guarda una copia verificada junto a la carpeta de datos y muestra
su ruta. Si la nueva versión no arranca, recupera los programas anteriores cuando
puede comprobar que el esquema no cambió. Si ya migró, la deja parada, indica
dónde está la copia y cómo recuperarla. Nunca restaura la base automáticamente.

Mientras cambia los programas, el instalador retiene los cerrojos del perfil. Antes de
soltarlos para que arranque el servicio, deja en la carpeta de datos un recibo,
`.omabot-install-check`, con la identidad de la instalación y la firma de la base. Si el
perfil es nuevo, la carpeta se publica de una vez con su marca y ese recibo. Hasta que el
servicio lo comprueba con el cerrojo tomado y lo retira, cualquier otro `omabotd` que use esa
carpeta sale con «el perfil está reservado para la instalación acreditada», sin tomar
cerrojos ni abrir o migrar la base. Si el servicio no llega a arrancar, el recibo se
conserva: no lo borres y sigue «Si se interrumpe la instalación».

Algunas distribuciones ajustan todos los servicios de usuario desde
`/usr/lib/systemd/user/service.d/`; Fedora lo hace con `10-timeout-abort.conf`. El instalador admite
los ficheros `.conf` que estén directamente en esa carpeta. Con cualquier otro ajuste, también los
tuyos en `omabotd.service.d`, no instala ni actualiza y te dice qué fichero lo impide. Al
actualizar, pregunta además a systemd si el bloqueo temporal de arranque sigue vigente; si un ajuste
general lo anula, se detiene antes de parar omaBOT.

`--sin-servicio` sigue preparando una copia separada y la modalidad con un directorio
de binarios no sustituye una versión instalada. La carpeta de datos nueva nace con
permisos `700`.

### Si se interrumpe la instalación

No vuelvas a instalar ni a retirar omaBOT hasta resolver la interrupción. El fichero
`recovery` de `~/.local/bin/.omabot-install.*` recoge las rutas, identidades y pasos
intentados, incluso si se mató al instalador. Es un registro de texto, no un guion.
Si había binarios anteriores, están en esa misma carpeta bajo nombres `old-*`.

**Si el corte fue durante una actualización**, el registro indica si se intentó parar
la versión anterior, qué programas se intentaron publicar y si se autorizó el
arranque. El fichero `bloqueo_de_arranque` que indica el registro impide que se abra
la base al volver a iniciar sesión. Conserva ese bloqueo hasta haber verificado
los tres programas y un esquema compatible. Solo entonces retira el fichero de
bloqueo indicado y recarga la configuración de arranque. Si faltó la
autorización, o si no se puede comprobar qué versión abrió la base, conserva el
registro, los programas y la base y pide ayuda antes de intentar otro arranque.
No borres la copia ni uses un paquete más antiguo sobre una base migrada.

**Si no se publicó la unidad ni se abrió el perfil**, comprueba que la unidad no existe
ni está cargada y que cualquier binario ya publicado coincide con el paquete original.
Mueve la carpeta `.omabot-install.*` identificada en el error a una ruta nueva fuera
de `~/.local/bin`, como `~/.local/omabot-recuperacion-previa`. Repite la instalación
con el mismo paquete o con el mismo código fuente. No borres el registro ni sustituyas
un binario que no coincida.

**Si ya se publicó la unidad**, conserva los binarios y cualquier perfil que se haya
creado. Compara los tres binarios publicados con los del mismo paquete con `cmp`.
Si compilaste desde código, comprueba los hashes con `sha256sum` frente a las
entradas «publicación prevista» del registro, o «anterior» si ya estaban publicados.
Comprueba con `omabot service status` que la unidad figura como «la de omaBOT» y que
`systemctl --user cat omabotd` muestra el ejecutable y el valor de
`OMABOT_INSTALLATION_ID` del registro, sin ajustes adicionales. No ejecutes
`service install` para reponerla. La unidad original conserva el requisito de abrir
únicamente el perfil identificado en ese registro.

**No arranques manualmente si el registro no contiene la línea exacta
`arranque_autorizado`**. La comprobación final pudo haber rechazado el perfil o
haberse interrumpido. Conserva el registro, los binarios y los datos para revisar
el error. Si fue un corte antes de la comprobación y has acreditado la unidad y
los binarios como se indica arriba, puedes archivar el registro fuera de
`~/.local/bin` y retirar la instalación parada con `--uninstall`. Desde ahí,
una nueva instalación vuelve a comprobar el perfil antes de abrirlo.

Si aparece `copia_pre_migracion`, el registro indica también el esquema
de la copia. Para volver atrás, espera a que acaben los bots, detén la unidad y
recupera esa copia siguiendo «Guardar y recuperar la base de datos» con las rutas
del registro, incluido `--socket`. Antes de arrancar, repón la unidad y los tres
binarios de una versión compatible con el esquema restaurado. Los binarios
`old-*`, si existen, deben verificarse primero. No se recupera la base automáticamente.

Si consta la autorización y vas a terminar con la versión publicada, ejecuta el
bloque desde el paquete original. Desde el código fuente, usa `scripts/install.sh`
en lugar de `./install.sh`. Sustituye datos, socket e identidad por los valores
del registro. La verificación exige una respuesta válida del PID principal de
la unidad, con el ejecutable y el perfil esperados. Una respuesta de otro proceso
en ese socket no basta.

```sh
systemctl --user daemon-reload &&
systemctl --user start omabotd.service &&
./install.sh --verificar-servicio "/ruta/de/datos" "/ruta/del/socket" "identidad-del-registro" &&
PATH="$HOME/.local/bin:$PATH" bash packaging/desktop/install-links.sh --desktop-bin "$HOME/.local/bin/omabot-desktop" &&
systemctl --user enable omabotd.service
```

Si un paso falla, detente y consulta `journalctl --user -u omabotd`. Si la unidad
rechaza un perfil creado por otra instancia, conserva ambos y no elimines la
restricción. Si todos los pasos pasan, archiva la carpeta de recuperación fuera de
`~/.local/bin`. No hace falta reinstalar los binarios ni borrar datos.

Para retirar la instalación, espera a que acaben los bots y detén el servicio con
`systemctl --user stop omabotd.service`. Después ejecuta
`./install.sh --uninstall` desde el paquete o `scripts/install.sh --uninstall` desde el código.
Muestra el plan y
pide una sola confirmación; `--uninstall --yes` confirma explícitamente sin terminal. Retira en
orden la unidad acreditada mediante `omabot uninstall`, el lanzador y, al final, los binarios.
Las unidades, enlaces y binarios ajenos o modificados se conservan y se indican; si falla la
retirada del servicio, no se puede verificar su titularidad o falla el lanzador, se detiene el
proceso y los binarios se quedan. Los datos, la configuración, los logs y las credenciales del
llavero se conservan siempre. La retirada de datos se trata en #105.

## Guardar y recuperar la base de datos

Para guardar o recuperar una copia manual, primero detén omaBOT. La ruta de datos se obtiene de la línea «base de datos
lista» del registro; en desarrollo es `<repo>/data/dev/state`. Pásala siempre de forma explícita.
El guion comprueba los cerrojos y `/proc`, y se detiene si no puede confirmar que el daemon está
parado. No lo detiene ni lo arranca.

```sh
python3 scripts/base-datos.py guardar --datos "/ruta/a/datos" --destino "/ruta/nueva/copia"
python3 scripts/base-datos.py recuperar --datos "/ruta/a/datos" --copia "/ruta/a/copia"
```

La copia contiene solo una base SQLite consolidada, no el resto de la carpeta de datos ni el
binario. Elige un destino fuera del repositorio: `data/` suele estar ignorado por Git y una
limpieza de ficheros ignorados podría borrar la copia. Guardar publica la carpeta solo después
de verificarla.

Recuperar pide escribir `sí`, conserva la base actual y sus auxiliares en una carpeta nueva
`backups/pre-recuperacion-*`, consolida su WAL y cambia la base con un único reemplazo atómico.
Si usas un socket distinto del predeterminado, indica su ruta con `--socket` en ambas órdenes;
el guion comprueba por identidad los descriptores legibles de procesos de tu usuario, aunque tengan
otro nombre; el sistema puede ocultar descriptores de algunos procesos ajenos identificados. La
comprobación de bloqueo de SQLite es adicional: SQLite no enumera conexiones WAL abiertas e
inactivas. No abras la base con otros programas durante la operación. Hay un intervalo mínimo entre
la última comprobación y el reemplazo: no arranques omaBOT hasta que el guion termine. La recuperación
cambia solo la base; arranca la versión anterior de omaBOT, porque la versión nueva volvería a
migrarla al iniciarse.

Para una copia automática usa `--automatica` con `backups/pre-migracion-N.db`, también bajo
`backups/reintento-N/` (`N` entre 1 y 3). Esas copias no llevan auxiliares ni manifiesto.

La unidad es `packaging/systemd/omabotd.service` y va embebida en la CLI.
Como systemd no carga el perfil de la terminal, la unidad añade `~/.local/bin` y
`~/.cargo/bin` al PATH habitual del sistema. Para otras rutas, usa un drop-in mediante
`systemctl --user edit omabotd`. La detección de motores no forma parte del instalador.

## Instalar y quitar

```sh
omabot service install            # escribe la unidad; no activa ni arranca nada
omabot service enable --ahora     # recarga systemd, la activa y la arranca
omabot service status
omabot service uninstall --parar  # para el daemon y quita la unidad
```

- `install` escribe `$XDG_CONFIG_HOME/systemd/user/omabotd.service` (o en `~/.config`) con la
  ruta de `omabotd`: la de `--bin RUTA`, la que esté junto a `omabot` o la del `PATH`.
  Enseña cuál ha elegido. No llama a `systemctl`.
- La primera línea lleva la suma del contenido. Si has cambiado el fichero, o lo instalaste a
  mano, `install` y `uninstall` se niegan; con `--forzar` lo apartan a
  `omabotd.service.anterior-N`. Un enlace o una unidad enmascarada tampoco se tocan.
- `enable` sin `--ahora` solo la deja para el próximo inicio de sesión.
- `uninstall` con omabotd en marcha pide `--parar`, porque corta los turnos de los bots. Conserva
  los datos, los logs, el binario y los drop-ins. Si `systemctl` falla, también al recargar, la
  unidad se queda en su sitio y la orden da error. Si systemd tiene cargada otra `omabotd.service`
  que no es esa, no para ni desactiva nada. Tampoco si la unidad o sus drop-ins han cambiado desde
  que systemd los cargó: pide antes `systemctl --user daemon-reload`.
- Si la unidad aparece o cambia mientras se instala o se quita, no se pisa ni se borra: la orden
  da error y se repite. Si acaban quedando dos, conserva ambas y dice dónde están.
- Los bots no pueden usar `install`, `enable` ni `uninstall` desde su shell, tampoco
  `omabot uninstall`: lo deniega el suelo de seguridad, igual que `systemctl --user stop omabotd`.

### Llevar también los datos a la papelera

```sh
systemctl --user stop omabotd       # corta los turnos de los bots
omabot uninstall --purge --simular  # enseña el plan sin tocar nada
omabot uninstall --purge            # lo enseña, pregunta y mueve los datos a la papelera
```

Sin `--purge`, los datos se conservan y se dice dónde están. Con él, `omabot uninstall`:

1. Se niega sin terminal, con omaBOT en marcha o si no puede confirmar que está parado. Nunca lo
   para. También si el servicio usa otra carpeta de datos que la terminal, o si no puede saberlo.
2. Enseña la ruta, cuánto ocupa y qué queda fuera, y avisa de que dentro puede haber trabajo de los
   bots sin subir.
3. Pide escribir «mover mis datos» y lo comprueba todo otra vez.
4. Mueve la carpeta de datos entera a tu papelera y después quita el servicio.

**No borra nada.** La carpeta se va con todo lo que tiene dentro, también lo que hayas puesto tú, y
la puedes recuperar. Hasta que vacíes la papelera, los datos siguen ocupando espacio. **Vaciarla sí
los borra para siempre**, incluido el trabajo de los bots, y algunos escritorios lo hacen solos
pasado un tiempo.

**Para volver a usarlos con omaBOT:**

1. No arranques omaBOT todavía: crearía una carpeta vacía en el sitio de la tuya. Si ya ha pasado,
   páralo y cambia de nombre esa carpeta.
2. Abre la papelera en tu gestor de archivos y restaura la carpeta: vuelve a su sitio.
3. Vuelve a poner el servicio, sin arrancarlo: `omabot service install`.
4. Mira la línea «Datos» de `omabot service status`: tiene que decir la ruta restaurada. Si dice
   otra, no lo arranques; pon la tuya en `OMABOT_DATA_DIR` con `systemctl --user edit omabotd`.
5. Arráncalo: `omabot service enable --ahora`.

**Solo cambia de sitio, nunca copia**, a `$XDG_DATA_HOME/Trash` (por defecto,
`~/.local/share/Trash`). Si allí ya hay algo con ese nombre, usa otro y no lo reemplaza. Si la
papelera está en otro disco o volumen, es un enlace o no se puede usar, no toca nada, tampoco el
servicio, y explica qué puedes hacer. Tampoco mueve la carpeta si tiene algo montado dentro, porque
vaciar la papelera lo borraría.

Antes de mover la carpeta de datos la cierra a otras cuentas (`chmod 700`), para que no quede a la
vista al salir de otra que la protegía. Así sigue si la restauras o si el movimiento falla. No cambia
los permisos de la papelera.

**Primero aparta la carpeta** en `.omabot.omabot-purge`, una carpeta privada junto a ella. Allí
comprueba que es la acreditada, que conserva su marca y que no tiene nada montado, y solo entonces
la pasa a la papelera. Si algo falla:

- Antes de llegar a la papelera, la devuelve a su sitio y el servicio sigue igual.
- Si no la puede devolver porque otro programa ha ocupado el sitio, la deja apartada, fuera de la
  papelera, y dice la ruta y cómo devolverla sin reemplazar nada.
- Si ya está en la papelera pero el disco no lo confirma, o el servicio no se puede quitar, da error
  y dice dónde está. En el primer caso el servicio no se toca.
- Si un corte la deja a medias, la siguiente ejecución lo detecta y no sigue: dice dónde está la
  carpeta y da dos caminos: terminar, que deja los datos y su apunte en la papelera, o volver atrás.
  Lo sabe porque, antes de pasarla a la papelera, apunta en la carpeta auxiliar el nombre que tendrá
  allí, y no la quita hasta que el servicio está quitado. La orden para volver atrás no reemplaza
  nada, y solo quita el apunte y la carpeta auxiliar si comprueba que la carpeta ha vuelto a su sitio.
- Si el corte llega mientras se quita el servicio, `omabot uninstall` termina esa retirada: recarga
  systemd y no la da por hecha hasta que confirma que ya no conoce la unidad y que está parada.

**Instantáneas btrfs.** Una instantánea conserva la marca, así que no se distingue de la carpeta
original. Se mueve la que esté en la ruta que enseña el plan; las de otros subvolúmenes no se tocan.

**Qué carpeta usa el servicio.** Se calcula con lo que systemd tiene cargado: la unidad, sus
drop-ins y el entorno de la sesión (`OMABOT_DATA_DIR`, `XDG_DATA_HOME` y `HOME`). La orden se niega si
un drop-in cambia `ExecStart` o usa `EnvironmentFile`, `BindPaths` u otra opción que impida saberlo.
Si systemd confirma que no hay servicio, se usa la ruta de la terminal, que es la que enseña antes de
preguntar. Si systemd no contesta o su respuesta está incompleta, no mueve nada.

**Worktrees.** Las copias de trabajo de los bots van dentro con todo su contenido. omaBOT no comprueba
si tienen trabajo sin subir: revísalo antes si te importa. No toca tus repositorios.

- Si restauras la carpeta en el mismo sitio, vuelven a funcionar sin hacer nada.
- Si los pones en otro, ejecuta en su repositorio `git worktree repair RUTA_DEL_WORKTREE`.
- Mientras estén en la papelera no ejecutes `git worktree prune`. Git los olvidaría, y `repair` ya no
  serviría. También los olvida solo pasados unos meses. Los ficheros seguirían ahí, y los commits, en
  las ramas `bot/…` de tu repositorio.

**Que omaBOT no arranque mientras tanto.** El daemon y esta orden toman el mismo cerrojo de la
carpeta de datos, así que no pueden coincidir aunque usen sockets distintos. Además se busca en
`/proc` un omabotd anterior a ese cerrojo y cualquier programa que esté usando la carpeta, aunque
algunos no dejan ver sus ficheros.

Queda fuera:

- **Las claves del llavero.** Todas las instalaciones y perfiles usan el mismo nombre, `omabot`, y
  la orden no puede saber con certeza cuáles son de esta. Quítalas en los ajustes de omaBOT antes
  de mover los datos. Después solo podrás hacerlo a mano, en la aplicación de contraseñas de tu
  escritorio: busca «omabot» y no toques las de otra instalación.
- La configuración, los registros, el socket y los datos de otros perfiles.
- Los programas y el lanzador, que retira `scripts/install.sh --uninstall`. Si también quieres
  quitar el lanzador, hazlo antes: su registro, `desktop-install-v2/`, está en la carpeta de datos.
- Tus repositorios, con sus ramas `bot/…`.

Si la carpeta de datos no tiene marca, no se mueve. Pasa en instalaciones anteriores a la marca y
cuando el lanzador se instaló antes del primer arranque de omaBOT, porque entonces la carpeta ya
existía. En ese caso hay que revisarla y quitarla a mano.

### Cómo se acredita cada carpeta

`omabot uninstall --purge --simular` no borra, mueve ni modifica nada.
Para cada carpeta indica si la marca existente confirma que omaBOT la creó. La marca
acredita quién la creó, no su contenido: puede guardar archivos tuyos o de otros programas. Si falta la marca, no es válida, pertenece a otra cuenta, la ruta pasa por
un enlace o no se puede leer, la carpeta también se conserva y se indica el motivo.

La raíz, tu carpeta personal, las bases XDG y directorios comunes como `/tmp`, `/usr/share`,
`/var/lib` y `/opt` se protegen por sí mismos y junto con las carpetas que los contienen. Una
carpeta de omaBOT dentro de una base XDG no queda protegida solo por estar dentro: también se
comprueban los permisos de la carpeta y su contenedora. Los puntos de montaje se conservan,
incluidos los que usan el mismo disco. Si no se puede comprobar la ruta con seguridad, se
conserva. Ninguna de las dos órdenes crea o repara marcas en instalaciones anteriores.

Una simulación no autoriza nada: `--purge` repite las comprobaciones antes de preguntar y otra vez
justo antes de mover. La simulación no consulta systemd, así que no comprueba qué datos usa el
servicio.

Para tus cambios usa un drop-in (`systemctl --user edit omabotd`): sobrevive a las
actualizaciones.

### Si tu configuración es un enlace

`omabot service` no sigue enlaces en `~/.config`, `systemd` ni `user`: si alguno lo es (por
ejemplo, porque guardas tus dotfiles en un repositorio), se niega en vez de escribir en otro
sitio. Instálala a mano:

1. Copia `packaging/systemd/omabotd.service` a `~/.config/systemd/user/`.
2. En la copia, pon en `ExecStart` la ruta de tu `omabotd`.
3. `systemctl --user daemon-reload` y `systemctl --user enable --now omabotd`.

Para quitarla: `systemctl --user disable --now omabotd`, borra la copia y repite
`systemctl --user daemon-reload`.

### El PATH de los motores

El daemon no ejecuta tu shell ni lee sus archivos de arranque. Busca en este orden:

1. Entradas absolutas del `PATH` del servicio.
2. `~/.local/bin`, `~/.cargo/bin`, `~/.npm-global/bin`, `~/.npm/bin`, `~/.local/share/pnpm/bin`,
   `~/.local/share/pnpm` y `~/.bun/bin`.
3. Si están en el entorno del servicio, `NPM_CONFIG_PREFIX/bin` (también `npm_config_prefix/bin`),
   `BUN_INSTALL/bin`, `PNPM_HOME/bin` y `PNPM_HOME`. También `pnpm/bin` y `pnpm` bajo
   `XDG_DATA_HOME` (por defecto `~/.local/share`). Los shims globales de pnpm reciben
   `PNPM_SHIM_BYPASS=1` para usar su destino global y no una versión fijada por el proyecto.
   [Referencia de pnpm](https://pnpm.io/pnpm-cli).
4. `installs/<herramienta>/<versión>/bin` e `installs/<herramienta>/<versión>` bajo
   `MISE_DATA_DIR` (por defecto, `mise` en `XDG_DATA_HOME`). Para el backend npm,
   también se busca en `installs/npm-<paquete>/<versión>/node_modules/.bin`.
   [Referencia de mise](https://mise.jdx.dev/dev-tools/backends/npm.html).
   Entre versiones numéricas del
   mismo directorio se buscan primero las mayores. Se detecta `shims` en ese mismo directorio
   de mise, pero no se ejecutan sus shims. Un shim puede elegir otra versión desde la
   configuración del proyecto. Si solo se encuentra el shim, instala la CLI con mise
   o enlaza el ejecutable real desde `~/.local/bin`.

Se rechazan rutas relativas, repositorios Git (también worktrees) y los datos del daemon.
Si el propio HOME es un repositorio de dotfiles, solo se ignora su marcador Git.
Los repositorios anidados y los datos del daemon se siguen rechazando, también por enlaces.
En Unix, tanto la CLI como las carpetas y los enlaces de su ruta deben ser del usuario
del servicio o de root. Ni los directorios ni el ejecutable pueden ser escribibles por
grupo u otros. Un ancestro de root con *sticky bit* como `/tmp` puede contener un directorio
privado sin que otros usuarios puedan sustituirlo, pero no se admite como directorio del
ejecutable ni como entrada del PATH. La CLI recibe las mismas carpetas permitidas para
buscar sus intérpretes, como Node.js. El filtro no sustituye al aislamiento del motor. Un proceso sin aislamiento
que ya puede escribir en el home del usuario puede modificar sus instalaciones. No se
ancla el archivo abierto entre validación y ejecución ni se inspeccionan los comandos
que invocan los wrappers. Estas comprobaciones no aíslan de un proceso con el mismo UID
capaz de alterar la instalación o los intérpretes.

#### Si funciona en la terminal pero la app no lo encuentra

En Bash, compara el ejecutable de tu terminal con el primer candidato del PATH de la
unidad distribuida. Cambia `codex` por el nombre de tu motor. El bloque solo busca
archivos ejecutables. No inicia el motor ni consulta el servicio.

```bash
(
  motor=codex
  mostrar_ruta() {
    local ruta
    if ruta=$(type -P "$motor") && [[ -f $ruta && -x $ruta ]]; then
      printf '%s\n' "$ruta"
    else
      echo 'sin ejecutable'
    fi
  }
  hash -r
  printf 'Terminal: '
  mostrar_ruta
  PATH="$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin"
  printf 'Unidad de fábrica: '
  mostrar_ruta
)
```

La segunda búsqueda reproduce solo el paso 1 de arriba, sin personalizaciones ni
filtros de confianza. Contrasta el resultado con la tarjeta del motor o con un informe
de `omabot doctor` que ya tengas. La tabla usa ejemplos ficticios.

| Resultado | Cómo interpretarlo |
| --- | --- |
| Terminal en `/opt/ia/bin/codex`, unidad «sin ejecutable» y diagnóstico «no está instalado» | El servicio no localiza la CLI. Revisa las carpetas adicionales y el permiso de ejecución. |
| Terminal en `/opt/ia/bin/codex`, unidad en `/usr/bin/codex` | Las rutas difieren. Comprueba si son enlaces al mismo archivo y qué intérprete usa cada uno antes de cambiar el PATH. |
| Ambas en `/usr/bin/codex` y diagnóstico «instalado, pero sin sesión iniciada» | El programa está disponible. Comprueba a qué usuario y perfil pertenece la sesión del motor. «No se puede comprobar la sesión» deja su estado sin confirmar. |

Si la app indica «Sin conexión con omabotd», aún falta la respuesta del daemon.
Comprueba que estás en la sesión gráfica del usuario correcto antes de atribuir el
fallo al motor. Para pedir ayuda basta con indicar si las rutas coinciden y la categoría
del diagnóstico. Evita compartir el entorno, rutas personales o datos de acceso.

Si la CLI está en otro sitio, enlaza su ejecutable real desde `~/.local/bin`. Ejecuta
`omabot doctor` de nuevo tras instalarla, arreglar su intérprete o iniciar sesión. No hace
falta reiniciar ni editar la unidad para las rutas de arriba. El catálogo global sondea
la CLI configurada en el daemon con la configuración personal y sin las credenciales de entorno
del turno. Una sesión personal comprobada no acredita la sesión ni el programa efectivo
de un bot con opciones o credenciales propias.

Si el diagnóstico señala un componente con escritura de grupo, un enlace no evita el
rechazo. Reinstala la CLI y su intérprete, si lo necesita, en un prefijo privado como
`~/.local`. Si el componente señalado ya es tuyo y no necesita ser compartido, quítale
solo a ese componente la escritura de grupo y de otros con `chmod go-w -- <componente>`.
Vuelve a ejecutar `omabot doctor` para comprobar el resultado.

Las sondas CLI se limitan a dos procesos líderes simultáneos y 16 KiB por flujo de salida.
En Unix, se limpia el grupo tanto al terminar la sonda como al superar sus límites,
antes de recoger al líder y liberar la plaza.
Esto no contiene a auxiliares que se separen del grupo.

## Reinicios

`Restart=on-failure` con `RestartSec=5`: si omabotd falla, systemd espera cinco segundos antes
de volver a intentarlo. Con `StartLimitIntervalSec=300` y `StartLimitBurst=5`, systemd permite
cinco arranques en cinco minutos, incluido el inicial. Si se intenta un sexto dentro de ese
intervalo, lo rechaza y el servicio queda en `failed`.

Para volver a intentarlo desde `failed`:

```sh
systemctl --user reset-failed omabotd
systemctl --user start omabotd
```

## Endurecimiento

Los motores se lanzan con `systemd-run --user --scope`, así que cambian de cgroup, pero siguen
siendo hijos del daemon: **heredan sus restricciones**, y con ellos todo lo que ejecuta un bot
(compiladores, navegadores, depuradores, el sandbox de Codex). La regla es: lo que pueda
romperlos se queda fuera. Esto reduce daños; no aísla a los bots de tu cuenta, porque la carpeta
personal sigue siendo escribible.

### Lo que se activa

Las tres últimas directivas ya están en la unidad de ejemplo (#96). Su compatibilidad
con motores reales y el cambio en la exposición del servicio aún requieren validación
en una máquina con systemd.

| Directiva | Qué protege | Qué rompe |
| --- | --- | --- |
| `NoNewPrivileges=yes` | Ningún proceso gana privilegios con setuid | `sudo` y un `bwrap` instalado con setuid (el normal, con espacios de nombres de usuario, no lo necesita) |
| `PrivateTmp=yes` | `/tmp` y `/var/tmp` propios: nadie lee ni planta ficheros ahí | Compartir ficheros contigo por `/tmp`, y un `OMABOT_SOCKET` en `/tmp`. El socket por defecto está en `$XDG_RUNTIME_DIR` |
| `ProtectSystem=strict` y `ReadWritePaths=%h %t` | Todo es de solo lectura salvo tu carpeta y el directorio de ejecución | Repositorios, worktrees o datos fuera de tu carpeta: añade `ReadWritePaths=/ruta` en el drop-in |
| `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK` | Quita familias de sockets poco usadas (`AF_PACKET`, `AF_ALG`, `AF_VSOCK`…), superficie habitual de fallos del kernel | Herramientas que las usen, como algunas máquinas virtuales. `AF_NETLINK` se queda: Node lista con él las interfaces y `bwrap` levanta la red local |
| `RestrictRealtime=yes` | Un bot no puede acaparar la CPU con prioridad de tiempo real | Audio profesional, que no es su trabajo |
| `SystemCallFilter=~@clock @module @raw-io @reboot @swap` | Superficie del kernel que un usuario normal ya no puede usar con provecho | Nada conocido. Devuelve `EPERM` (`SystemCallErrorNumber`) en vez de matar el proceso |

Antes de dar por validado este endurecimiento, la persona debe probar los motores reales
que vaya a usar con la unidad activa (incluidos sus procesos hijos, como Git y Node) y
comparar la exposición del servicio con `systemd-analyze security` antes y después.

### Lo que se deja fuera a propósito

| Directiva | Por qué no |
| --- | --- |
| `MemoryDenyWriteExecute` | El JIT de V8 necesita memoria escribible y ejecutable: rompe Node y los navegadores |
| `RestrictNamespaces` y `SystemCallFilter=@system-service` como lista de permitidos | El sandbox de Codex, `bwrap` y Chromium crean espacios de nombres y montan |
| `ProtectHome` | Ahí están las sesiones de los motores, los repositorios y los datos |
| `ProtectKernelTunables`, `ProtectKernelLogs`, `ProtectProc`, `ProcSubset` | Montan cosas sobre `/proc`, y entonces el kernel niega a `bwrap` montar el suyo en un espacio anidado |
| `ProtectControlGroups` | El daemon lee los cgroups de los turnos. Solo leería, pero no está probado con los scopes |
| `ProtectHostname` | `bwrap --unshare-uts` cambia el nombre dentro de su espacio |
| `ProtectKernelModules`, `ProtectClock` | Lo útil lo cubre el filtro de llamadas pendiente |
| `PrivateDevices` | Quita `/dev/kvm`, `/dev/fuse` y la GPU (Ollama, emuladores) |
| `PrivateNetwork`, `IPAddressDeny` | Los motores y las forjas necesitan red |
| `PrivateIPC`, `LockPersonality`, `SystemCallArchitectures=native` | Afectan a navegadores, a `gdb` y los sanitizers, y a binarios de 32 bits |
| `RestrictSUIDSGID` | Impide el bit setgid de `git init --shared` y puede bloquear `openat2`, que usa el daemon para borrar sin seguir enlaces |
| `CapabilityBoundingSet`, `PrivateUsers` explícito | El servicio ya corre sin capacidades. Lo segundo, abajo |
| `UMask=0077` | Cambiaría los permisos de los ficheros que los bots crean en los repositorios |

### El espacio de nombres de usuario

En el systemd de usuario, `PrivateTmp` y `ProtectSystem` solo funcionan dentro de un espacio de
nombres de usuario, que systemd crea por su cuenta. Las dos directivas ya estaban en la unidad de
ejemplo, así que no es nuevo, pero tiene efectos:

- **`/proc` de procesos de fuera.** El daemon no podría leer `exe`, `cwd` ni `environ` de
  procesos que no descienden de él.
  - Los restos de una ejecución anterior (`omabot procesos --restos`) podrían no salir.
  - Antes de liberar un `target/`, el daemon mira si alguien trabaja en el worktree. Si no puede
    leer un `cargo` o un `rustc`, no borra; a otros procesos tuyos los ignora. Los cerrojos de
    Cargo se siguen respetando.
  - El [ADR 0007](adr/0007-autorizacion-humana-no-es-uid.md) comprobará el ejecutable de quien
    pide una acción alta leyendo `/proc/<pid>/exe`. Con esta unidad la app y la CLI quedarían
    fuera, y el ADR manda negar. Hay que resolverlo al implementarlo: otra forma de identificar
    al par o quitar estas dos directivas.
- **Dueño de los ficheros del sistema.** Dentro, los de root se ven como de `nobody`. Un programa
  que exija que su configuración sea de root puede quejarse; `ssh`, por ejemplo, con `/etc/ssh`.
  omaBOT comprueba el dueño de los motores antes de ejecutarlos y desde aquí no distingue a root
  de otra persona. Por eso pregunta el dueño real al gestor de usuario, que está fuera de este
  espacio: ejecuta `stat` con `systemd-run --user` y exige que la respuesta sea del mismo objeto
  (dispositivo, inodo y fecha de cambio exacta). Si el gestor no contesta, el motor se rechaza.

Si algo de esto te afecta, en el drop-in (la línea vacía de `ReadWritePaths` borra la lista):

```ini
[Service]
PrivateTmp=no
ProtectSystem=no
ReadWritePaths=
```

## Medir la puntuación

Sin instalar nada, desde el repositorio. Cuanto más baja, mejor:

```sh
(
  dir=$(mktemp -d) || exit
  trap 'rm -rf -- "$dir"' EXIT
  git show 9fae9d8:packaging/systemd/omabotd.service > "$dir/antes.service"
  systemd-analyze security --offline=true "$dir/antes.service"
)
systemd-analyze security --offline=true packaging/systemd/omabotd.service
```

Con el servicio instalado: `systemd-analyze --user security omabotd`.

La nota no es el objetivo: buena parte de lo que resta puntos son las directivas que rompen los
motores.

## Comprobar los motores

Los tests no arrancan systemd. Tras instalar o cambiar la unidad, sin turnos en marcha:

1. Para el omabotd que tengas abierto. Luego `omabot service install` y
   `omabot service enable --ahora`.
2. `omabot service status`: `active (running)` y sin reinicios. `omabot doctor`: los mismos
   motores que antes.
3. Con cada motor que uses, pide a un bot que cree un fichero en su worktree y ejecute
   `git status`, `node -e 'console.log(1)'` y una compilación. Con Codex, comprueba que su
   sandbox arranca.
4. Pide un `git fetch` por SSH si tus repositorios lo usan, y una página web si el bot tiene
   navegador.
5. Cancela un turno a medias y mira `omabot procesos`: no debe quedar nada suyo.
6. Busca rechazos: `journalctl --user -u omabotd -b | grep -iE 'not permitted|read-only'`.

Si algo falla, quita directivas en un drop-in de una en una y apunta cuál era en la issue.
