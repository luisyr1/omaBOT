# omabot-git para Arch x86_64

La receta sigue la rama `main` del canal de desarrollo descrito en
`docs/instalar.md`. La versión combina el número de commits y el SHA corto.
Se necesita acceso a la forja. El código Git cambia con la rama y por eso
usa `SKIP`. npm y Cargo usan los archivos de bloqueo del repositorio.

El paquete incluye la CLI, el daemon, el escritorio con la interfaz embebida,
el lanzador, seis iconos, LICENSE y NOTICE. Solo se adapta la copia de la
unidad de usuario para ejecutar `/usr/bin/omabotd`. No se activa ningún
servicio ni se cambia el manejador predeterminado de enlaces. Una unidad
previa en la configuración del usuario puede tener prioridad. Git se usa
también en ejecución, al igual que WebKitGTK 4.1 (`webkit2gtk-4.1`).
Los motores externos y el llavero son opcionales.

## Instalar y usar en Arch/Omarchy

Desde la raíz de una copia del repositorio, como usuario normal, construye e
instala el paquete con:

```sh
cd packaging/arch
makepkg -si
```

`makepkg` descarga la rama `main` indicada en el PKGBUILD, compila y pide a
Pacman que instale el paquete y sus dependencias. No uses `sudo makepkg`.
El paquete incluye la unidad `omabotd.service`, pero no la activa. Para
arrancar el servicio de usuario y habilitarlo en los siguientes inicios de
sesión:

```sh
systemctl --user enable --now omabotd.service
omabot doctor
```

`omabot doctor` muestra qué comprobaciones pasan y qué falta configurar. Si
prefieres ejecutar el daemon en primer plano, no habilites el servicio: abre
una terminal con `omabotd` y, desde otra terminal de la misma sesión, ejecuta
`omabot doctor`. Detén el daemon con Ctrl+C. `--sin-servicio` es una opción de
`scripts/install.sh` para preparar una instalación desde código fuente; no es
una opción de `makepkg` ni de Pacman.

Para actualizar el paquete, vuelve a la copia del repositorio y repite
`makepkg -si` desde `packaging/arch`; acepta la actualización que proponga
Pacman. Para desinstalarlo, primero detén y deshabilita su servicio si estaba
activo, y después retíralo con Pacman:

```sh
systemctl --user disable --now omabotd.service
sudo pacman -R omabot-git
```

Si nunca habilitaste el servicio, omite la orden de `systemctl`. La retirada
del paquete no borra los datos y la configuración de tu usuario.

El instalador de #99 comprueba mediante `scripts/entorno-linux.sh` que
esté disponible `libayatana-appindicator3.so.1` para el icono de la bandeja.
En Arch corresponde a `libayatana-appindicator`. La receta no la declara
y #99 no especifica que el paquete de Arch deba exigirla.

## Comprobación local sin red

Desde la raíz, como usuario sin privilegios, ejecuta
`python3 -B packaging/arch/test-package.py`. Usa un directorio temporal,
tres binarios ficticios y copias de los recursos del repositorio. En Arch
x86_64 con makepkg, fakeroot y bsdtar, reempaqueta sin resolver dependencias,
extrae el archivo y comprueba los metadatos y los motores opcionales.
La consulta de paquetes instalados se sustituye por un comando vacío.
En otros entornos ejecuta directamente `package()` con Bash y GNU coreutils.
La prueba exige `depend = webkit2gtk-4.1` en `.PKGINFO` o, sin makepkg,
`webkit2gtk-4.1` en `depends` de la receta. Una copia que solo lo declare
en `makedepends` u `optdepends` falla.
En ambos casos compara los 13 archivos y sus permisos y valida el lanzador
si está disponible `desktop-file-validate`.

## Validación pendiente en Arch limpio

La prueba local `test-package.py` valida una receta y un contenido simulado;
no demuestra que una compilación real funcione. Para la validación real,
prepara un entorno Arch desechable y limpio con base-devel, las dependencias
de la receta y namcap instalados de antemano. No instales paquetes durante
esta comprobación. Como usuario sin privilegios, con HOME temporal y acceso
a la forja, a rustup, a crates.io y a npm, indica la ruta absoluta de la copia
del repositorio cuya receta quieres evaluar y ejecuta en una sesión Bash:

```bash
set -eu
revision=/ruta/absoluta/a/la/copia
mkdir comprobacion-arch
cd comprobacion-arch
cp "$revision/packaging/arch/PKGBUILD" "$revision/packaging/arch/verify-namcap.py" .
export PKGDEST="$PWD/paquetes" BUILDDIR="$PWD/build" SRCDEST="$PWD/fuentes" LC_ALL=C
mkdir "$PKGDEST" "$BUILDDIR" "$SRCDEST"
makepkg --cleanbuild --noconfirm --nosign
git -C "$BUILDDIR/omabot-git/src/omabot" rev-parse HEAD
python3 -B verify-namcap.py PKGBUILD --from-makepkg
```

Conserva el SHA impreso: la receta descarga `main`, que puede haber avanzado
respecto a la copia de la receta. Los directorios nuevos evitan reutilizar
un paquete previo y `set -e` detiene la secuencia si falla la compilación.
El script consulta `makepkg --packagelist`, excluye el paquete de depuración
y exige una sola ruta del paquete principal. También admite esa ruta como
segundo argumento explícito.

`verify-namcap.py` exige que exista
`namcap`, valida tanto PKGBUILD como ese paquete y falla si namcap devuelve
error o emite cualquier diagnóstico. Después compara la lista de archivos
del mismo paquete, sus tipos y permisos con los 13 archivos esperados y sus
tres metadatos. Así no se confunde una salida de error con una validación limpia
ni se selecciona un paquete antiguo mediante un glob. `test_namcap.py`
simula éxito, diagnósticos, errores de proceso e inventario incompleto; no
reemplaza la ejecución de namcap en Arch.

La validación real descrita aquí sigue pendiente. La prueba ficticia omite la
descarga, `pkgver()` y `build()`; no verifica la compilación con el Rust de
`rust-toolchain.toml`, las bibliotecas enlazadas, la instalación ni el
arranque. Tampoco publica en AUR.
