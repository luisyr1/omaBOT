-- PR listo y aprobación humana del merge ligada al SHA de cabecera (#68, #53).
--
-- `merge_requests`: una solicitud de merge por tarea y cabecera del PR. El daemon la abre
-- cuando el PR queda listo (no borrador, CI en verde, sin conflictos ni cambios pedidos) y
-- avisa al Coordinador; `summary_message_id` es su respuesta (el resumen para la persona). Un
-- commit nuevo o el PR que deja de estar listo la pasa a `invalidated`; la aprobación que
-- fusiona, a `approved`.
--
-- `merge_approvals`: registro de auditoría de cada intento de aprobación de la persona, con el
-- cliente que la mandó, la cabecera aprobada y qué pasó (fusionado, en cola, negado o fallido).
-- No se borra nunca.
CREATE TABLE merge_requests (
    task_id             TEXT NOT NULL REFERENCES tasks (id),
    head_sha            TEXT NOT NULL,
    pr_number           INTEGER NOT NULL,
    state               TEXT NOT NULL DEFAULT 'open'
                            CHECK (state IN ('open', 'invalidated', 'approved')),
    summary_message_id  TEXT,
    created_at_ms       INTEGER NOT NULL,
    updated_at_ms       INTEGER NOT NULL,
    PRIMARY KEY (task_id, head_sha)
);
CREATE INDEX merge_requests_by_task ON merge_requests (task_id, created_at_ms);

CREATE TABLE merge_approvals (
    id             TEXT PRIMARY KEY NOT NULL,
    task_id        TEXT NOT NULL REFERENCES tasks (id),
    repo           TEXT NOT NULL,
    pr_number      INTEGER NOT NULL,
    head_sha       TEXT NOT NULL,
    approved_by    TEXT NOT NULL,
    outcome        TEXT NOT NULL CHECK (outcome IN ('merged', 'queued', 'refused', 'failed')),
    detail         TEXT,
    created_at_ms  INTEGER NOT NULL
);
CREATE INDEX merge_approvals_by_task ON merge_approvals (task_id, created_at_ms);
