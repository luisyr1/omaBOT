# Forja de omaBOT

El crate `omabot-forge` ofrece el trait asíncrono `Forge`. El daemon puede usar un
`Box<dyn Forge>` por bot para consultar su identidad, abrir y gestionar issues y
PR, comentar y enviar revisiones. `RepoRef` se serializa como
`propietario/nombre`. Los tipos de dominio usan Serde y los adaptadores traducen
las peticiones y respuestas de cada forja.

## Adaptadores

- `GitHub::new` usa la API REST de github.com. `GitHub::with_base_url` recibe la
  raíz de la API. En GitHub Enterprise Server incluye la ruta `/api/v3`.
- `Gitea::new` usa la API v1 de Gitea y Forgejo. Acepta la URL de la instancia,
  una instalación bajo una subruta o la URL completa de su API `/api/v1`.
- `GitLab::new` usa la API v4 de GitLab. Acepta la URL de la instancia, una
  instalación bajo una subruta o la URL completa de su API `/api/v4`; autentica
  con la cabecera `PRIVATE-TOKEN`. `RepoRef` admite namespaces anidados para GitLab, por
  ejemplo `grupo/subgrupo/proyecto` (namespace `grupo/subgrupo`, proyecto
  `proyecto`). Issues y merge requests usan sus números internos (`iid`), y las
  solicitudes de merge incluyen el SHA esperado para que GitLab rechace una
  cabecera que haya cambiado. Los resultados de CI proceden de los estados que
  GitLab publica para el commit. La API de GitLab no expone las revisiones como
  eventos equivalentes a GitHub: las aprobaciones se leen del endpoint de
  aprobaciones y los comentarios en línea de las discusiones.
- GitHub admite el campo `draft` al abrir un PR. Gitea y Forgejo usan por defecto
  los prefijos de título `WIP:` y `[WIP]`. El adaptador añade `WIP: ` al
  solicitar un borrador y devuelve el título que confirme la forja. En una
  instancia con prefijos personalizados, comprueba el campo `draft` del PR
  devuelto para saber si la forja lo reconoció como borrador.
- `mark_pull_request_ready` pasa un PR de borrador a listo para revisión (si ya lo está, no
  cambia nada). GitHub no lo permite por REST: usa la mutación GraphQL
  `markPullRequestReadyForReview` con el `node_id` del PR, en `<raíz>/graphql` (o
  `/api/graphql` en GitHub Enterprise Server). En Gitea y Forgejo quita el prefijo `WIP:` o
  `[WIP]` del título con `PATCH …/pulls/{n}`.
- Los listados recorren las páginas e incluyen todos los estados si no se
  especifica un filtro. El listado de issues admite filtros por estado,
  etiquetas (`IssueFilter::labels`, todas a la vez) y asignación. Las etiquetas
  se piden a la forja separadas por comas y, además, se comprueban en local, así
  que el resultado es el mismo aunque la forja las combine con «o». El detalle del PR incluye la posibilidad de fusión
  que comunica la forja y el estado de CI del SHA de cabecera. En GitHub se
  combinan los estados de commit y los *check runs*, incluidos los de Actions.
  En Gitea y Forgejo se usa el estado combinado de commit. La posibilidad de
  fusión puede quedar pendiente de cálculo en la forja. El estado de CI resume
  los resultados publicados y no sustituye las reglas de protección de rama.

### Peticiones condicionales (#390)

`prsync`, la CI que vigilan las rutinas y `task_check` leen los mismos PR, revisiones, estados
y *check runs* cada pocos segundos. Todos los GET que devuelven JSON (también cada página de un
listado) pasan por una caché de respuestas condicionales (`omabot-forge/src/cache.rs`):

- una respuesta 2xx con `ETag` o `Last-Modified` se guarda con su cuerpo y, si traía
  `Link: rel="next"`, con esa marca (un 304 no la repite);
- el siguiente GET a la misma URL con el mismo token manda `If-None-Match` (o, sin ETag,
  `If-Modified-Since`); con un **304** se devuelve el cuerpo guardado: no se descarga otra vez,
  y en GitHub una petición condicional autenticada que acaba en 304 no gasta cuota;
