ALTER TABLE messages ADD COLUMN engine TEXT;
ALTER TABLE messages ADD COLUMN model TEXT;
ALTER TABLE messages ADD COLUMN notice_for TEXT;
ALTER TABLE bots ADD COLUMN primary_config_revision INTEGER NOT NULL DEFAULT 0;

-- Principal cuyo relevo produjo una respuesta visible, por conversación.
CREATE TABLE pending_engine_return (
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    primary_engine TEXT NOT NULL,
    primary_model TEXT,
    PRIMARY KEY (bot_id, channel_id)
);

-- Una configuración que vuelve a sus valores anteriores sigue siendo un principal nuevo.
CREATE TRIGGER pending_engine_return_on_reconfigure
AFTER UPDATE OF engine, model, personal_config ON bots
WHEN OLD.engine IS NOT NEW.engine OR OLD.model IS NOT NEW.model
     OR OLD.personal_config IS NOT NEW.personal_config
BEGIN
    DELETE FROM pending_engine_return WHERE bot_id = NEW.id;
    UPDATE bots SET primary_config_revision = primary_config_revision + 1 WHERE id = NEW.id;
END;

-- La dirección o la cuenta de un motor de API también cambian el principal.
-- Para «default» se invalida de forma conservadora: su resolución vive en el daemon.
CREATE TRIGGER pending_engine_return_on_engine_config_insert
AFTER INSERT ON engine_configs
BEGIN
    DELETE FROM pending_engine_return WHERE bot_id IN
        (SELECT id FROM bots WHERE engine = NEW.engine_id OR engine = 'default');
    UPDATE bots SET primary_config_revision = primary_config_revision + 1
        WHERE engine = NEW.engine_id OR engine = 'default';
END;

CREATE TRIGGER pending_engine_return_on_engine_config_update
AFTER UPDATE OF base_url, secret_ref ON engine_configs
WHEN OLD.base_url IS NOT NEW.base_url OR OLD.secret_ref IS NOT NEW.secret_ref
BEGIN
    DELETE FROM pending_engine_return WHERE bot_id IN
        (SELECT id FROM bots WHERE engine = NEW.engine_id OR engine = 'default');
    UPDATE bots SET primary_config_revision = primary_config_revision + 1
        WHERE engine = NEW.engine_id OR engine = 'default';
END;
