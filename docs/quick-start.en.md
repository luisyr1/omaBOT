# Quick start (English)

This short guide takes a new person from a copy of the source code to a first
task. It only adds the practical steps. For the project overview, requirements
and feature list, see [README.en.md](../README.en.md).

The application's interface and most of the detailed guide are in Spanish. The
button and menu names below are quoted exactly as they appear on screen. The
full Spanish guide, with troubleshooting, is [docs/instalar.md](instalar.md).

> **Status:** there is no published release. You build omaBOT from a copy of
> this repository. No screenshots are included yet.

## 1. Check requirements

Open a terminal in the root folder of the copy (the one with `README.en.md`,
`docs/` and `scripts/`) and run:

```sh
scripts/entorno-linux.sh --build
```

This only checks your system. It installs nothing and does not use `sudo`. If
something is missing, it prints the command for your package manager (`pacman`,
`apt` or `dnf`). Install what it lists and run the same command again. Continue
when it says that nothing checked is missing.

## 2. Build and install

From the same folder, run:

```sh
scripts/install.sh --build
```

The script builds omaBOT, shows a summary and asks for confirmation. Read the
summary and confirm. Do not run it with `sudo`.

When it reports that the omaBOT service is active and responds, open the
application from your application menu by searching for **omaBOT**.

If the installer stops with an error, follow the troubleshooting table in
[docs/instalar.md](instalar.md#si-algo-no-va). An English index of the installer
and first-launch errors, with the Spanish messages quoted exactly, is in
[docs/install-errors.en.md](install-errors.en.md).

## 3. First launch

The first time you open omaBOT, it asks **¿Con qué IA quieres trabajar?**

1. Choose an AI in the list. Use the card's button **Usar esta IA**. If the AI
   needs a key, the button is **Añadir clave**. Keys are stored in the system
   keyring.
2. If an AI is listed under **Necesitan un paso**, its card says what is
   missing. omaBOT never installs an AI or signs in for you. Run the command
   shown on the card in your own terminal, then press **Volver a comprobar**.
3. In **Prepara a Coordi**, choose your character and press **Abrir el chat**.
   Coordi is your main bot.

To go through the guide again later, open **Ajustes → General → Retomar la
guía**.

## 4. Create a first team

You can start with Coordi alone. Adding a teammate to the team is verified in
this version. Handing work out to that teammate is not confirmed yet (see step 5).

1. Open **Ajustes → Bots y permisos → Preparar el equipo**.
2. Under **Propuestas para empezar**, press **Añadir Redactor al equipo** on the
   Redactor card. The card shows **Ya está en tu equipo** once it is saved.
3. Press **Continuar al chat** to return to Coordi.

You do not need a repository or a forge connected for this.

## 5. Send your first task

In the chat with Coordi, type a request and press **Enviar**. Coordi answers
in the chat. A Spanish example you can paste as it is:

> Coordi, resume estas notas en tres ideas. El sábado haremos un taller de
> dibujo en la biblioteca. Empezaremos a las diez y terminaremos a las doce.
> Habrá papel y lápices para todos.

**Known limitation:** this version does not confirm that Coordi can hand this
task to Redactor. The Redactor template only grants the `memory` capability
(`prompts/templates/writer/template.toml`), not `worker`, which is the one
that lets a bot receive and report tasks. Do not expect a task in **Tareas**
assigned to Redactor until this is fixed. The team step above is verified;
the delegation step is not.

If Coordi does create a task, you can follow it in these places:

- **Tareas** shows the task and its state.
- **Te necesita** in the sidebar lists questions that need your answer.
- When the task ends, its summary appears under **Resultado**.

If you do not see the sidebar, press **Menú**.

## Limits of this guide

- It has not been tested end to end on a clean Omarchy desktop. Compare each
  step with what you see and report differences.
- Coordi needs an AI engine that is available and signed in. omaBOT does not
  provide one.
- Handing work to a teammate such as Redactor is not confirmed in this version
  (see the known limitation in step 5).
- The UI text is in Spanish. Screenshots will be added once they are captured
  without personal data.
