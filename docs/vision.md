# omaBOT — visión y arquitectura (borrador v0)

## Principios

1. **Un único interlocutor.** La persona habla con el *Coordinador*. El Coordinador planifica,
   crea bots, reparte tareas, junta los resultados y solo pregunta cuando hace falta una decisión humana.
   Los demás bots son visibles (canales, mascotas), pero no hace falta hablar con ellos.
   «Coordinador» no es un papel cableado: es una **posición** (el bot principal, `is_front`, uno a
   la vez) más unas **capacidades** (`coordination` y complementos). Cualquier bot puede serlo, y los
   bots no son solo de desarrollo: también hay asistentes de oficina y personales. La identidad de
   cada bot vive en ficheros de su workspace (`SOUL.md`, `AGENTS.md` y, si quiere, `MEMORY.md`),
   más un `USER.md` común sobre la persona; lo que puede hacer son capacidades explícitas.
2. **Que vuele.** Núcleo en Rust: arranque < 50 ms, la UI pinta antes de que llegue nada de red,
   todo en streaming y nada que bloquee el hilo de la UI. La latencia del modelo no la controlamos,
   pero sí que todo lo demás sea instantáneo.
3. **En todas partes, nativo donde está.** El núcleo (`omabotd`) es multiplataforma. Las integraciones de
   escritorio son capas por plataforma; en Omarchy, la integración con Hyprland y el shell es de primera.
4. **Los bots se programan el servicio.** El MVP es un equipo que trabaja sobre su propio repo:
   issues → worktree → PR → review → **merge humano**.
5. **Adorables.** Cada bot tiene una mascota con estados animados. El protocolo emite estados desde el día 1.

## Componentes

```
           ┌──────────────── UI(s) ────────────────┐
           │ plugin shell Omarchy · app escritorio │
           │ · CLI/TUI · móvil (más adelante)      │
           └──────────────┬────────────────────────┘
                          │ socket local (JSON-lines / eventos)
┌─────────────────────────▼──────────────────────────────────┐
│ omabotd (Rust, tokio)                                      │
│  ├─ coordination  : bot principal + herramientas bot_*     │
│  ├─ bots/channels : identidad, alma, capacidades, canales  │
│  ├─ engines       : claude / codex / grok vía ACP o JSON   │
│  ├─ forge         : Gitea + GitHub (trait Forge)           │
│  ├─ routines      : cron / webhooks / eventos              │
│  ├─ permissions   : aprobaciones, reglas por bot           │
│  └─ store         : SQLite (WAL) + log de eventos          │
└────────────────────────────────────────────────────────────┘
```

### Herramientas del Coordinador (inspiradas en las `bot_*` de Grok Bot)
`bot_create`, `bot_list`, `bot_send`, `bot_await_turn`, `bot_transcript`, `task_create`,
`issue_create`, `pr_status`, `ask_human`.

### Estados de mascota (en el protocolo)
`idle`, `listening`, `thinking`, `working`, `waiting_approval`, `blocked`, `error`, `celebrating`, `sleeping`.

## Flujo del MVP

1. Hablas con el Coordinador («añade soporte para Telegram»).
2. El Coordinador lo descompone y abre issues en la forja con su identidad.
3. Asigna los issues a bots dev; cada uno crea su worktree CoW (btrfs) y lanza un motor (Claude Code, Codex o grok).
4. El dev abre un PR; el bot revisor lo revisa y el CI pasa.
5. El Coordinador te resume y te pide el merge. **Ningún bot fusiona ni despliega su propio daemon.**

## Decisiones registradas

Las decisiones del MVP y sus límites se mantienen en el registro ADR.
Para cambiar una decisión aceptada, documenta su sustitución en un nuevo ADR.

| ADR | Decisión aceptada |
| --- | --- |
| [0001](adr/0001-json-lines-socket-local.md) | JSON Lines sobre un socket local. |
| [0002](adr/0002-sqlite-wal-mutex.md) | Persistencia local en SQLite WAL, con un mutex síncrono en el daemon. |
| [0003](adr/0003-cli-sin-tokio.md) | CLI síncrona sin Tokio ni parser externo. |
| [0004](adr/0004-tauri-svelte-escritorio.md) | App de escritorio del MVP con Tauri 2 y Svelte 5. |
| [0005](adr/0005-merge-humano-ligado-a-sha.md) | Integrar es humano (o de un agente con delegación explícita), con aprobación ligada al SHA. |
| [0006](adr/0006-secretos-en-llavero.md) | Secretos persistentes de omaBOT solo en el llavero del sistema. |
| [0007](adr/0007-autorizacion-humana-no-es-uid.md) | La autorización humana exige atar el proceso y un acto con polkit, no basta el UID. |
| [0010](adr/0010-encender-el-modo-autonomo.md) | El modo Autónomo se enciende con la contraseña del equipo y un texto fijo, y caduca a las 8 horas. |

Usa la [plantilla ADR](adr/0000-plantilla.md) para propuestas nuevas.

De la lista anterior quedan cerradas la tecnología de la app de escritorio del
MVP (ADR 0004) y la forja del repo de desarrollo, que pasó a Gitea. El trait
`Forge` conserva ambos adaptadores y no fija la forja de otras instalaciones.

## Pendiente de decidir

- Formato común de los assets de mascota y su portabilidad a otras superficies.
  La app de escritorio ya usa SVG y SMIL. Eso no decide el formato de los
  widgets y clientes futuros.
