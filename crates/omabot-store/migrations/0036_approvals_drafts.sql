-- Aprobaciones explicadas y borradores (#341, #345, #346).
--
-- `questions.explain`: explicación de una petición de permiso del motor (JSON de
-- `ApprovalExplain`): la petición entera, qué hace, qué toca, el riesgo, por qué se pregunta y
-- la regla que se puede crear con «siempre». Nula en las demás preguntas y en las anteriores.
--
-- `drafts`: lo que un bot enviaría en nombre de la persona sin que ella lo haya pedido en ese
-- chat (una issue, una revisión…). Queda pendiente hasta que la persona lo envía (con el
-- texto que ha revisado) o lo descarta. `payload` (JSON) lleva lo que hace falta para
-- enviarlo según `kind`. Sin CHECK en `kind` ni `state`: los tipos nuevos no piden migración.

ALTER TABLE questions ADD COLUMN explain TEXT;

CREATE TABLE drafts (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    kind            TEXT NOT NULL,
    target          TEXT NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    body            TEXT NOT NULL,
    payload         TEXT NOT NULL DEFAULT '{}',
    state           TEXT NOT NULL,
    origin          TEXT,
    result          TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER
);
CREATE INDEX drafts_open ON drafts (bot_id) WHERE state IN ('pending', 'failed');
