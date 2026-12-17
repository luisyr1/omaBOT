-- Identidad estable de cada transición de una tarea al estado fallido.
-- Editar una tarea fallida no cambia el incidente; cada nuevo fallo sí.
CREATE TABLE task_failure_incidents (
    task_id    TEXT PRIMARY KEY NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation > 0)
);

INSERT INTO task_failure_incidents (task_id, generation)
SELECT id, 1 FROM tasks WHERE state = 'failed';

CREATE TRIGGER task_failure_incidents_insert
AFTER INSERT ON tasks
WHEN NEW.state = 'failed'
BEGIN
    INSERT INTO task_failure_incidents (task_id, generation) VALUES (NEW.id, 1)
    ON CONFLICT (task_id) DO UPDATE SET generation = generation + 1;
END;

CREATE TRIGGER task_failure_incidents_update
AFTER UPDATE OF state ON tasks
WHEN NEW.state = 'failed' AND OLD.state != 'failed'
BEGIN
    INSERT INTO task_failure_incidents (task_id, generation) VALUES (NEW.id, 1)
    ON CONFLICT (task_id) DO UPDATE SET generation = generation + 1;
END;
