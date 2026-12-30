# omaBOT

omaBOT is a team of bots for Omarchy. You talk to a main bot, **Coordi**, which can hand out work to the other bots on your team. The desktop app lets you chat with them and follow their progress.

> **Status: alpha.** It can break and change without notice. Bots run as your user and can read and change your files; see [SECURITY.md](SECURITY.md). omaBOT is an independent project, not affiliated with Omarchy. You build it from source. The documentation is written in Spanish; this page is a short English overview. Read this page in Spanish: [README.md](README.md).
>
> **Only if you use the prebuilt 0.1.0-alpha.1 package:** it ships `zbus` 6.6.0, which has two medium-severity security advisories ([RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html) and [RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740.html)). Another program on your own computer can cut omaBOT off from the keyring and notifications, or make it use a lot of memory; it is not known to expose your data. The source already uses the fixed version, 6.10.0, so building it yourself is not affected.
>
> **Known issue (28 December 2026):** the author of `field-offset` has withdrawn version 0.3.6, used by the Linux window, without giving a reason. The part we know to be affected is for window templates, which omaBOT does not use. We will move to 0.3.8 from 3 January, after the same seven-day wait.

## What works today

Everything below is described in the repository's documentation and can be checked in the code:

- **Coordinator and team.** One bot at a time is the main bot (Coordi). It can create bots, send them messages and assign tasks. Other bots have their own direct chats and appear in channels. Bots can be added from templates.
- **Engines.** Each bot talks to an engine: a local CLI such as Claude Code or Codex, or an HTTP API. The default engine is set with `OMABOT_ENGINE`; without it, the built-in `fake` engine is used for testing. API keys are stored in the system keyring. See [docs/nucleo.md](docs/nucleo.md).
- **Tasks and forges.** Work can be tracked as tasks with their own git worktree, with questions to a human, notes, and pull requests. Pull requests can be opened on Gitea/Forgejo or GitHub. See [docs/forja.md](docs/forja.md) and [docs/herramientas.md](docs/herramientas.md) (the internal tool server, in Spanish).
- **Human approval.** Bots ask for a decision when they need one. Merging a pull request is always done by a person, and the approval is tied to a specific commit SHA. See [ADR 0005](docs/adr/0005-merge-humano-ligado-a-sha.md).
- **Desktop app.** A Tauri 2 + Svelte 5 application that talks to the daemon over a local socket. See [docs/app.md](docs/app.md).
- **Command-line tool (`omabot`).** Commands include `status`, `say`, `watch`, `tasks`, `questions`, `answer`, `bandeja` (inbox), `merge`, `cancel`, `parar` (stop), `retomar` (resume), `terminal`, `worktrees`, `disco` (disk usage), `procesos` (processes), `doctor`, `bugreport`, `service`, `actualizar` (update), `run` and `team`. Run `omabot help` for the full list. Command names are in Spanish.
- **Hyprland quick chat.** `omabot rapido` opens or closes a small chat window. You bind it to a key yourself; omaBOT does not change your configuration. See [docs/app.md](docs/app.md).
- **User service.** `omabot service install` and `omabot service enable --ahora` set up a systemd user unit for the daemon. See [docs/servicio.md](docs/servicio.md).
- **Diagnostics.** `omabot doctor` checks your setup and suggests fixes. `omabot bugreport` writes a local, redacted report. omaBOT does not send diagnostics, crash reports or statistics anywhere; crash reports stay in `$XDG_STATE_HOME/omabot/crashes/`. See [docs/logging.md](docs/logging.md).
- **CI use.** `omabot run --wait` and `omabot team apply` can be used from scripts. See [docs/cli-ci.md](docs/cli-ci.md).

## Requirements

Prebuilt package (alpha): download [0.1.0-alpha.1](https://github.com/luisyr1/omaBOT/releases/tag/v0.1.0-alpha.1) and follow its steps. The service has been tested on Ubuntu 24.04; the package, without the service, on Arch, Debian 12 and Fedora. The rest of this section builds from source.

- Linux on x86_64. Omarchy, Debian, Ubuntu and Fedora are recognized; see [docs/requisitos-linux.md](docs/requisitos-linux.md).
- A graphical user session with systemd, for the service and the app.
- WebKitGTK 4.1, GTK 3, libsoup 3 and D-Bus for the window.
- Rust (the version in `rust-toolchain.toml`) and Node.js for building.
- An AI engine installed and signed in, if you use one. omaBOT does not create accounts or log in for you.

## Install from source

To have a coding agent do it, paste this:

> Clone https://github.com/luisyr1/omaBOT and install omaBOT on my machine following docs/instalar-con-agente.md. Ask me before installing system packages.

To do it yourself:

```sh
git clone https://github.com/luisyr1/omaBOT.git
cd omaBOT
scripts/entorno-linux.sh --build   # checks requirements only; installs nothing and does not use sudo
scripts/install.sh --build         # builds, shows a summary and asks for confirmation
```

On Arch or Omarchy you can also build the `omabot-git` package from a copy of the repository; see [packaging/arch/README.md](packaging/arch/README.md). The full first-run guide, including how to start your first task, is in [docs/instalar.md](docs/instalar.md) (in Spanish). For a short English walkthrough from installation to your first task, see [docs/quick-start.en.md](docs/quick-start.en.md). For a short English reference to the `omabot` command line, see [docs/cli-quick-reference.en.md](docs/cli-quick-reference.en.md).

To remove omaBOT, see the uninstall section of [docs/instalar.md](docs/instalar.md). The uninstaller keeps your data, configuration, logs and keyring entries unless you explicitly ask to remove the data.

## Development

```sh
cargo build --release
scripts/check.sh                   # formatting, build, clippy with -D warnings, tests (and the desktop app)
scripts/dev.sh                     # daemon for development plus the desktop app with hot reload
```

To test the daemon without a real engine, use `OMABOT_ENGINE=fake` with temporary `OMABOT_DATA_DIR` and `OMABOT_SOCKET` values. Development data lives in `./data/dev`, which is git-ignored.

- Contributing and review flow: [CONTRIBUTING.md](CONTRIBUTING.md)
- Architecture: [docs/nucleo.md](docs/nucleo.md) and [docs/vision.md](docs/vision.md)
- Architecture decisions: [docs/adr/](docs/adr/)
- Third-party code and licences: [docs/procedencia.md](docs/procedencia.md)
- Security limits and reporting: [SECURITY.md](SECURITY.md)
- Code of conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)

## Screenshots and video

**Not yet included.** The repository currently has only application icons. Screenshots or a short video would be useful for these views, once they are captured with no personal data:

- The first-run screen where you choose an AI engine.
- The main chat with Coordi.
- The task board (**Tareas**) and a task result.
- The **Te necesita** list (questions, approvals, pull requests ready to merge).
- The quick chat window.
- Settings for models and system (disk and processes).

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). Provenance of code and ideas from third parties: [docs/procedencia.md](docs/procedencia.md).
