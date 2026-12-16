-- Skills en formato SKILL.md (#190).
--
-- `bot_skills`: qué skills de la biblioteca tiene activas cada bot (por nombre; las skills
-- viven en `<datos>/skills/<nombre>/`, no en la base de datos).
--
-- `suggestions` admite el tipo `skill` (`skill_propose`: un bot propone guardar una skill y la
-- persona la acepta o la descarta) y gana `payload`, el JSON de la skill propuesta. Se
-- reconstruye la tabla para cambiar el CHECK de `kind`.

CREATE TABLE bot_skills (
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    skill           TEXT NOT NULL,
    position        INTEGER NOT NULL,
    PRIMARY KEY (bot_id, skill)
);

CREATE TABLE suggestions_new (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    kind            TEXT NOT NULL CHECK (kind IN ('task', 'nudge', 'follow_up', 'skill')),
    title           TEXT NOT NULL,
    detail          TEXT NOT NULL,
    target_bot_id   TEXT REFERENCES bots (id),
    task_id         TEXT,
    dedupe_key      TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected', 'expired')),
    from_round      INTEGER NOT NULL DEFAULT 0,
    result          TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER,
    payload         TEXT
);
INSERT INTO suggestions_new (id, bot_id, kind, title, detail, target_bot_id, task_id,
                             dedupe_key, state, from_round, result, created_at_ms,
                             decided_at_ms)
    SELECT id, bot_id, kind, title, detail, target_bot_id, task_id, dedupe_key, state,
           from_round, result, created_at_ms, decided_at_ms
    FROM suggestions;
DROP TABLE suggestions;
ALTER TABLE suggestions_new RENAME TO suggestions;
CREATE INDEX suggestions_by_key ON suggestions (bot_id, dedupe_key, created_at_ms);
CREATE INDEX suggestions_pending ON suggestions (bot_id) WHERE state = 'pending';
