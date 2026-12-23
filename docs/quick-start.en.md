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
3. In **Ponle nombre a tu asistente**, name your main bot: type a name, pick an
   idea or press **Sorpréndeme**. Choose its character and press **Abrir el
   chat**. If you skip the guide, it keeps its default name, Coordi.

To go through the guide again later, open **Ajustes → General → Retomar la
guía**.

### If the AI is not ready

Each card shows its state in a badge. Two states need a step outside omaBOT:

- **Sin instalar** (not installed): open **Cómo instalarla** on the card.
- **Falta iniciar sesión** (sign-in missing): open **Cómo iniciar sesión** on
  the card.

Some AIs show **Cómo configurarla** (set it up) instead. If the card shows a
command, press **Copiar** (copy), run it in your own terminal and follow the
provider's steps; omaBOT does not run it for you. If it shows only instructions,
follow them.

Then return to omaBOT and press **Volver a comprobar** (check again). The line
under the button says what changed. The button appears while no AI is selected.
If you had already chosen the AI and it is no longer ready, press **Elegir otra
IA** (choose another AI) to return to the list, then press **Volver a
comprobar**.

When the card moves to **Listas para usar** (ready to use), continue this way:

1. Press **Usar esta IA** on the card.
2. If **Prepara el acceso** appears, press **Siguiente**. If it asks for a key
   instead, use the key messages in [Connect an engine](install-errors.en.md#connect-an-engine).
3. In **Ponle nombre a tu asistente**, give your main bot a name and press
   **Abrir el chat**.

If you closed the guide before finishing, open **Ajustes → General → Retomar la
guía**. To choose the AI directly, open **Ajustes → Motores → Modelos**.

## 4. Create a first team

You can talk with your main bot alone, or add Redactor to try a task with a teammate.
Redactor can receive tasks from it and report back, as described in step 5.

1. Open **Ajustes → Bots y permisos → Preparar el equipo**.
2. Under **Propuestas para empezar**, press **Añadir Redactor al equipo** on the
   Redactor card. The card shows **Ya está en tu equipo** once it is saved.
3. Press **Continuar al chat** to return to your main bot.

You do not need a repository or a forge connected for this.

## 5. Send your first task

In the chat with your main bot, paste a request that names Redactor and press
**Enviar**. Your main bot assigns the task to Redactor and answers in the chat. A
Spanish example you can paste as it is:

> Encarga a Redactor que resuma estas notas en tres ideas. El sábado
> haremos un taller de dibujo en la biblioteca. Empezaremos a las diez y
> terminaremos a las doce. Habrá papel y lápices para todos.

The Redactor template grants the `worker` capability
(`prompts/templates/writer/template.toml`), so Redactor can receive the task
and report its result.

Follow the task in these places:

- **Tareas** shows the task and its state.
- **Te necesita** in the sidebar lists questions that need your answer.
- When the task ends, its summary appears under **Resultado**.

If you do not see the sidebar, press **Menú**.

## Limits of this guide

- It has not been tested end to end on a clean Omarchy desktop. Compare each
  step with what you see and report differences.
- Your main bot needs an AI engine that is available and signed in. omaBOT does not
  provide one.
- The UI text is in Spanish. Screenshots will be added once they are captured
  without personal data.
