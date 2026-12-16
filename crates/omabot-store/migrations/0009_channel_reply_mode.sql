-- Chats de grupo (#200): modo de respuesta de cada canal y límite de respuestas encadenadas
-- entre bots por cada mensaje de la persona.

-- `single`, `mentioned`, `all`, `coordinator` o `auto` (ver `omabot_proto::ReplyMode`).
ALTER TABLE channels ADD COLUMN reply_mode TEXT NOT NULL DEFAULT 'single';
-- NULL: el límite por defecto (`omabot_proto::DEFAULT_MAX_BOT_REPLIES`).
ALTER TABLE channels ADD COLUMN max_bot_replies INTEGER;
