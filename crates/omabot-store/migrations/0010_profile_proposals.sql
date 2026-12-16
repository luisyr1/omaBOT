-- Propuestas de los bots para el perfil de la persona (`USER.md`, #218). Un bot no escribe
-- en `USER.md`: deja aquí una propuesta y la persona la acepta (se añade al fichero) o la
-- rechaza. Persisten para sobrevivir a reinicios.

CREATE TABLE profile_proposals (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    text            TEXT NOT NULL,
    reason          TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected')),
    -- Lo que se añadió a USER.md al aceptarla (el texto editado o el propuesto).
    accepted_text   TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER
);
CREATE INDEX profile_proposals_pending ON profile_proposals (bot_id) WHERE state = 'pending';
