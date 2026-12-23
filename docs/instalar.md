# Instalar y empezar con omaBOT

## Qué es omaBOT

omaBOT es una aplicación para hablar con un equipo de bots. El bot principal recibe tus encargos y puede repartirlos entre otros bots del equipo. La aplicación muestra las conversaciones y el avance.

Si prefieres que lo instale un agente, dale la [guía para agentes](instalar-con-agente.md).

## Qué necesitas

- Un equipo Linux x86_64 con glibc 2.34 o posterior para el paquete compilado. La ventana
  necesita WebKitGTK 4.1, GTK 3, libsoup 3, D-Bus y la biblioteca de la bandeja. Omarchy,
  Debian, Ubuntu y Fedora están reconocidos. Consulta el
  [detalle de requisitos por distribución](requisitos-linux.md).
- El comprobador sugiere paquetes para `pacman` en Omarchy, `apt` en Debian y Ubuntu
  y `dnf` en Fedora. Distingue las bibliotecas de ejecución de los paquetes de
  desarrollo que necesita `--build` y muestra solo lo que falta.
- Una sesión gráfica de usuario con systemd para que el instalador pueda iniciar el servicio.
- Una copia del código: `git clone https://github.com/luisyr1/omaBOT.git`. La versión alfa se compila en tu equipo; todavía no hay paquetes compilados.
- Las herramientas y bibliotecas de compilación. El comprobador indica cuáles faltan y la orden
  correspondiente para tu distribución, si reconoce el gestor.
- Un motor de IA compatible, instalado y con la cuenta del proveedor configurada si la necesita. omaBOT no crea esa cuenta ni inicia sesión por ti.

## Instalar

Si ya tienes una copia del repositorio y usas Arch u Omarchy, también puedes
instalar el paquete `omabot-git`. Sigue el recorrido completo en la
[guía del paquete Arch/Omarchy](../packaging/arch/README.md). El resto de esta
página describe la instalación desde código fuente con el instalador.

Entra en la carpeta principal de la copia del código y abre ahí un terminal. Ejecuta:

```sh
scripts/entorno-linux.sh --build
```

La primera orden solo comprueba los requisitos: no instala paquetes ni usa `sudo`. Si falta
algo, muestra una orden para el gestor detectado (`pacman`, `apt` o `dnf`) cuando puede
recomendar una, y enumera los elementos que faltan. Instala esos paquetes y repite la
comprobación. En Debian o Ubuntu, si falta Node.js reciente, y fuera de Arch si falta Rust,
el mensaje enlaza las instrucciones oficiales. Consulta [los requisitos de Linux](requisitos-linux.md)
para ver qué necesita cada distribución y la diferencia entre paquetes de ejecución y de
desarrollo.

Si aparece «falló node --version», el comprobador encontró Node.js, pero no pudo
ejecutarlo correctamente. Prueba `node --version` en la misma terminal y revisa la
versión activa antes de volver a comprobar los requisitos.
Si la salida está vacía o es incorrecta, comprueba que la orden devuelve una sola
línea con la versión completa, por ejemplo `v22.12.0`.

**Antes de compilar**, comprueba que estás en la carpeta principal de la
copia que quieres instalar. `--build` compila los archivos de esa carpeta,
incluidos los cambios locales. No descarga una revisión nueva.

Si quieres instalar una revisión concreta, ejecuta allí estas dos órdenes.

```sh
git --git-dir=.git --work-tree=. status --short --untracked-files=all
git --git-dir=.git rev-parse --verify 'HEAD^{commit}'
```

La primera debe terminar sin mostrar archivos. La segunda debe imprimir el
SHA completo que elegiste. Si alguna falla, hay cambios o el SHA es distinto,
conserva tu trabajo y pide una copia limpia de la revisión elegida con su
`.git`. La compilación busca `.git` en esa carpeta, aunque haya otro repositorio
más arriba. Si al compilar falta Git o no se puede leer esa revisión,
`omabot --version` indicará «revisión desconocida».

