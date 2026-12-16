-- Configuración versionada de los bots y propuestas de cambio entre bots (#201).
--
-- `bot_versions`: cada versión de la configuración de un bot (alma, instrucciones, motor,
-- modelo y capacidades) en JSON, numerada por bot. Solo se insertan filas; volver a una
-- versión anterior crea otra. Las de los bots que ya existían se registran al tocarlos.
--
-- `bot_proposals`: cambios que un bot propone para otro (o para sí mismo) con `bot_update`.
-- No se aplican hasta que la persona los acepta; `before` y `after` son la configuración
-- completa (JSON) en el momento de proponer y la que quedaría.

CREATE TABLE bot_versions (
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    version         INTEGER NOT NULL,
    config          TEXT NOT NULL,
    source          TEXT NOT NULL CHECK (source IN ('initial', 'manual', 'proposal', 'revert')),
    proposal_id     TEXT,
    reverted_to     INTEGER,
    created_at_ms   INTEGER NOT NULL,
    PRIMARY KEY (bot_id, version)
);

CREATE TABLE bot_proposals (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    proposed_by     TEXT NOT NULL REFERENCES bots (id),
    reason          TEXT NOT NULL,
    before          TEXT NOT NULL,
    after           TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected')),
    base_version    INTEGER,
    applied_version INTEGER,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER
);
CREATE INDEX bot_proposals_pending ON bot_proposals (bot_id) WHERE state = 'pending';
