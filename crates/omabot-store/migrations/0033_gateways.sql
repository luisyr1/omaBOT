-- Pasarelas de chat externas (#137, #138).
--
-- `gateway_chats`: los chats emparejados de cada pasarela (hoy, Telegram). Son los únicos desde
-- los que se aceptan mensajes, y solo de `user_id` (quien mandó el código). `bot_id` es el bot
-- con el que habla el chat (`/bot NOMBRE`; sin él, el principal), sin clave ajena: si el bot se
-- borra, el chat vuelve al principal. `brief` = recibe el parte diario; `brief_day`, el último
-- día que se le mandó.
--
-- `gateway_rejections`: remitentes ignorados, agregados por remitente. Nunca el texto.
--
-- `gateway_cards`: el mensaje del servicio que lleva la tarjeta de cada pregunta, para quitarle
-- los botones cuando se responde (desde donde sea) y para responder contestando a la tarjeta.
--
-- La configuración (encendida, solo privados, referencia del token en el llavero y cuenta) va
-- en `daemon_settings` (`gateway.<servicio>`), como el cursor del sondeo.

CREATE TABLE gateway_chats (
    gateway       TEXT NOT NULL,
    chat_id       TEXT NOT NULL,
    user_id       TEXT NOT NULL,
    name          TEXT NOT NULL DEFAULT '',
    kind          TEXT NOT NULL DEFAULT 'direct',
    paired_at_ms  INTEGER NOT NULL,
    bot_id        TEXT,
    brief         INTEGER NOT NULL DEFAULT 0,
    brief_day     TEXT,
    last_seen_ms  INTEGER,
    PRIMARY KEY (gateway, chat_id)
);

CREATE TABLE gateway_rejections (
    gateway      TEXT NOT NULL,
    sender_id    TEXT NOT NULL,
    name         TEXT NOT NULL DEFAULT '',
    chat_kind    TEXT NOT NULL DEFAULT 'direct',
    reason       TEXT NOT NULL,
    count        INTEGER NOT NULL DEFAULT 1,
    first_at_ms  INTEGER NOT NULL,
    last_at_ms   INTEGER NOT NULL,
    PRIMARY KEY (gateway, sender_id)
);

CREATE TABLE gateway_cards (
    gateway      TEXT NOT NULL,
    chat_id      TEXT NOT NULL,
    question_id  TEXT NOT NULL,
    message_ref  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (gateway, chat_id, question_id)
);

CREATE INDEX gateway_cards_by_message ON gateway_cards (gateway, chat_id, message_ref);
