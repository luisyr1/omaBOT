# Seguridad

Cómo avisar de una vulnerabilidad de omaBOT y qué puedes esperar de él. El detalle técnico
está en el [modelo de amenazas](docs/amenazas.md) y en los
[invariantes y sus huecos](docs/invariantes.md).

## Versiones que se atienden

omaBOT está en fase alfa. Solo se corrige la rama
`main`. Antes de avisar, comprueba si el fallo sigue en su último commit. Si no puedes, avisa
igualmente e indica el commit que usas.

## Cómo avisar

**No abras una issue ni un PR con los detalles de una vulnerabilidad**: pueden ser públicos
antes de que haya un arreglo.

Usa los [avisos privados de seguridad](https://github.com/luisyr1/omaBOT/security/advisories/new) del repositorio en GitHub
(**Security → Report a vulnerability**). Solo los ve quien mantiene el proyecto. Necesitas una
cuenta de GitHub.

## Qué incluir

- El commit o la versión, el sistema y el motor que usas (Claude Code, Codex, Grok…).
- Qué consigue quien lo aproveche y qué necesita antes: por ejemplo, poder comentar en una
  issue, o ejecutar ya procesos con tu usuario.
- Los pasos mínimos para reproducirlo. Si puedes, con el motor falso (`OMABOT_ENGINE=fake`) y
  un directorio de datos temporal.
- El resultado que obtienes y el que esperabas.

No mandes secretos, conversaciones ni datos personales, tuyos o de otros. `omabot bugreport`
crea un informe local y redactado, pero la redacción puede dejar pasar algo: léelo entero
antes de adjuntarlo.

Investiga solo en equipos, cuentas y repositorios tuyos o para los que tengas permiso.

## Qué esperar después

1. Alguien del proyecto intenta reproducirlo y te dice si lo considera una vulnerabilidad, un
   error normal o un límite conocido, y por qué.
2. Si lo es, se prepara el arreglo y se acuerda contigo cuándo contar los detalles.
3. Al publicarlo, se te menciona solo si quieres.

No hay plazos comprometidos de respuesta ni de arreglo, ni recompensas.

## Lo que omaBOT no garantiza

Conviene saberlo antes de usarlo:

- **Los motores corren con tu usuario.** Lo que ejecuta un bot puede leer y cambiar lo mismo
  que tú. Los worktrees separan el trabajo de cada tarea, pero no son una caja de arena.
  Algunos motores traen la suya, pero omaBOT no añade un aislamiento propio para todos.
- **Ser tu usuario no demuestra que seas tú.** El socket local rechaza a otros usuarios del
  sistema, y alguna operación comprueba además qué proceso la pide. Nada de eso acredita que
  haya una persona delante: los bots también corren con tu usuario. En particular, aprobar una
  fusión todavía no exige la confirmación humana que decide el
  [ADR 0007](docs/adr/0007-autorizacion-humana-no-es-uid.md).
- **Los permisos y el suelo de seguridad miran la orden, no lo que hace el programa por
  dentro.** Un script puede hacer más de lo que se ve en su nombre. Además, `codex exec` y Grok
  no pasan por el puente de permisos de omaBOT.
- **La inyección de prompts se reduce, no se elimina.** Una issue, una web o un fichero pueden
  intentar dar órdenes a un bot. El escáner es heurístico y no ve lo que el motor lee por su
  cuenta.
- **La redacción de secretos busca valores y patrones conocidos.** No reconoce un secreto
  codificado o repartido en trozos.

No des a un bot acceso a nada que no puedas permitirte exponer o perder.

## Qué cuenta como vulnerabilidad

Interesa, por ejemplo:

- Que otro usuario del sistema, o alguien desde la red, pueda usar el daemon o la API local
  sin autorización.
- Que contenido de fuera consiga algo que omaBOT dice que impide: saltarse el suelo de
  seguridad en una orden que debería reconocer, usar una herramienta no concedida o hacer que
  una tarjeta de aprobación muestre algo distinto de lo que se va a ejecutar.
- Que un secreto guardado en el llavero acabe en el log, en la base de datos, en un mensaje o
  en la forja.
- Que se pueda fusionar un SHA distinto del aprobado.

Queda fuera:

- Los límites descritos arriba, sin nada nuevo. Si encuentras una forma de agravarlos o de
  aprovecharlos desde fuera, sí interesa.
- Un equipo ya comprometido: alguien que controla tu sesión, puede depurar tus procesos o
  sustituir los binarios.
- Fallos de los motores, los modelos, la forja u otros programas de terceros. Avisa a quien los
  mantiene; si omaBOT los agrava, avisa también aquí.
- Respuestas equivocadas o inadecuadas de un modelo que no saltan ninguna protección. Puedes
  abrir una issue normal.
- Configuraciones que quitan protecciones a propósito, como exponer la API local a la red con
  un proxy.
