# Installation errors and recovery (English)

This page is a short English index of the errors and recovery steps that are
already documented in the Spanish guide [docs/instalar.md](instalar.md). It adds
no new errors and no new steps. If the two differ, the Spanish guide is the
reference.

Messages are quoted **exactly as they appear** in the terminal or the
application, in Spanish. The English column is a translation to help you
understand them. Search for the Spanish text when you need to match what you see.

> **Status:** there is no published release. No screenshots are included yet.

## Requirements check

| Message (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «falló node --version» | "node --version failed" | The checker found Node.js but could not run it. Run `node --version` in the same terminal and check the active version. The output must be a single line with the full version, for example `v22.12.0`. Then run the check again. | [instalar.md](instalar.md#instalar) |
| «Falta:» | "Missing:" | Install the packages the checker lists for your package manager (`pacman`, `apt` or `dnf`). Then run `scripts/entorno-linux.sh --build` again. | [instalar.md](instalar.md#si-algo-no-va) |
| «No falta nada de lo comprobado» | "Nothing checked is missing" | This is the success message. You can run `scripts/install.sh --build` from the same folder. | [instalar.md](instalar.md#si-algo-no-va) |

## Build and install

| Message (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «Falló la descarga de dependencias» | "Dependency download failed" | Shown with npm or Cargo. Your installed programs and service are not changed. Check the connection, DNS and proxy. Then repeat the command from the root of the same copy. | [instalar.md](instalar.md#instalar) |

## First launch

| Message (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «No se pudo arrancar omaBOT» | "omaBOT could not be started" | systemd did not confirm the start. The installation is incomplete. Keep the data and the log folder. Do not repeat `--build` and do not enable the service yourself. Run `systemctl --user status omabotd.service` and `journalctl --user -u omabotd.service -n 50 --no-pager`, then fix the cause shown in the logs. | [instalar.md](instalar.md#si-falla-el-primer-arranque) |
| «No se pudo obtener respuesta» | "No response could be obtained" | The service may be active, but the connection could not be verified. The installation is incomplete. Use the same steps as above. | [instalar.md](instalar.md#si-falla-el-primer-arranque) |
| «No responde el inicio automático de la sesión» | "The automatic session start does not respond" | Open a terminal inside your graphical session, as your own user (no `sudo` or `su`), and run the installer again. | [instalar.md](instalar.md#si-algo-no-va) |
| «Sin conexión con omabotd» | "No connection to omabotd" | Run `omabot service status`. If the service is inactive, start it with `omabot service enable --ahora`. If it is not installed, run `omabot service install` and then `omabot service enable --ahora`. Check the status again. When it shows `active (running)`, open omaBOT again. Opening the app does not start a stopped service. | [instalar.md](instalar.md#si-algo-no-va) |

## Connect an engine

Rows without «» are situations that instalar.md describes, not literal
messages. Their text is the situation's name as written there, and the
English is a description of it. The quoted buttons («…») are exact labels.

| Message, label or situation (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «Necesitan un paso» | "Need a step" | Follow the instructions on the engine's card. omaBOT does not run the command for you. After installing the engine or signing in, press «Volver a comprobar» ("Check again"). | [instalar.md](instalar.md#conectar-un-motor) |
| «Falta la clave» | "Key missing" | Go to **Ajustes → Motores → Modelos** ("Settings → Engines → Models"), enter the engine key and press «Probar conexión» ("Test connection"). The key is stored in the system keyring. | [instalar.md](instalar.md#si-algo-no-va) |
| No se confirma el guardado de la clave | "The key save is not confirmed" | If the field is locked, press «Comprobar guardado» ("Check save"). It checks the previous attempt without sending the key again. Press «Cambiar la clave» ("Change the key") only if you want to abandon that attempt and start another one. | [instalar.md](instalar.md#si-algo-no-va) |
| El llavero rechaza el guardado porque está bloqueado | "The keyring rejects the save because it is locked" | Unlock the omaBOT collection in your keyring manager. Because this attempt was rejected, you can save the key again with «Guardar de nuevo» ("Save again"). | [instalar.md](instalar.md#si-algo-no-va) |

## Update

| Message (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «No se pudo consultar la revisión del canal» | "The channel revision could not be checked" | Check the connection and access to the channel. If you set a cache folder (`XDG_CACHE_HOME`), make sure it is outside any Git repository. Then repeat the query. | [instalar.md](instalar.md#consultar-la-revisión-disponible-sin-instalar) |
| «Revisa la configuración de omaBOT» | "Check the omaBOT configuration" | Check the `[updates]` section of the configuration, then repeat the query. | [instalar.md](instalar.md#consultar-la-revisión-disponible-sin-instalar) |
| «No se pudo comprobar la versión del programa nuevo» | "The version of the new program could not be checked" | The installer stopped before asking for confirmation, before waiting for bots, and before replacing programs. Keep your installation and ask for a complete copy with a compatible installer. | [instalar.md](instalar.md#compatibilidad-del-instalador) |
| «No se pudo comprobar la versión instalada de omaBOT» | "The installed omaBOT version could not be checked" | Same as above: nothing was stopped or replaced. Keep your installation and ask for a complete copy with a compatible installer. | [instalar.md](instalar.md#compatibilidad-del-instalador) |
| «La versión anterior de omaBOT vuelve a estar en marcha» | "The previous omaBOT version is running again" | You are still using the previous version. Fix the error before trying again. | [instalar.md](instalar.md#si-falla-la-actualización) |
| «No se pudo completar la recuperación» / «Hay una instalación interrumpida» | "The recovery could not be completed" / "An installation was interrupted" | Keep the log and the previous copy, if one was created. The database is not restored automatically. If its schema changed, do not start the previous version with that database. Keep the start lock, if there is one. Before reinstalling, uninstalling or starting, follow the recovery steps in the Spanish service guide, [servicio.md](servicio.md#si-se-interrumpe-la-instalación). | [instalar.md](instalar.md#si-falla-la-actualización) |

## Uninstall

| Message (exact text) | English | What to do | Source |
| --- | --- | --- | --- |
| «Desinstalación cancelada; no se ha quitado nada» | "Uninstall cancelled; nothing was removed" | Stop. Do not open the data removal plan. The exit code can be 0 even when the uninstall was cancelled. | [instalar.md](instalar.md#desinstalar) |

If you see an error or cannot confirm that a step finished, stop and keep
the log. Do not paste keys or passwords in a message or report.

## Limits of this page

- It only covers messages and steps that are already in
  [docs/instalar.md](instalar.md). Other errors are not listed here.
- The Spanish text is what the application and terminal show. The English
  is a translation.
- It has not been tested end to end on a clean Omarchy desktop.
