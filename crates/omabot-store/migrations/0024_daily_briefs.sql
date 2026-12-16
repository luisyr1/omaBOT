-- Parte diario (#356).
--
-- `daily_briefs`: un parte por día (`AAAA-MM-DD` en la zona del parte), con el mensaje de
-- sistema que lo muestra (se edita en su sitio) y su contenido (JSON de `BriefContent`). El
-- contenido se recalcula en código: guardarlo sirve para pintar los partes antiguos y para no
-- editar el mensaje si nada ha cambiado.
--
-- `daemon_settings`: ajustes de la persona que no son de un bot (JSON por clave). La primera
-- es `brief`, la configuración del parte.

CREATE TABLE daily_briefs (
    day             TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    channel_id      TEXT NOT NULL REFERENCES channels (id),
    message_id      TEXT NOT NULL,
    since_ms        INTEGER NOT NULL,
    content         TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL
);
CREATE INDEX daily_briefs_by_created ON daily_briefs (created_at_ms);

CREATE TABLE daemon_settings (
    key             TEXT PRIMARY KEY NOT NULL,
    value           TEXT NOT NULL
);
