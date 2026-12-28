-- Distingue las propuestas iniciadas por una persona de las propuestas de un bot.
-- Conserva los identificadores y las instantáneas de todas las propuestas existentes.
CREATE TABLE bot_proposals_origin (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    proposed_by     TEXT REFERENCES bots (id),
    origin          TEXT NOT NULL DEFAULT 'bot' CHECK (origin IN ('bot', 'phrase')),
    reason          TEXT NOT NULL,
    before          TEXT NOT NULL,
    after           TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected')),
    base_version    INTEGER,
    applied_version INTEGER,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER,
    CHECK ((origin = 'bot' AND proposed_by IS NOT NULL)
        OR (origin = 'phrase' AND proposed_by IS NULL))
);

INSERT INTO bot_proposals_origin
    (id, bot_id, proposed_by, origin, reason, before, after, state, base_version,
     applied_version, created_at_ms, decided_at_ms)
SELECT id, bot_id, proposed_by, 'bot', reason, before, after, state, base_version,
       applied_version, created_at_ms, decided_at_ms
FROM bot_proposals;

DROP TABLE bot_proposals;
ALTER TABLE bot_proposals_origin RENAME TO bot_proposals;
CREATE INDEX bot_proposals_pending ON bot_proposals (bot_id) WHERE state = 'pending';
