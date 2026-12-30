# Actualizaciones de dependencias en Gitea

El repositorio de desarrollo vive en Gitea, así que Dependabot (un servicio de
GitHub) no sirve: copiar `.github/dependabot.yml` no programa nada ni abre PR.
En su lugar (#6) se usa **Renovate autoalojado** con la plataforma Gitea, que
Renovate soporta oficialmente.

**Estado: configuración preparada e inerte.** [renovate-pilot.json](renovate-pilot.json)
está en `docs/`, un nombre que Renovate no autodetecta, y no hay ningún
workflow, runner, cuenta técnica ni token que lo ejecute. Mientras no se copie a
`renovate.json` en la raíz y una persona configure el operador (abajo), no pasa
nada. Aun activado, no fusiona: sin automerge ni fusión de la plataforma.

## Qué propone

| Ecosistema | Archivos en alcance | Rama de grupo |
| --- | --- | --- |
| Cargo | `Cargo.toml` raíz, `crates/*`, `apps/desktop/src-tauri` y `Cargo.lock` | `parches-cargo` |
| npm | `apps/desktop/package.json` y `package-lock.json` | `parches-npm` |
| Acciones | `uses:` de `.gitea/workflows/` | `parches-acciones` |

- Solo parches SemVer, un PR agrupado por ecosistema, los lunes de 06:00 a
  07:59 UTC (la ventana limita cuándo propone; quien lo lance debe hacerlo
  dentro de ella). Como mucho tres PR abiertos a la vez.
- Desactivados: majors, minors, pins, digests, rollbacks, reemplazos y
  mantenimiento de lockfiles. Un parche puede actualizar el lockfile como parte
  del mismo PR: revisa también las transitivas.
- Etiquetas `tipo:chore` y `área:ci`. Sin tablero de dependencias, sin
  scripts de instalación de npm (`ignoreScripts`) y sin comandos posteriores.
- No toca contenedores ni runners de los workflows: la imagen de CI va por la
  variable `OMABOT_CI_OCI_IMAGE` fijada por digest, y Renovate la omite
  (`contains-variable`). Las referencias por SHA (`check-pr.yml`) tampoco se
  tocan.
- Para Cargo y npm, el piloto exige al menos siete días desde la publicación.
- Cada PR de Renovate pasa por la CI normal, incluido el job de licencias y
  avisos (`cargo deny`, ver `deny.toml`). La revisión y el merge son humanos.

## Edad mínima de versiones nuevas (#347)

`scripts/check.sh` compara `Cargo.lock` y `apps/desktop/package-lock.json` del árbol de
trabajo con `origin/main`. En el job de dependencias de CI, la referencia es el SHA de
la base del PR o el commit anterior de un push a `main`. El control no instala nada ni
consulta versiones ya presentes. Incluye actualizaciones de versión y dependencias
transitivas, aunque aparezcan en varias rutas de npm. No sustituye a `cargo deny`.

- El mínimo por defecto es **7 días completos de 24 horas**. Se puede ajustar con
  `OMABOT_MIN_DEP_AGE_DAYS` (variable del entorno local o del repositorio en Gitea).
- Consulta las fechas de publicación en las APIs de crates.io y npm. La caché local
  guarda solo fechas por versión en `${XDG_CACHE_HOME:-$HOME/.cache}/omabot-check/edad`.
  En CI el directorio es temporal. Un origen externo no verificable no se considera
  equivalente a una publicación del registro público.
- Si una versión nueva es demasiado reciente, siempre falla con su fecha, edad y
  umbral. Ante un fallo de conexión o falta de la referencia Git, avisa en local y
  falla en CI si no se puede verificar el resultado. Una fecha ausente o inválida
  no cuenta como fallo de conexión.
- Si el arreglo de un aviso de seguridad no puede esperar, la persona puede aceptar versiones
  exactas antes de plazo. Van en `EXCEPTIONS`, en el propio guion, con el aviso que corrigen y
  una caducidad; cualquier otra versión de la misma dependencia sigue sujeta al mínimo.
- Requiere Python 3.11 o posterior, sin paquetes adicionales. Para probarlo por
  separado, ejecuta `python3 scripts/edad-dependencias.py`.

## Comprobado

Con Renovate 44.239.1 instalado en una carpeta temporal, `HOME` limpio y sin
tokens:

```sh
renovate-config-validator --strict --no-global docs/renovate-pilot.json
# INFO: Config validated successfully against 1 file(s)
```

Y la extracción en una copia de ensayo con el JSON como `renovate.json`
(`renovate --platform=local --dry-run=extract`): detecta los ocho `Cargo.toml`,
`apps/desktop/package.json` y los seis workflows, y ningún otro manifiesto. Los
contenedores salen como `contains-variable`. Las acciones con URL completa
(`https://github.com/actions/...`) necesitan un token de GitHub de solo lectura
en el operador para resolver versiones (`github-token-required` sin él).

Queda sin comprobar la creación de PR reales en Gitea: requiere una cuenta
técnica y un ensayo autorizado.

## Activarlo (decisión humana)

1. Crear una cuenta técnica exclusiva en Gitea con permisos mínimos sobre este
   repositorio (leer código, crear ramas y PR, etiquetar). Sin permisos de
   fusión ni de administración, y con la rama `main` protegida.
2. Configurar el operador fuera del repo: `platform=gitea`, el endpoint,
   `autodiscover=false` con este único repositorio, el token de Gitea y, para
   las acciones, `GITHUB_COM_TOKEN` de solo lectura. Lista global de comandos
   posteriores vacía. Nada de eso va en el repositorio, en argumentos ni en logs.
3. Ensayo con `dryRun=full` sobre el repo, dentro de la ventana. Debe proponer
   grupos separados por ecosistema y ningún minor o major.
4. Copiar `docs/renovate-pilot.json` a `renovate.json` en la raíz en un PR
   propio, revisado, y programar el operador (cron o job manual del runner).

Documentación: [plataforma Gitea](https://docs.renovatebot.com/modules/platform/gitea/),
[validación](https://docs.renovatebot.com/config-validation/),
[modo local](https://docs.renovatebot.com/modules/platform/local/),
[Cargo](https://docs.renovatebot.com/modules/manager/cargo/),
[npm](https://docs.renovatebot.com/modules/manager/npm/) y
[workflows](https://docs.renovatebot.com/modules/manager/github-actions/).
