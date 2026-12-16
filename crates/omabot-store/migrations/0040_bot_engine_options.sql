-- Opciones del motor por bot (#370, #372).
--
-- `bots.effort`: esfuerzo de razonamiento de sus turnos (`low`, `medium`, `high`, `xhigh`,
-- `max`); NULL, el del motor.
--
-- `bots.personal_config`: su CLI (Claude Code, Codex) carga la configuración personal de la
-- persona (`~/.claude`, `~/.codex`). Los bots nuevos nacen aislados (0); los que ya existían
-- la conservan (1) para no cambiar su comportamiento sin avisar: la persona puede apagarla
-- en la ficha de cada bot.

ALTER TABLE bots ADD COLUMN effort TEXT;
ALTER TABLE bots ADD COLUMN personal_config INTEGER NOT NULL DEFAULT 0;
UPDATE bots SET personal_config = 1;