Un instalador antiguo que solo reconoce el número de versión puede
rechazar un programa que indique la revisión entre paréntesis,
incluso en la primera instalación. Consulta
[qué formatos admite el instalador](#compatibilidad-del-instalador).

Cuando la comprobación termine con «No falta nada de lo comprobado», ejecuta
la siguiente orden en esa misma carpeta, sin `sudo`.

```sh
scripts/install.sh --build
```

Si ves «Falló la descarga de dependencias» con npm o Cargo, los programas y
el servicio siguen intactos. Comprueba la conexión, el DNS y el proxy. Cuando
recuperes la conexión, repite la orden indicada en el aviso desde la raíz de
la misma copia del código.

Si el error es de permisos o de compilación, corrige la causa antes de
reintentar. Si el servicio ya arrancó pero no responde, sigue los pasos de
[Si falla el primer arranque](#si-falla-el-primer-arranque) sin repetir `--build`.

El instalador vuelve a comprobar las herramientas y compila omaBOT. Cuando
veas el resumen, revísalo y confirma para instalar la aplicación y preparar
el servicio de tu sesión. Si el instalador informa de que no
responde el inicio automático de la sesión, abre una terminal dentro de tu
sesión gráfica y repite la orden sin `sudo` ni `su`. Si aparece otro error,
consulta [Si algo no va](#si-algo-no-va).

Al compilar desde una revisión que incluye la interfaz web local, el instalador
también genera `dist-web` y publica sus archivos en
`${XDG_DATA_HOME:-~/.local/share}/omabot-web`. Prepara la nueva carpeta completa
antes de sustituir la anterior; una interrupción de la copia no deja archivos
parciales publicados. Si `build:web` no existe en esa revisión, muestra un aviso
y omite la instalación web.

### Si usaste `--build --sin-servicio`

`scripts/install.sh --build --sin-servicio` solo prepara los binarios en una
carpeta aparte. Busca la ruta exacta tras «Programas preparados en». La carpeta
está en `~/.local/` y su nombre empieza por `omabot-preparado.` seguido de ocho
caracteres aleatorios. El instalador no publica los binarios ni el lanzador
y tampoco modifica ni arranca el servicio.

Para abrir omaBOT desde el menú, vuelve a la raíz del código fuente y ejecuta
`scripts/install.sh --build` sin `sudo`. Revisa el resumen y confirma la instalación.
Cuando veas «El servicio de omaBOT está activo y responde», busca **omaBOT**
en el menú de aplicaciones y ábrelo.

### Si falla el primer arranque

Si aparece «No se pudo arrancar omaBOT», systemd no confirmó el arranque.
Si aparece «No se pudo obtener respuesta», el servicio puede estar activo
sin que se haya podido verificar la conexión. En ambos casos la instalación
está incompleta. Conserva los datos y la carpeta de registro indicada.
No repitas `--build` ni habilites el servicio por tu cuenta.

```sh
systemctl --user status omabotd.service
journalctl --user -u omabotd.service -n 50 --no-pager
```

Corrige la causa que muestren los registros. Para reintentar sin reinstalar,
sigue [Si se interrumpe la instalación](servicio.md#si-se-interrumpe-la-instalación)
desde «Si ya se publicó la unidad». Comprueba primero los programas, la unidad
y la autorización de arranque. Solo después de que `scripts/install.sh --verificar-servicio`
confirme la respuesta del perfil esperado podrás instalar el lanzador y activar
el inicio automático. Si alguna comprobación falla, detente y conserva el registro.

## Abrir omaBOT

Abre el lanzador de aplicaciones de tu escritorio, busca **omaBOT** y ábrelo. La primera vez verás «¿Con qué IA quieres trabajar?». Si ves «Sin conexión con omabotd», consulta [Si algo no va](#si-algo-no-va).

## Conectar un motor

En «Elige una IA», pulsa «Usar esta IA» en una tarjeta de «Listas para usar». Si la IA que quieres está en «Necesitan un paso», su tarjeta indica qué falta. Para una clave de API, pulsa «Añadir clave». Para instalar la IA o iniciar sesión, abre «Cómo instalarla» o «Cómo iniciar sesión», pulsa «Copiar», pega la orden en una terminal y sigue los pasos del proveedor. omaBOT no ejecuta la orden. Después vuelve y pulsa «Volver a comprobar».

En «Prepara el acceso», solo las IA de API piden clave: escríbela en «Clave de API» y pulsa «Guardar clave». La clave se guarda en el llavero del sistema. Si la IA ya tiene acceso (por ejemplo, Claude Code con la sesión iniciada), verás «Claude Code ya tiene acceso»; pulsa «Siguiente». Para cambiar de IA, pulsa «Elegir otra IA». En «Ponle nombre a tu asistente», escribe cómo quieres que se llame tu bot principal, elige una de las ideas o pulsa «Sorpréndeme». Elige también la forma de su mascota y pulsa «Abrir el chat».

Al pulsar «Abrir el chat» se guarda y se abre su chat. Si pulsas «Saltar», se queda con el nombre de serie, Coordi; para ponerle otro, abre su ficha en **Ajustes → Bots y permisos**. La guía que se retoma desde **Ajustes → General → Retomar la guía** revisa el motor y el equipo, pero no cambia el nombre.

## Autocompletado de la CLI

La CLI incluye autocompletado básico para Bash y Zsh. Por ejemplo, `omabot modelos auxiliares` consulta o cambia los modelos auxiliares.

Para cargarlo en cada sesión de shell, añade una de estas líneas a su archivo de inicio:

- Bash: `source /ruta/al/repositorio/crates/omabot-cli/completions/omabot.bash`
- Zsh: `fpath=(/ruta/al/repositorio/crates/omabot-cli/completions $fpath); autoload -Uz compinit && compinit`

## Crear el primer equipo

Puedes hablar con tu bot principal a solas o añadir a **Redactor** para probar un encargo en equipo. No necesitas configurar un repositorio ni conectar una forja.

1. Abre **Ajustes → Bots y permisos → Preparar el equipo**.
2. En «Prepara tu equipo», busca **Redactor** en «Propuestas para empezar» y pulsa «Añadir Redactor al equipo».
3. La tarjeta muestra «Ya está en tu equipo» en cuanto se guarda el cambio. Pulsa «Continuar al chat» para volver a tu bot principal.

## Hacer el primer encargo

En el chat de tu bot principal, pega este mensaje y pulsa «Enviar».

> Encarga a Redactor que resuma estas notas en tres ideas. El sábado haremos un taller de dibujo en la biblioteca. Empezaremos a las diez y terminaremos a las doce. Habrá papel y lápices para todos.

Si no ves la barra lateral, pulsa «Menú» cada vez que quieras cambiar de sección. Abre **Tareas** para comprobar que tu bot principal ha asignado el encargo a Redactor. Si Redactor te hace una pregunta, abre **Te necesita** en la barra lateral, responde allí y vuelve a **Tareas**. Cuando Redactor termine, abre el encargo y lee el resumen en «Resultado».

## Actualizar

Si ya tienes el actualizador, puedes hacerlo desde el escritorio o desde
cualquier carpeta de la terminal. No necesitas entrar en el repositorio,
hacer `git pull` ni parar o arrancar el servicio. Se conservan tus bots,
conversaciones, encargos y configuración. Reserva tiempo para descargar y
compilar la revisión y evita enviar encargos nuevos hasta que termine.
La compilación usa la prioridad más baja y un cuarto de los núcleos, para que
puedas seguir trabajando mientras tanto.

### Comprobar qué versión tienes

Ejecuta `command -v omabot` para ver qué copia encuentra la terminal.
Si no muestra nada o apunta a otra copia, usa la ruta completa
`"$HOME/.local/bin/omabot"` que aparece en las órdenes de esta guía,
también al terminar la actualización.

Comprueba la versión desde cualquier carpeta.

```sh
"$HOME/.local/bin/omabot" --version
```

El identificador entre paréntesis (SHA) corresponde a la revisión de Git
(`HEAD`) que se leyó al compilar el programa de terminal. Los cambios
locales pueden alterar el programa sin cambiar ese SHA.

Por ejemplo, `0.4.0 (aaaaaaa)` y `0.4.0 (bbbbbbb)` son revisiones distintas de
la misma versión. Aquí los SHA están abreviados. Si esperabas la segunda,
comprueba que el SHA completo coincida con el de esa revisión. Si solo ves
`0.4.0` o aparece «revisión desconocida», el número por sí solo no permite
saber qué revisión tienes.

### Consultar la revisión disponible sin instalar

Al abrir la aplicación, omaBOT usa la CLI de su misma carpeta para
consultar el canal, incluso sin conexión con el servicio. Si guardó un
identificador de actualización pendiente, primero intenta recuperar su
resultado en ese perfil. La consulta inicial es discreta. Si estás al día,
se desconoce tu revisión o falla la consulta, puede que no veas ningún aviso.

Para ver las dos revisiones o repetir la consulta, abre primero la ayuda.

```sh
"$HOME/.local/bin/omabot" help
```

Si la ayuda no incluye `omabot actualizar --comprobar`, pasa primero a
[una versión con actualizador](#pasar-desde-una-versión-sin-instalación-por-cli).
Si ya tienes la orden, consulta la candidata. Usa la ruta completa para no
mezclar el resultado con una CLI antigua que aparezca antes en `PATH`.

```sh
"$HOME/.local/bin/omabot" actualizar --comprobar --json
```

Necesitas Git y acceso al canal configurado. Por defecto, omaBOT consulta
el canal de desarrollo (`development`), rama `main` de
`https://github.com/luisyr1/omaBOT.git`. El canal de producción
(`production`) está desactivado. La consulta no compila ni instala nada y tampoco
reinicia el servicio.

Si la consulta termina bien, el JSON incluye `status`, `installed`, `candidate`
y `origin`: la revisión instalada, la candidata y el canal, URL y rama que se
consultaron. El mensaje depende de los SHA completos.

- **«Ya está al día»** (`up_to_date`) significa que los SHA coinciden.
  No hace falta instalar nada.
- **«Hay una actualización»** (`available`) significa que los SHA son distintos, aunque
  ambas versiones digan `0.4.0`. La candidata todavía no se ha instalado.
  Elige [el escritorio](#actualizar-desde-el-escritorio) o
  [la terminal](#elegir-y-confirmar-el-destino-en-la-terminal).
- **«Revisión instalada desconocida»** (`unknown_revision`) significa que falta el SHA local.
  Puedes ver la candidata, pero no saber si coincide con tu instalación.
  `can_install` será `false`; si quieres cambiar a una revisión conocida, sigue
  el recorrido manual y verifica el SHA de la instalación al terminar.

Si aparece «No se pudo consultar la revisión del canal», comprueba la conexión
y el acceso al canal. Si has configurado una carpeta de caché
(`XDG_CACHE_HOME`), comprueba que esté fuera de cualquier repositorio Git.
Si aparece «Revisa la configuración de omaBOT», comprueba la sección
`[updates]` de la configuración. Repite la consulta para saber si estás al día.
En la salida JSON, usa `status` para distinguir el resultado y conserva
`message` como explicación legible. En esta versión, `source_error` señala que
no pudo consultar el origen y `config_error` que debes revisar la configuración.

Si el repositorio del canal es privado, omaBOT no usa tus claves salvo que lo pidas. Con esto en
`~/.config/omabot/config.toml`, Git lee del llavero el acceso que ya guardaste para ese servidor;
no lo cambia, no lo borra y no sigue redirecciones a otro sitio:

```toml
[updates]
keyring = true
```

Necesita `git-credential-libsecret` y haber entrado antes en ese servidor con Git. Actívalo solo
cuando ya tengas instalada una versión que lo admita, y quítalo antes de volver a una anterior:
las que no lo conocen rechazan el fichero y el servicio no arranca.

### Actualizar desde el escritorio

1. Si ves **Hay una actualización** con el botón **Actualizar**, revisa el
   canal, la URL, la rama y los dos SHA completos. La flecha va de la
   revisión instalada a la que vas a instalar.
2. Pulsa **Actualizar** para abrir la pregunta. Elige **Ahora no** para
   volver al aviso o **Confirmar e instalar** para autorizar ese destino
   exacto. Basta una pulsación. Si cambia el destino tendrás que volver a
   comprobarlo y confirmarlo.
3. Sigue el progreso en el aviso. Durante «Esperando a que terminen los
   encargos…» puedes pulsar **Cancelar espera**. Espera a «Actualización
   cancelada» o al resultado final. Durante la instalación y la comprobación
   del reinicio ya no se puede cancelar. La desconexión puede ser temporal.
4. Si lees «omaBOT se ha actualizado», [comprueba el resultado](#comprobar-el-resultado).
   Si se cerró la ventana, vuelve a abrirla con el mismo perfil. Si guardó
   el UUID, la aplicación consulta esa operación sin repetir la instalación.
   Si sigue ocupada, espera. Tras un fallo, una cancelación o un aviso de
   operación en curso, pulsa **Volver a comprobar**.

**Si solo ves el aviso**, puedes consultar los detalles en la terminal.
El botón requiere una oferta válida con `status=available`, `can_install=true`,
el perfil predeterminado y un origen de desarrollo que acepte el escritorio
(URL HTTPS y rama válidas). Con un perfil con nombre, un destino no admitido
o una aplicación que solo permite consultar, el aviso es informativo.
Para actualizar la instalación predeterminada, vuelve a consultar desde ese
perfil, sin `--profile`. Su configuración y su candidata pueden ser distintas.

### Si tu instalación no se puede actualizar

`omabot actualizar` solo sustituye lo que puso el instalador completo (`./install.sh` en un
paquete o `scripts/install.sh --build` en el código). Si copiaste los programas con
`scripts/install.sh DIRECTORIO`, o añadiste el servicio con `omabot service install`, la consulta
dice `available` con `can_install: false` y un campo `blocked`:

- `incomplete_service`: hay servicio, pero sin la identidad que pone el instalador completo.
- `no_service`: no hay servicio de omaBOT en tu cuenta.

Para pasar a una instalación que se actualiza, espera a que acaben los encargos y retira solo el
servicio. Esta orden lo para y conserva los programas, los bots y las conversaciones:

```sh
"$HOME/.local/bin/omabot" uninstall
```

Sin servicio, cierra en su lugar el `omabotd` que tengas abierto. Después sigue
[Instalar](#instalar) desde una copia nueva. El instalador completo reconoce tus datos y crea el
servicio con su identidad. Si no puede acreditar los programas o la carpeta de datos, se detiene
sin cambiarlos: no los borres y pide ayuda.

### Pasar desde una versión sin instalación por CLI

Una instalación sin `omabot actualizar --comprobar` no puede consultar el canal.
Si la ayuda no ofrece también la confirmación de una candidata, esa versión no
puede instalar desde el canal. Recompilar esa misma copia antigua no añade la
capacidad. Obtén una copia nueva del código que incluya la revisión que quieres
instalar y usa su instalador completo. No uses `git pull` para modificar la
copia instalada ni desinstales omaBOT para actualizarlo.

Si solo puedes consultar, anota la versión y el SHA completo de `candidate`
y el canal, URL y rama de `origin`. Una CLI antigua puede responder
`install_disabled` y terminar con código 1. Si ni siquiera puedes consultar,
pide a quien te proporciona el código una copia limpia con el actualizador
y el SHA completo esperado. Usa también esta vía si desconoces el SHA local.

Para esta transición manual, lee [las precauciones del instalador](#actualización-manual-y-recuperación)
y sigue [Instalar](#instalar) desde la copia nueva. Verifica su `HEAD` antes
de ejecutar `scripts/install.sh --build`. Después [comprueba el resultado](#comprobar-el-resultado).

### Elegir y confirmar el destino en la terminal

Continúa solo si la consulta reciente devuelve `status=available` y
`can_install=true` en la instancia predeterminada. Compara el canal,
la URL y la rama de `origin` y el SHA completo de `candidate` antes de dar
consentimiento. Si usaste un perfil con nombre, repite la consulta sin
`--profile` antes de decidir.

En una terminal interactiva ejecuta esta orden.

```sh
"$HOME/.local/bin/omabot" actualizar
```

La CLI muestra la versión instalada y la candidata, el canal, URL, rama y SHA
completo, y pregunta «¿Instalar esta revisión? [s/N]». Responde `s` solo si el
destino coincide con el que revisaste. Pulsar Intro sin responder cancela.
Si se instala, [comprueba el resultado](#comprobar-el-resultado).

En una terminal sin interacción, `--si` da tu consentimiento explícito.
Sustituye `URL`, `RAMA` y `SHA` por los valores exactos de `origin.url`,
`origin.branch` y `candidate.sha` que acabas de revisar. Usa el SHA completo
de 40 o 64 caracteres hexadecimales.

```sh
"$HOME/.local/bin/omabot" actualizar --si --canal development --url "URL" --rama "RAMA" --sha "SHA" --json
```

El SHA completo y el origen forman parte del consentimiento. La CLI los vuelve
a comprobar antes de instalar. Si devuelve `target_changed`, consulta de nuevo
y revisa el nuevo destino antes de autorizarlo.

### Resultado, espera y cancelación

Con `--json`, la CLI escribe un objeto por línea. Una ejecución normal emite
cero o más eventos `type=progress` y termina con un `type=result`. Puede
terminar sin progreso, por ejemplo si cambió el destino. Los eventos de una
operación y su resultado comparten `operation_id`. Guarda ese UUID si aparece.
Un error previo al inicio puede no tener identificador.

El campo `stage` indica si omaBOT espera a que acaben los encargos (`waiting`),
instala (`installing`) o comprueba el reinicio (`restarting`). En modo
interactivo, la CLI muestra la orden de cancelación durante la espera.
Para solicitarla, abre otra terminal con el mismo perfil. **El UUID
`00000000-0000-4000-8000-000000000001` es ficticio**. Sustitúyelo en todos
los ejemplos por el de tu operación.

```sh
"$HOME/.local/bin/omabot" actualizar --cancelar 00000000-0000-4000-8000-000000000001 --json
```

`cancel_requested` indica que se solicitó cancelar, no que la espera haya
terminado. Espera al `result` de la operación original: `cancelled` confirma
que terminó antes de instalar. Solo se puede cancelar durante `waiting`; cuando
empiece `installing` o `restarting`, `--cancelar` devuelve `not_waiting`. Durante
el reinicio puede haber una desconexión breve del servicio.

Cada perfil guarda solo el último resultado. La primera orden lo consulta.
La segunda exige además que coincida el UUID. Úsala si perdiste la conexión
y conoces el identificador, antes de iniciar otro intento.

```sh
"$HOME/.local/bin/omabot" actualizar --resultado --json
"$HOME/.local/bin/omabot" actualizar --resultado 00000000-0000-4000-8000-000000000001 --json
```

Para consultar un resultado del perfil de ejemplo `demo`, indica su nombre
antes de `actualizar`. Un perfil con nombre no puede instalar la actualización.

```sh
"$HOME/.local/bin/omabot" --profile demo actualizar --resultado 00000000-0000-4000-8000-000000000001 --json
```

Si la operación sigue en curso, la consulta devuelve `busy`. Espera y repite
la consulta. Si aparece `no_result`, comprueba el perfil y el UUID. Otra
operación puede haber sustituido ese resultado.

### Si falla la consulta o una operación

Lee `status` y `message` en el resultado. **El código de salida pertenece al
proceso**. En Bash, ejecuta `echo "$?"` inmediatamente después de la orden
para verlo. Una consulta correcta sale con 0 aunque haya una actualización.
Al instalar o recuperar el resultado, `installed` y `up_to_date` dan 0.
Un fallo o una cancelación dan 1, también al recuperar ese resultado.

Con `install_error`, el campo `reason` es opcional. Si falta, conserva el
mensaje y los diagnósticos de la terminal y sigue [Si falla la actualización](#si-falla-la-actualización).

- Con `reason=profile_error`, comprueba que usas la instalación predeterminada
  de tu sesión, sin `--profile`. Si no la reconoce, pide ayuda antes de continuar.
- `install_error` con `reason=build_error`: no se pudo preparar la candidata;
  conserva la instalación anterior, corrige el problema indicado y vuelve a
  consultar.
- `install_error` con `reason=unsupported_daemon`: el daemon no admite la
  espera segura. Deja terminar los encargos y actualiza manualmente una vez.
  Si ya usas una versión reciente, mira `client_identity` en `omabot doctor`.
- `source_error` o `config_error`: revisa el acceso al canal o la configuración
  `[updates]`. `target_changed` significa que cambió el canal, URL, rama o SHA;
  vuelve a consultar y da consentimiento al destino nuevo.
- `consent_required` o `usage`: comprueba que la orden, el canal `development`,
  la URL, la rama y el SHA completo coincidan con la ayuda.
- Con `state_error` no se pudo acceder al estado. Conserva el mensaje y
  comprueba el perfil. Con `interrupted` falta el resultado definitivo.
  Comprueba el SHA instalado y sigue [Si falla la actualización](#si-falla-la-actualización)
  antes de reintentar.

Si falta WebKitGTK 4.1 para compilar, busca en la sugerencia del comprobador
`webkit2gtk-4.1` en Omarchy, `libwebkit2gtk-4.1-dev` en Debian o
`webkit2gtk4.1-devel` en Fedora.

### Compatibilidad del instalador

El instalador comprueba primero la versión del programa de terminal nuevo y
después la del instalado, si lo hay. En ambos casos, el instalador actual
acepta la versión simple (`omabot 0.4.0`), la versión con SHA completo
(40 o 64 caracteres hexadecimales) y `omabot 0.4.0 (revisión desconocida)`.
Los SHA abreviados del ejemplo no son válidos para el instalador.

Si muestra «No se pudo comprobar la versión del programa nuevo» o
«No se pudo comprobar la versión instalada de omaBOT», se ha detenido antes
de pedir confirmación, esperar a los bots o sustituir los programas. Conserva
tu instalación y pide una copia completa con un instalador compatible.

### Actualización manual y recuperación

Una vez validadas las versiones, si el [instalador](servicio.md#actualizar-omabot)
reconoce el servicio y los tres programas son idénticos a los instalados,
indica «ya está al día» sin parar el servicio. Si cambia alguno, pide
confirmación. Con el mismo número de versión verás «otra compilación de la
misma versión». El resumen muestra el número de versión, sin el SHA.
La actualización conserva tus bots, conversaciones y configuración.

Antes de una actualización manual, espera a que terminen los encargos y evita
enviar otros hasta que acabe. Un turno que empiece justo antes del reinicio
podría interrumpirse. El instalador manual espera a que terminen los encargos
antes de parar el servicio; puedes cancelar esa espera con **Ctrl+C**. Si no
puede saber si hay encargos activos, se detiene antes de parar omaBOT.
Comprueba la conexión con el servicio antes de reintentar.

### Comprobar el resultado

Tras `status=installed` o cuando el instalador confirme que el servicio está
activo y responde, cierra y vuelve a abrir la aplicación para usar la nueva
interfaz. Comprueba que sigues viendo tus bots, una conversación anterior y tus
encargos en **Tareas**.

Desde cualquier carpeta, ejecuta ambas órdenes.

```sh
"$HOME/.local/bin/omabot" --version
"$HOME/.local/bin/omabot" actualizar --comprobar --json
```

El SHA de la primera orden y `installed.sha` de la segunda deben coincidir
con el SHA completo que autorizaste. Si la rama no ha cambiado, verás
`up_to_date`. Si avanzó mientras compilabas, puede aparecer otra candidata.

### Si falla la actualización

Si la CLI informa de un fallo, conserva el mensaje, el código de salida y el
UUID. Recupera el resultado con
`"$HOME/.local/bin/omabot" actualizar --resultado UUID --json` en el mismo
perfil y conserva el mensaje de la terminal.

Si usaste el instalador manual y falla la descarga de dependencias o la
compilación, corrige el problema indicado y repite `scripts/install.sh --build`
desde la misma copia. Si hace falta cambiar el esquema de la base de datos, el
instalador guarda una copia verificada y muestra su ruta; anótala. Si la
actualización se interrumpe, conserva el registro y sigue las instrucciones de
recuperación que aparecen abajo.

- «La versión anterior de omaBOT vuelve a estar en marcha» significa que
  sigues usando la versión anterior. Corrige el error antes de reintentar.
- Si aparece «No se pudo completar la recuperación», «Hay una instalación
  interrumpida» o hubo un corte, conserva el registro y la copia previa
  si se creó. La base no se restaura automáticamente. Si cambió su esquema,
  no arranques la versión anterior con esa base. Mantén el bloqueo de
  arranque si lo hay. Antes de reinstalar, desinstalar o arrancar, sigue
  [Si se interrumpe la instalación](servicio.md#si-se-interrumpe-la-instalación).

## Guardar una copia

Guarda una copia **antes de actualizar a otra versión alfa**. La base de datos puede cambiar de esquema al actualizar. Al migrar una base existente, omaBOT crea también una copia automática en `backups/pre-migracion-<versión>.db`, dentro de la carpeta de datos. También guarda [una copia diaria](servicio.md#la-copia-diaria) en `backups/diarias/`. Lo que borres en omaBOT sigue en esas copias hasta que se renuevan. No las des por seguras: están en el mismo disco, y la previa a la migración solo existe si la migración se ha hecho, así que haz la copia manual igualmente. Si el esquema cambia, la versión anterior no debe arrancar con esa base, y omaBOT no restaura la base automáticamente: si quieres volver atrás, solo tendrás las copias que existan.

La copia de base de datos contiene una SQLite consolidada, no toda la carpeta de datos. Sigue estos pasos en una terminal nueva. Las órdenes `omabot` usan la ruta completa `"$HOME/.local/bin/omabot"`, que funciona aunque `~/.local/bin` no esté en `PATH`.

1. Identifica el perfil y la carpeta de datos. Ejecuta `"$HOME/.local/bin/omabot" service status`: si la unidad está instalada, la línea «Datos:» indica la carpeta que abriría el servicio. Si dice «sin confirmar», o si iniciaste el daemon desde un terminal, busca la línea «base de datos lista» en `journalctl --user -u omabotd -b` o en la salida de ese terminal; también indica la carpeta de datos activa. Si el daemon se inició como servicio, anota si estaba activo y páralo con `systemctl --user stop omabotd`; después comprueba `systemctl --user is-active omabotd`. Si lo iniciaste desde un terminal, detenlo con `Ctrl+C` en ese mismo terminal. No continúes si no puedes identificar la ruta o confirmar que ese daemon quedó parado. El verificador de copia también comprueba bloqueos y procesos antes de copiar.

   `is-active` imprime `inactive` aunque termine con código distinto de cero: ese texto confirma la parada. Si imprime `active`, o no puedes obtener un estado claro, no sigas. No supongas que la ruta es `~/.local/share/omabot`: puede variar según el perfil.

2. Elige una carpeta de copia nueva que todavía no exista, fuera de la carpeta de datos y del repositorio. Ejecuta el procedimiento verificado de [guardar la base de datos](servicio.md#guardar-y-recuperar-la-base-de-datos), sustituyendo las rutas por las que identificaste. Ejecútala desde la carpeta principal del código, donde está `scripts/`:

```sh
python3 scripts/base-datos.py guardar --datos "/ruta/de/datos" --destino "/ruta/nueva/copia"
```

   Si usas un socket distinto del predeterminado, añade `--socket "/ruta/al/socket"` a la orden, como explica la guía de servicio. Si falla la orden o no confirma la parada, no uses una copia parcial. La carpeta de copia contiene solo la base SQLite: otros ficheros de datos, la configuración de `~/.config/omabot`, los registros y las claves del llavero requieren copias separadas.

3. Si el daemon estaba activo antes, vuelve a iniciar esa misma instancia por el mismo medio: para el servicio, `systemctl --user start omabotd`; para un daemon iniciado desde un terminal, vuelve a ejecutarlo allí con el mismo comando y perfil. Si estaba parado, déjalo parado. No uses `"$HOME/.local/bin/omabot" service enable --ahora` para arrancar otra instancia o activar un servicio que antes no estaba activo.

## Desinstalar

Espera a que terminen los encargos. Si el daemon se inició como servicio, páralo y comprueba el estado:

```sh
systemctl --user stop omabotd
systemctl --user is-active omabotd
```

La segunda orden debe imprimir `inactive` o `failed`; ese texto confirma la parada aunque el código de salida sea distinto de cero. Si lo iniciaste desde un terminal, detenlo con `Ctrl+C` en ese mismo terminal. No continúes si no puedes confirmar que el daemon quedó parado. Después, abre un terminal en la carpeta principal de la copia del código y ejecuta el instalador, que mostrará un único plan de retirada para revisar y confirmar:

```sh
scripts/install.sh --uninstall
```

Revisa el resumen de lo que se retirará y confirma. Si termina correctamente, se quitan los componentes de omaBOT que el instalador reconoce como propios y la carpeta de interfaz `omabot-web`. Se conservan los datos, la configuración, los registros, el resto de `XDG_DATA_HOME` y las credenciales del llavero.

Si también quieres retirar los datos, quita primero el lanzador: su registro está dentro de la carpeta de datos. En una terminal Bash, crea un directorio temporal privado y copia la CLI instalada. Mantén abierta esta misma terminal para los pasos siguientes:

```sh
retirada_dir=$(mktemp -d) &&
cp -- "$(command -v omabot)" "$retirada_dir/omabot"
```

Si falla la copia, detente y no retires nada. Después de copiarla, ejecuta la retirada normal:

```sh
scripts/install.sh --uninstall
```

Lee su salida antes de continuar. Solo sigue si confirma que retiró los componentes que aparecían en el plan. Si aparece «Desinstalación cancelada; no se ha quitado nada», un error o no puedes confirmar que terminó, detente y no abras el plan de retirada de datos. La cancelación puede terminar con código 0.

Cuando hayas confirmado en pantalla que terminó la retirada normal, simula la retirada de datos:

```sh
"$retirada_dir/omabot" uninstall --purge --simular
```

Si el plan coincide con la carpeta que quieres retirar, ejecuta la retirada y escribe la confirmación que pide:

```sh
"$retirada_dir/omabot" uninstall --purge
```

Mueve la carpeta de datos completa a la papelera, incluidos posibles encargos sin subir; no la borra hasta que vacíes la papelera. Revisa los detalles y los casos especiales en [llevar también los datos a la papelera](servicio.md#llevar-también-los-datos-a-la-papelera). Cuando termines, borra el ejecutable temporal con `rm -- "$retirada_dir/omabot"` y el directorio con `rmdir -- "$retirada_dir"`.

## Si algo no va

| Lo que ves | Qué hacer | Qué debería pasar |
| --- | --- | --- |
| El comprobador muestra «Falta:» con paquetes pendientes | Instala la orden que muestra (`pacman`, `apt` o `dnf`) y vuelve a ejecutar `scripts/entorno-linux.sh --build`. Si no reconoce el gestor, busca en la distribución qué paquete contiene cada elemento; para los requisitos completos, consulta [la guía de Linux](requisitos-linux.md). | «No falta nada de lo comprobado.» indica que ya puedes repetir `scripts/install.sh --build`. |
| El comprobador indica que el sistema usa musl o que su glibc es anterior a 2.34 | Para el paquete ya compilado, usa una distribución con glibc 2.34 o posterior; instalar paquetes no corrige esta incompatibilidad. Al compilar desde el código, la versión de glibc se adapta al equipo. | El paquete ya compilado puede arrancar en una distribución compatible. |
| No responde el inicio automático de la sesión | Abre una terminal dentro de tu sesión gráfica con tu usuario, sin `sudo` ni `su`, y repite el instalador. | El instalador puede consultar y preparar el servicio de usuario. |
| «Sin conexión con omabotd» | Ejecuta `"$HOME/.local/bin/omabot" service status`. Si el servicio está inactivo, puedes iniciarlo ahora con `"$HOME/.local/bin/omabot" service enable --ahora`; si no está instalado, ejecuta `"$HOME/.local/bin/omabot" service install` y después `"$HOME/.local/bin/omabot" service enable --ahora`. La ruta completa funciona aunque `~/.local/bin` aún no esté en `PATH`. Comprueba de nuevo el estado y consulta el error si alguna orden falla. | Con `"$HOME/.local/bin/omabot" service status` indicando `active (running)`, vuelve a abrir omaBOT; la app debería conectarse. Abrir la app no arranca un servicio parado. Al iniciar una sesión nueva, systemd puede arrancar el servicio si sigue habilitado; para evitarlo en futuras sesiones, ejecuta `systemctl --user disable omabotd.service`. |
| La IA que quieres usar aparece en «Necesitan un paso» | Sigue las instrucciones de su tarjeta como se explica en [Conectar un motor](#conectar-un-motor). Tras instalarla o iniciar sesión, pulsa «Volver a comprobar». | Cuando la IA aparezca en «Listas para usar», pulsa «Usar esta IA». |
| «Falta la clave» | En **Ajustes → Motores → Modelos**, introduce la clave del motor y pulsa «Probar conexión». | La prueba debería confirmar la conexión. La clave se guarda en el llavero. |
| No se confirma el guardado de la clave | Si el campo está bloqueado, pulsa «Comprobar guardado»: consulta el intento anterior sin volver a enviar la clave. Solo si quieres abandonar ese intento y empezar otro, pulsa «Cambiar la clave». | La guía continúa si omaBOT confirma que la clave se guardó. |
| El llavero rechaza el guardado porque está bloqueado | Desbloquea la colección de omaBOT en el gestor del llavero. Como este intento se rechazó, la clave se puede volver a guardar con «Guardar de nuevo». | La clave queda guardada en el llavero y la guía permite continuar. |
| La compilación no termina o muestra otro error | Conserva el mensaje final y consulta a quien te proporcionó la copia del código. No pegues claves ni contraseñas en el mensaje. | Podrán identificar el requisito o el fallo a partir del mensaje. |

No compartas tu clave de API ni una copia del llavero al pedir ayuda.
