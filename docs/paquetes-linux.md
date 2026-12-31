# Paquetes Debian y RPM

Este corte prepara paquetes para Linux x86_64. La matriz prevista es Debian 12 y 13,
Ubuntu 24.04 y 26.04, y las dos últimas Fedora; ninguna se considera compatible hasta
que el integrador termine las pruebas reales en sistemas limpios. AppImage queda fuera.

El paquete instala los tres programas en `/usr/bin`, una unidad de usuario en
`/usr/lib/systemd/user`, el lanzador y los iconos en `/usr/share`. La interfaz web está
incrustada en `omabot`, no se instala como carpeta. El paquete no habilita ni arranca el
servicio ni modifica las sesiones de los usuarios.

En la sesión que vaya a usar omaBOT, ejecuta `omabot service enable --ahora`. Si hay una
unidad local, la orden indica su ruta y no la cambia: revísala y retírala solo si sabes
que corresponde. La activación verifica la unidad cargada y sus protecciones efectivas;
si la salida de systemd no permite acreditarlas, se detiene y explica el motivo. En
particular, el filtro efectivo se compara con los grupos expandidos por
`systemd-analyze` en ese mismo equipo. Se exige que `ExecStartEx` no tenga indicadores
de privilegios; si `systemctl show` omite una lista vacía, se consulta su tipo y valor
con `busctl` antes de activarla. Una muestra de systemd 262 x86_64 de servicios
temporales cubre el filtro, las familias y la forma de `ExecStartEx`; no acredita el
arranque de la unidad del paquete. Las demás versiones y la activación real siguen pendientes.

Al actualizar, el daemon que ya está en marcha sigue ejecutándose hasta que su usuario
lo reinicie. La app y `omabot status` avisan si detectan versiones distintas. Termina
primero los turnos y reinicia el servicio desde la sesión del usuario. Antes de migrar
una base existente, el daemon prepara una copia; si no puede hacerlo, falla sin migrar.
Conserva también una copia propia. No se promete volver a una versión anterior: una
base migrada puede ser incompatible y la restauración no es automática.

La desinstalación del paquete, incluida la purga de Debian, conserva datos,
configuración y credenciales del llavero. No detiene una instancia activa: cada
usuario debe detener y deshabilitar su servicio antes de retirar el paquete. La purga
del gestor de paquetes no es `omabot uninstall --purge`, que es una operación distinta.

## Construcción y pruebas para el integrador

No se ha cambiado la CI. En el entorno de construcción, con Rust, Node, las bibliotecas
gráficas y `dpkg-deb`, `dpkg-shlibdeps` y `rpmbuild` ya disponibles, preparar la web, los binarios y el
tarball Linux habitual. Construye el `.deb` en un entorno Debian y el `.rpm` en uno
Fedora, con sus respectivas bibliotecas; no reutilices un tarball compilado en otra
familia sin comprobar sus dependencias. Sustituye `VERSIÓN` por la versión exacta del workspace:

```sh
npm --prefix apps/desktop ci
npm --prefix apps/desktop run build
OMABOT_REQUIRE_WEB=1 cargo build --locked --release -p omabot-cli -p omabotd -p omabot-desktop --features omabot-desktop/custom-protocol
python3 -B scripts/release.py package --tag vVERSIÓN --output dist
python3 -B scripts/release.py verify-package dist --tag vVERSIÓN
python3 -B scripts/build_linux_packages.py --formato deb --tarball dist/omabot-VERSIÓN-linux-x86_64.tar.gz --salida dist/packages
python3 -B scripts/build_linux_packages.py --formato rpm --tarball dist/omabot-VERSIÓN-linux-x86_64.tar.gz --salida dist/packages
```

Se esperan los artefactos en `dist/packages/`. El guion no descarga ni instala
herramientas; si falta la requerida para el formato solicitado, se detiene. No utiliza
el empaquetador de Tauri: su versión 2.13 anuncia una descarga de un complemento
GStreamer al generar estos formatos. El tarball de entrada debe proceder de la misma
versión y haberse verificado con `verify-package` antes de usarlo.