- quien decide si algo ha cambiado es siempre la forja: lo guardado nunca se sirve sin
  preguntar, así que no hay datos viejos;
- la caché es del proceso (el daemon construye un adaptador por llamada), vive solo en memoria
  y separa las entradas por token con una huella de semilla aleatoria: no guarda credenciales.
  Tiene tope (1024 respuestas, 32 MiB; una de más de 4 MiB no se guarda) y, al pasarlo, sale
  la que lleva más tiempo sin usarse. Las escrituras (POST, PATCH…) y los logs no pasan por
  ella.

`omabot doctor` (`forge.cache`) da cuántas consultas se han hecho con validador y cuántas
han acabado en 304 desde que arrancó el daemon.

`reqwest` usa JSON y TLS con rustls. `ForgeError` distingue fallos de
autenticación, recursos ausentes, límites de peticiones, conflictos, otras
respuestas de la API y fallos de transporte. La espera que devuelve
`RateLimited` se expresa en segundos cuando la forja aporta ese dato.

## Identidad por bot

Cada bot tiene su cuenta y su propia credencial. El daemon entrega la
credencial al construir el adaptador y puede consultar `whoami` para comprobar
qué cuenta la forja atribuye a sus acciones. La cabecera de autenticación se
marca como sensible y la salida de `Debug` oculta la credencial. El adaptador
mantiene las peticiones en la URL de API configurada y desactiva las
redirecciones HTTP.

## Fusión con aprobación humana

**El daemon solo puede llamar a `merge_pull_request` después de comprobar una
aprobación humana explícita para ese repositorio, PR y SHA. Ninguna herramienta
de bot puede llamarlo directamente.** Si cambia el SHA, hace falta una nueva
aprobación. El adaptador envía el SHA aprobado en la petición para que la
forja pueda rechazar el merge si la cabecera ha cambiado.

La aprobación es la petición `approve_merge {task_id, head_sha}` de un cliente humano (app o
CLI), que queda registrada en `merge_approvals`; el daemon vuelve a leer el PR, comprueba que
la cabecera es la aprobada y que la CI está en verde, y fusiona con la credencial del
complemento. Ver `docs/nucleo.md`, «PR listo y aprobación del merge».

Una revisión de bot y un CI correcto aportan información para esa decisión.
El método devuelve `Merged` cuando la forja confirma la fusión o `Queued`
cuando la acepta en su cola.

## Complementos del daemon

`omabotd` registra las forjas como complementos (`github` y `gitea`): configuración no secreta en
SQLite, token en el llavero del sistema y `whoami` para «Probar conexión». Cada bot tiene una lista de
complementos permitidos (`plugin:<id>`). Las herramientas `issue_create` y `pr_status` actúan con uno de
ellos y su identidad. `merge_pull_request` sigue fuera de su alcance. Ver `docs/herramientas.md`.

### Etiquetas y asignaciones (#66)

| Método | GitHub | Gitea y Forgejo |
|---|---|---|
| `add_labels(repo, n, nombres)` | `POST …/issues/n/labels` con nombres | resuelve nombre → id y manda ids |
| `remove_label(repo, n, nombre)` | `DELETE …/issues/n/labels/{nombre}` | resuelve el id y `DELETE …/labels/{id}` |
| `assign_issue(repo, n, cuentas)` | `POST …/issues/n/assignees` | lee la issue y `PATCH` con la unión |
| `unassign_issue(repo, n, cuentas)` | `DELETE …/issues/n/assignees` | lee la issue y `PATCH` con la resta |

- En Gitea y Forgejo las etiquetas se manejan por id. El adaptador lee las del repositorio y,
  si el propietario es una organización, también las de esta (`GET /orgs/{org}/labels`), y
  busca el nombre exacto o, si no está, sin distinguir mayúsculas. Si alguna no existe,
  `add_labels` devuelve `ForgeError::UnknownLabels` con los nombres que faltan y no pone
  ninguna.
- `remove_label` no falla si la issue no tiene la etiqueta (ni si no existe en el repositorio).
- `assign_issue` añade cuentas a las que ya hay; `unassign_issue` solo quita las indicadas.
  En Gitea la API sustituye la lista entera, por eso se lee antes la issue.
