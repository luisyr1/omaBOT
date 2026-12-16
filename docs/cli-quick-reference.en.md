# CLI quick reference (English)

A short reference for the `omabot` command line: checking status, reading tasks
and questions, and opening the quick chat. It does not repeat the installation
steps; for those, see [docs/quick-start.en.md](quick-start.en.md).

**Language note.** The messages the CLI prints are in Spanish. Command names are
typed exactly as shown below; some are English words (`status`, `say`, `tasks`,
`questions`, `answer`) and some are Spanish (`bandeja`, `rapido`).

Run `omabot help` for the full list. For one command, use `omabot <command> --help`,
for example `omabot say --help`.

> **Status:** there is no published release. The commands below are read from
> the source in `crates/omabot-cli/src/`. The CLI talks to the daemon, so
> `omabot status` needs `omabotd` running.

## Check status

```sh
omabot status
```

Prints one line with the daemon version, uptime, number of bots and channels,
and the default engine, for example
`omabotd … · protocolo v… · activo … · N bots · N canales · motor por defecto: …`.
It then lists the connected clients (`N clientes conectados:`).

## Talk to Coordi

```sh
omabot say "Resume las notas de hoy en tres puntos"
```

`say` sends the text to the main bot and shows its reply as it arrives. The
default channel is used unless you pass `-c CANAL`. If the bot is busy, `--modo`
chooses what happens: `cola` (the default, wait for your turn), `dirigir` or
`interrumpir`. Send `para` as the whole message to stop a busy bot.

To send text that starts with `-`, put it after `--`:

```sh
omabot say -- -texto con guion inicial
```

## List tasks

```sh
omabot tasks --state pr_open
```

Lists tasks in that state. Without `--state`, it lists all tasks. If there are
none, it prints `No hay tareas.` Add `--json` for one JSON object per line.

## List questions and answer

```sh
omabot questions
```

Lists the questions that wait for you. If there are none, it prints
`No hay preguntas pendientes.` Each question shows a short ID. Use that ID to
answer:

```sh
omabot answer 3f2a1b "Sí, adelante"
```

The ID above is only an example; copy the short ID from `omabot questions`.
The answer is sent as the text you type. For a question with a form, use
`campo=valor` pairs or `--por-defecto` instead (see `omabot answer --help`).

## Open the inbox

```sh
omabot bandeja
```

`bandeja` lists what needs you across all bots and channels: questions,
approvals and unread channels. Its subcommands (`posponer`, `archivar`,
`despertar`, `leido`) are described in `omabot bandeja --help`.

## Open the quick chat

```sh
omabot rapido --bot BOT "Revisa este texto antes de enviarlo"
```

`rapido` opens the quick chat window. With text, it opens the window with the
text already written, but it does not send it. Without text, it opens or closes
the window. `--bot BOT` picks the bot; replace `BOT` with the name of a bot on
your team. Binding a key to this command is up to you; omaBOT does not change
your window manager settings.

## Limits of this reference

- Only the commands listed here were checked against the source. Other commands
  are in `omabot help`.
- Output depends on your data. The lines above show the shape of the output,
  not real values.
- The CLI needs the daemon running. For diagnostics, use `omabot doctor`.
