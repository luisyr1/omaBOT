-- Secretos de los bots (#340).
--
-- `bot_secrets`: los secretos que la persona ha dado a cada bot con la tarjeta de
-- `secret_request`. El valor vive **solo** en el llavero (ADR 0006); aquí, el nombre (la
-- variable de entorno con la que lo recibe el motor del bot), para qué y dónde se usa, y la
-- referencia opaca de su entrada en el llavero.
--
-- `questions.secret`: la petición de secreto de una pregunta (`SecretAsk` en JSON, sin valor),
-- para que las UIs pinten el campo enmascarado en vez de una respuesta de texto.

CREATE TABLE bot_secrets (
    bot_id         TEXT NOT NULL REFERENCES bots (id),
    name           TEXT NOT NULL,
    purpose        TEXT NOT NULL DEFAULT '',
    scope          TEXT NOT NULL DEFAULT '',
    secret_ref     TEXT NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    updated_at_ms  INTEGER NOT NULL,
    PRIMARY KEY (bot_id, name)
);

ALTER TABLE questions ADD COLUMN secret TEXT;