- `Issue::has_label` y `Issue::assignees_logins` ayudan a filtrar sin distinguir mayúsculas. `Forge::list_reviews` devuelve las revisiones enviadas de un PR y omite las
pendientes, las descartadas y las peticiones de revisión. `Review::commit_id` es el commit
revisado cuando la forja lo da (GitHub y Gitea lo dan).

## Webhooks de forja (#142)

El receptor está **desactivado por defecto**. Se configura desde el socket
administrativo de omaBOT y admite un complemento de forja activo y una lista
explícita de repositorios. El complemento debe ser el que usa la tarea para
sincronizar su PR. Para activarlo, elige su ID e introduce un secreto aleatorio
(compártelo solo con las instalaciones y los administradores de esos webhooks).

```sh
omabot webhooks complementos
omabot webhooks activar ID-COMPLEMENTO equipo/proyecto,equipo/otro
omabot webhooks estado
```

La CLI lee el secreto sin eco (o de stdin) y el daemon lo guarda en el llavero.
El estado no muestra el secreto y SQLite solo guarda una referencia opaca
junto con la configuración del receptor. La activación se restaura al arrancar
si el secreto sigue disponible y la dirección se puede abrir. Para rotarlo,
cambiar de complemento o de repositorios, ejecuta `omabot webhooks desactivar`
y vuelve a activar con un secreto nuevo, que también tendrás que poner en la
forja. Desactivar cierra la escucha y retira el secreto del llavero.

- **Gitea local**. Crea un webhook de tipo Gitea, método POST y contenido
  JSON, hacia `http://127.0.0.1:8750/webhooks/gitea`. Elige PR, revisiones y
  estados de commit. Si tu versión ofrece sucesos de ejecución o trabajo de
  Actions, también se aceptan. La entrega de prueba sintética de Gitea es un
  `push`: se descarta con 204. Para probar la reconciliación, modifica un PR
  asociado a una tarea.
- **GitHub**. Usa un webhook con contenido `application/json` y eventos de
  PR, revisión y estado de commit (o *check runs*, *check suites* y
  ejecuciones de Actions). La ruta local es
  `http://127.0.0.1:8750/webhooks/github`. Elige tu túnel o proxy HTTPS para
  publicar **solo** esa ruta. Conserva las cabeceras de la forja y el cuerpo
  sin transformar.
- **Gitea en otra máquina o contenedor**. `127.0.0.1` debe ser accesible
  desde el proceso de Gitea para la entrega directa. Si no comparte el espacio
  de red, usa un proxy hacia el receptor o indica expresamente la IP y el
  puerto como último argumento de `activar`. El listener sirve HTTP, no TLS.
  Si Gitea restringe destinos de webhooks, autoriza solo el host y puerto
  elegidos en `ALLOWED_HOST_LIST`. La sección es `[security]` en
  [versiones recientes de Gitea](https://docs.gitea.com/administration/config-cheat-sheet/#security-security)
  y `[webhook]` en versiones anteriores.

El daemon verifica HMAC-SHA256 sobre los bytes recibidos
(`X-Gitea-Signature` o `X-Hub-Signature-256`, según la ruta). La respuesta
no contiene detalles. `401` indica firma ausente o inválida, `413` cuerpo
de más de 1 MiB, `204` entrega ignorada o repetida y `202` entrega admitida
en la cola, no confirmación de que la tarea haya cambiado. Si la cola está
llena devuelve `503`. La deduplicación retiene en memoria hasta 4096 firmas
válidas durante cinco minutos. No sobreviven a un reinicio o a desactivar
el receptor.

Las entregas señalan el PR por número o, si la CI solo informa de un commit,
por la última cabecera de PR que omaBOT conoce. Si no hay asociación (por
ejemplo, un estado de un fork o todavía no se ha observado esa cabecera), el
sondeo sigue siendo el respaldo. Se consulta siempre la API de la forja y no
se usa el estado declarado en la entrega. El sondeo se mantiene con
`OMABOT_PR_SYNC_SECS`. No se añade un disparador HTTP genérico para rutinas.

Formatos oficiales de [Gitea](https://docs.gitea.com/usage/repository/webhooks/)
y [GitHub](https://docs.github.com/en/webhooks/webhook-events-and-payloads).
