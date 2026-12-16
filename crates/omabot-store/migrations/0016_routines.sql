-- Rutinas (#145, #146, #147): lo que un bot hace solo, por horario (cron), por un suceso
-- interno o de la forja, o como espera de un solo uso con plazo.
--
-- `routines`: la definición. `trigger` y `precheck` van en JSON (ver
-- `omabot_proto::routines`). `created_by` es el bot que la propuso o la creó (una espera
-- propia); NULL, la persona. `next_run_ms` es la próxima hora a la que vence (cron, once).
--
-- `routine_runs`: el historial de ejecuciones, con por qué se disparó, cómo acabó, el turno
-- del bot y la clave del suceso si la hubo.
--
-- `routine_proposals`: rutinas que propone un bot y la persona acepta o rechaza.
--
-- `routine_event_keys`: sucesos ya vistos (CI, revisiones, PR fusionados…) para no disparar
-- dos veces por lo mismo aunque se vea en varias pasadas o tras reiniciar.

CREATE TABLE routines (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    name            TEXT NOT NULL,
    instruction     TEXT NOT NULL,
    trigger         TEXT NOT NULL,
    precheck        TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1,
    catch_up        INTEGER NOT NULL DEFAULT 1,
    created_by      TEXT REFERENCES bots (id),
    proposal_id     TEXT,
    next_run_ms     INTEGER,
    last_run_ms     INTEGER,
    last_status     TEXT,
    created_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL
);
CREATE INDEX routines_due ON routines (next_run_ms) WHERE enabled = 1;

CREATE TABLE routine_runs (
    id              TEXT PRIMARY KEY NOT NULL,
    routine_id      TEXT NOT NULL REFERENCES routines (id) ON DELETE CASCADE,
    bot_id          TEXT NOT NULL,
    reason          TEXT NOT NULL CHECK (reason IN (
                        'schedule', 'catch_up', 'event', 'deadline', 'manual')),
    status          TEXT NOT NULL CHECK (status IN (
                        'running', 'ok', 'failed', 'cancelled', 'skipped_precheck',
                        'skipped_overlap', 'skipped_missed', 'interrupted')),
    event_key       TEXT,
    turn_id         TEXT,
    note            TEXT,
    started_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER
);
CREATE INDEX routine_runs_by_routine ON routine_runs (routine_id, started_at_ms);

CREATE TABLE routine_proposals (
    id              TEXT PRIMARY KEY NOT NULL,
    proposed_by     TEXT NOT NULL REFERENCES bots (id),
    reason          TEXT NOT NULL,
    spec            TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected')),
    routine_id      TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER
);
CREATE INDEX routine_proposals_pending ON routine_proposals (proposed_by)
    WHERE state = 'pending';

CREATE TABLE routine_event_keys (
    key             TEXT PRIMARY KEY NOT NULL,
    seen_at_ms      INTEGER NOT NULL
);
