# Ensayar un paquete de release

El workspace mantiene una única versión SemVer en `[workspace.package].version`
de `Cargo.toml`, `apps/desktop/src-tauri/tauri.conf.json` y
`apps/desktop/package.json`. `scripts/release.py check` exige que coincidan y
que la etiqueta introducida tenga la forma exacta `v<versión>`. El número
actual (`0.1.0-alpha.2`) solo se sube cuando la persona ha decidido publicar.

## Antes del primer ensayo

- **Gitea:** en el pie de página de la forja o en **Administración del sitio →
  Información**, apunta la versión instalada. No se fija aquí una versión
  mínima: en **Acciones** del repositorio debe aparecer la opción para ejecutar
  un flujo manual. Si no aparece, pide a quien administra Gitea que habilite
  Actions o revise la versión/configuración.
- **Runner:** en **Administración del sitio → Actions → Runners** mira qué
  runner atiende la etiqueta `linux-ci-amd64` y apunta su versión. El ensayo
  imprime también `GITEA_ACTIONS_RUNNER_VERSION` en el primer job. No necesita
  permisos de escritura: el workflow usa únicamente `contents: read`.
- **Imagen de compilación:** en el repositorio abre **Configuración → Actions →
  Variables** y revisa `OMABOT_CI_OCI_IMAGE`. Debe estar fijada por digest y ser
  la imagen descrita en la guía de CI. Esa imagen
  comprueba Rust `1.100.1` y Node.js 20. El workflow no instala paquetes ni
  cambia la imagen; el CHANGELOG solo necesita git y Python.

Guarda la versión de Gitea, la del runner y el digest de la imagen junto con el
resultado del ensayo. La imagen OCI compartida se prepara según la guía de CI;
no cambies la variable a una imagen sin digest.

## Ejecutar el ensayo

En Gitea abre **Acciones → Preparar release → Ejecutar workflow**. Introduce,
por ejemplo, `v1.2.3`, después de haber puesto `1.2.3` en los tres ficheros de
versión de una rama que quieras comprobar. El flujo manual comprueba la etiqueta
y las versiones, genera el CHANGELOG desde los commits con `scripts/changelog.py`, compila
el frontend y los binarios release, empaqueta y verifica los ficheros. Al final
sube el artefacto `release-package` para descargarlo.

Este workflow solo se dispara manualmente, pide permiso de lectura y no tiene
código que cree una release. No crea etiquetas, borradores ni publicaciones.
El ensayo no sustituye la decisión posterior de la persona sobre cualquier
proceso de publicación.

Las pruebas unitarias no compilan ni necesitan binarios reales: crean ejecutables
ficticios en una carpeta temporal y ejecutan las tres subórdenes de la CLI.
También validan todos los workflows con PyYAML si está instalado; cuando falta,
esa prueba se omite sin instalar paquetes ni cambiar la imagen de CI.

```sh
python3 -B -m unittest discover -s scripts -p 'test_release.py'
```

Para preparar un paquete local se necesitan el historial completo de git y los binarios release.
Tras generar el CHANGELOG y compilar, pasa la etiqueta por el entorno:

```sh
python3 -I scripts/changelog.py --output CHANGELOG.md
(cd apps/desktop && npm ci --no-audit --no-fund && npm run build)
OMABOT_REQUIRE_WEB=1 cargo build --locked --release --workspace --features omabot-desktop/custom-protocol
OMABOT_RELEASE_TAG=v1.2.3 python3 -I scripts/release.py package --target target/release --output dist
OMABOT_RELEASE_TAG=v1.2.3 python3 -I scripts/release.py verify-package dist
```

El tarball incluye un `install.sh` ejecutable, los tres binarios, el lanzador y
sus iconos, la unidad systemd de usuario, los auxiliares de copia y recuperación y
`scripts/entorno-linux.sh`, que comprueba los [requisitos del sistema](requisitos-linux.md),
además de `LICENSE` y `CHANGELOG.md`. El verificador comprueba el inventario y los
permisos dentro del tarball y
que la carpeta contenga solo el tarball esperado, `CHANGELOG.md` y
`SHA256SUMS`, que las sumas cuadren y que el CHANGELOG externo coincida byte a
byte con el del tarball. No incluye rutas de la máquina que lo creó.

`npm run build` debe ejecutarse antes de compilar: genera también la web, que viaja
dentro del programa `omabot`.

## Comprobar el artefacto descargado

Abre un terminal dentro de la carpeta de artefactos descargada y ejecuta:

```sh
sha256sum --check SHA256SUMS
tar -tzf omabot-*-linux-x86_64.tar.gz
```

El primer comando debe marcar todos los ficheros como `OK`. El segundo lista el
contenido del tarball. Descomprímelo, entra en la carpeta resultante y ejecuta
`./install.sh`. La instalación es por usuario y no requiere el código fuente.
El mismo paquete permite desinstalar con `./install.sh --uninstall`. Consulta
[el servicio de usuario](servicio.md) para actualizaciones y copias.

## Si falla el ensayo

Si falla antes de subir el artefacto, conserva el enlace de la ejecución y el
log del primer paso rojo. Corrige el problema en una revisión nueva y ejecuta
otra vez el flujo manual. Si el artefacto se subió, pero falla una suma o el
contenido no es el esperado, no lo uses: descarga el log, corrige el fallo y
vuelve a ejecutar el ensayo. Este flujo no crea una release a medias.

La generación real del CHANGELOG en una ejecución de Gitea y la descarga de un
artefacto quedan pendientes hasta que la persona decida iniciar el ensayo.
