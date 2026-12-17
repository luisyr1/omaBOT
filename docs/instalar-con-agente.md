# Instalar omaBOT con la ayuda de un agente

Esta guía es para un agente (Claude Code, Codex u otro) al que una persona ha pedido que
instale omaBOT en su equipo. Si lo instalas a mano, usa [la guía completa](instalar.md).

omaBOT está en fase **alfa**: puede fallar y cambiar sin aviso. Antes de empezar, cuéntale a la
persona que los bots se ejecutan con su usuario y pueden leer y cambiar sus ficheros, y que sus
encargos consumen la cuota o el saldo de la IA que elija. Los límites están en
[SECURITY.md](../SECURITY.md).

## Reglas

- Trabaja con el usuario normal. No uses `sudo` con los guiones de este repositorio.
- Pide permiso a la persona antes de instalar paquetes del sistema.
- No inicies sesión por ella ni le pidas claves en el chat: las escribe ella en la aplicación o
  en la CLI de su proveedor.
- No borres `~/.local/share/omabot` ni la configuración si algo falla.

## Pasos

Hace falta Linux x86_64 con una sesión gráfica y systemd de usuario, y unos 8 GiB libres para
compilar. Ejecuta todo desde una terminal de esa sesión, en la raíz de la copia del código.

1. Comprueba los requisitos. No instala nada.

   ```sh
   scripts/entorno-linux.sh --build
   ```

   Si falta algo, enseña a la persona la orden que propone e instálalo con su permiso.

2. Prepara la versión de Rust que pide el proyecto y repite la comprobación. La primera vez
   `cargo --version` la descarga; hasta entonces el comprobador avisa de que Cargo no funciona.

   ```sh
   cargo --version
   scripts/entorno-linux.sh --build
   ```

   No sigas hasta ver «No falta nada de lo comprobado».

3. Compila e instala para este usuario. Tarda varios minutos. `--yes` acepta el resumen: úsalo
   solo si la persona ya ha dicho que sí.

   ```sh
   scripts/install.sh --build --yes
   ```

   Debe terminar con «El servicio de omaBOT está activo y responde». Si no, no repitas
   `--build`: sigue [Si falla el primer arranque](instalar.md#si-falla-el-primer-arranque).
   Si esta revisión incluye `build:web`, el instalador también compila y publica la interfaz
   en `${XDG_DATA_HOME:-~/.local/share}/omabot-web`. Si no está disponible, lo indica y continúa
   sin la interfaz web.

4. Comprueba el resultado.

   ```sh
   "$HOME/.local/bin/omabot" --version
   "$HOME/.local/bin/omabot" doctor
   ```

5. Pide a la persona que abra **omaBOT** desde el menú de aplicaciones y elija su IA. Basta con
   una: por ejemplo, Claude Code o Codex con la sesión ya iniciada.
   Después puede hacer [su primer encargo](instalar.md#hacer-el-primer-encargo).

## Actualizar y desinstalar

- Actualizar, en tres pasos:
  1. Guarda antes una copia manual: [guardar una copia](instalar.md#guardar-una-copia).
  2. Actualiza: [consulta y elige la revisión](instalar.md#actualizar). Compila de nuevo en el equipo.
  3. Comprueba el resultado con `"$HOME/.local/bin/omabot" doctor`.
- Desinstalar: `scripts/install.sh --uninstall`. Retira la carpeta de interfaz `omabot-web` y
  conserva los datos y la configuración de omaBOT y las demás carpetas del usuario.
  Lee antes [qué se queda](instalar.md#desinstalar).

## Si algo falla

Mira [Si algo no va](instalar.md#si-algo-no-va) y los registros del servicio:

```sh
journalctl --user -u omabotd.service -n 50 --no-pager
```

`omabot bugreport` prepara un informe local y redactado. No se envía solo: la persona debe leerlo
antes de compartirlo.
