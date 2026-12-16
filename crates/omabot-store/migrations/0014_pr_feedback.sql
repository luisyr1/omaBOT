-- Avisos de la forja ya entregados al bot programador (#67, #52): checks en rojo sobre una
-- cabecera, revisiones y comentarios en línea, y conflictos con la base. `key` identifica el
-- suceso (`ci:<sha>`, `review:<id>`, `comment:<id>`, `conflict:<sha>`…) para no avisar dos
-- veces de lo mismo aunque el daemon se reinicie; `kind` agrupa para contar rondas (las de CI
-- en rojo gastan los intentos de `OMABOT_DEV_CHECK_ATTEMPTS`).
CREATE TABLE pr_feedback (
    task_id        TEXT NOT NULL REFERENCES tasks (id),
    key            TEXT NOT NULL,
    kind           TEXT NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    PRIMARY KEY (task_id, key)
);