`dpkg-shlibdeps` examina los tres binarios e imprime las bibliotecas y versiones
mínimas calculadas; `rpmbuild` calcula las dependencias RPM. Guarda también esas listas
(`dpkg-deb -f PAQUETE Depends` y `rpm -qpR PAQUETE`). Dependen de las bibliotecas del
sistema de construcción: registra distribución y versión y comprueba la instalación en
cada Debian, Ubuntu y Fedora de la matriz. Hasta realizar esas pruebas no hay versiones
de la matriz acreditadas.

Para cada artefacto, en un entorno con Python 3 y `dpkg-deb` y `dpkg-shlibdeps`, o
`rpm`, `rpm2cpio` y `elfdeps` (alternativamente `rpmdeps`), según el formato
(herramientas aportadas por el integrador, sin instalación automática):

```sh
python3 -B scripts/check_linux_package.py RUTA_AL_PAQUETE
python3 -B -m unittest discover -s scripts -p test_linux_package.py
```

La inspección exige una lista cerrada de archivos —sin GStreamer—, comprueba tipos,
propietarios y permisos, compara la unidad y el lanzador, y rechaza scripts y triggers.
En RPM también contrasta la cabecera, capacidades y contenido. Para ambos formatos
recalcula las dependencias a partir de los tres ejecutables y las compara con las
declaradas; requiere bibliotecas y herramientas del entorno de construcción. Las
equivalencias en otras distribuciones quedan pendientes de comprobar. No demuestra el
funcionamiento ni sustituye la revisión de procedencia.

En la máquina de destino, la prueba de instalación usa `--sin-recalcular-dependencias`:
valida las dependencias declaradas y mantiene las demás comprobaciones, pero no las
compara con las bibliotecas de esa máquina. La comparación debe hacerse en construcción.
El RPM aún no está firmado; se instala y actualiza con `dnf install -y RUTA_ABSOLUTA`,
sin desactivar la verificación de firmas. DNF conserva la política del destino para
paquetes locales: registra la política efectiva y el resultado de la instalación.
Que termine correctamente no demuestra que exista una firma válida. Si la política
exige firma y el paquete carece de ella, detén la prueba sin relajarla.

En una máquina desechable y limpia para cada sistema de la matriz, con las dependencias
de ejecución ya disponibles y **dos versiones distintas** del mismo paquete, ejecutar
como root para cada formato:

```sh
python3 -B scripts/test_linux_package_install.py --maquina-desechable ANTERIOR.deb NUEVO.deb
python3 -B scripts/test_linux_package_install.py --maquina-desechable ANTERIOR.rpm NUEVO.rpm
```

La prueba instala la versión anterior, crea datos ficticios, actualiza con un daemon
aislado activo, verifica el aviso, arranca la versión nueva, comprueba los datos y
prueba retirada en caliente y reinstalación. Puede dejar el sistema modificado si falla. La prueba
de base antigua está en `scripts/test_install_package.sh recuperacion`: requiere los
binarios de prueba ya compilados y comprueba la copia automática del daemon, además de
los casos de fallo seguro existentes. Ejecutarla en CI en una instancia aislada; no
apunta a la sesión habitual.

El integrador debe completar en cada sistema la prueba gráfica del lanzador e iconos,
la interfaz web sin carpeta externa, el registro del esquema `omabot`, la activación
en una sesión systemd de usuario y las propiedades efectivas, incluidas variantes y
drop-ins debilitados. Probar también dos usuarios, una unidad local previa, actualización
y retirada con sesión activa, conservación real de datos y llavero, y reinstalación.
Guardar versiones, paquetes, logs y resultados como artefactos; no publicar instaladores
ni declarar soporte antes de estas pruebas.
